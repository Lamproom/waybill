package io.github.nathanielinman.waybill

import java.io.IOException
import java.net.ConnectException
import java.net.HttpURLConnection
import java.net.NoRouteToHostException
import java.net.SocketTimeoutException
import java.net.URI
import java.net.URLEncoder
import java.net.UnknownHostException
import javax.net.ssl.SSLHandshakeException
import javax.net.ssl.SSLPeerUnverifiedException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** The desk answered with an error, in its own words. */
class ApiError(val status: Int, message: String) : IOException(message)

/**
 * The desk is not there: asleep, off the network, or `waybill serve` is not
 * running. What was [sent] before it went quiet may be done all the same.
 */
class Unreachable(message: String, cause: Throwable, val sent: Boolean) : IOException(message, cause)

/** The desk sends a wire this app cannot read. */
class NewerDesk : IOException("The desk speaks a newer Waybill. Update this app.")

/**
 * Ids for what is said to the desk. Words that got no answer keep their id
 * until they get one, so trying again cannot do them twice.
 */
class Ids(private val fresh: () -> String = { java.util.UUID.randomUUID().toString() }) {
    private val waiting = mutableMapOf<Pair<String, String?>, String>()

    fun of(text: String, card: String?): String = waiting.getOrPut(text to card, fresh)

    /**
     * An answer about a card moves it on: the same words said to it later
     * mean it again ("start", "stop", "start"), so none of its ids is kept.
     */
    fun answered(text: String, card: String?) {
        waiting.remove(text to card)
        if (card != null) moved { it == card }
    }

    /** The same for the cards the desk shows [changed], by whoever's hand. */
    fun moved(changed: (String) -> Boolean) {
        waiting.keys.removeAll { (said, about) -> about != null && !adds(said) && changed(about) }
    }

    /**
     * Words that only ever add, a visit or a task: until they are answered,
     * saying them again is the same one.
     */
    private fun adds(said: String) = said.trimStart().substringBefore(' ').lowercase() in ADDS

    private companion object {
        val ADDS = setOf("visit", "log", "say", "new", "add")
    }
}

/** Where this phone reads the list: the server and the token `waybill pair` showed. */
data class Pairing(val url: String, val token: String) {
    /** The desk's address, as a person would check it. */
    val host: String get() = runCatching { URI(url).authority }.getOrNull() ?: url

    /** Anyone on the network between can read what passes. */
    val plain: Boolean get() = url.startsWith("http://")

    companion object {
        /** `waybill://pair?url=https%3A%2F%2Fbox%3A8446&token=...`, as `waybill pair` prints it. */
        fun parse(link: String): Pairing? {
            val uri = runCatching { URI(link.trim()) }.getOrNull() ?: return null
            if (uri.scheme != "waybill" || uri.host != "pair") return null
            val params = (uri.rawQuery ?: return null).split('&').mapNotNull {
                val (k, v) = it.split('=', limit = 2).takeIf { p -> p.size == 2 } ?: return@mapNotNull null
                k to java.net.URLDecoder.decode(v, "UTF-8")
            }.toMap()
            val url = params["url"]?.trimEnd('/') ?: return null
            val token = params["token"] ?: return null
            if (!(url.startsWith("http://") || url.startsWith("https://")) || token.length < 32) return null
            return Pairing(url, token)
        }
    }
}

/**
 * Talks to `waybill serve` on the desk. Every call blocks; run it off the
 * main thread.
 */
class Api(private val pairing: Pairing) {
    @Volatile
    private var open: HttpURLConnection? = null

    /**
     * Runs a call off the main thread and hangs up when nobody waits for it
     * any more, so that a long wait on the desk never holds up the next one.
     */
    suspend fun <T> ask(call: Api.() -> T): T = suspendCancellableCoroutine { cont ->
        val io = CoroutineScope(Dispatchers.IO)
        // Off the main thread too: hanging up on HTTPS writes to the network.
        cont.invokeOnCancellation { io.launch { open?.disconnect() } }
        io.launch { cont.resumeWith(runCatching { call() }) }
    }

    fun hello(): Hello = wireJson.decodeFromString(get("/v1/hello"))

    /** The screen; with [after], waits on the desk until something newer exists. */
    fun screen(after: Long? = null): Screen {
        val path = if (after == null) "/v1/screen" else "/v1/screen?after=$after"
        val answer = call("GET", path, null, if (after == null) 20_000 else 40_000)
        val screen = read<Screen>(answer.text) { it.wire }
        // The desk keeps a screen until something in it changes: its time is
        // when it was made.
        return answer.now?.let { screen.copy(snapshot = screen.snapshot.copy(now = it)) } ?: screen
    }

    fun glance(): Glance = read(get("/v1/glance")) { it.wire }

    /** Reads what carries a wire number, or says that it is newer than this app. */
    private inline fun <reified T> read(text: String, wire: (T) -> Int): T {
        val it = try {
            wireJson.decodeFromString<T>(text)
        } catch (e: SerializationException) {
            throw if (runCatching { wireJson.decodeFromString<Wired>(text).wire }.getOrDefault(0) > WIRE) NewerDesk() else e
        }
        return if (wire(it) > WIRE) throw NewerDesk() else it
    }

    fun page(uuid: String): Page =
        wireJson.decodeFromString(get("/v1/card/" + URLEncoder.encode(uuid, "UTF-8")))

    /**
     * Hands words to the desk's `/` line, about [card] when one is open.
     * The desk does each [id] once, so words whose answer was lost can be
     * sent again under the same one.
     */
    fun say(text: String, card: String?, id: String): Said {
        val body = buildJsonObject {
            put("id", JsonPrimitive(id))
            put("text", JsonPrimitive(text))
            if (card != null) put("card", JsonPrimitive(card))
        }
        return wireJson.decodeFromString(post("/v1/say", body))
    }

    fun add(title: String, project: String, priority: String, mine: Boolean, note: String, id: String): Said {
        val body = buildJsonObject {
            put("id", JsonPrimitive(id))
            put("title", JsonPrimitive(title))
            put("project", JsonPrimitive(project))
            put("priority", JsonPrimitive(priority))
            put("mine", JsonPrimitive(mine))
            put("note", JsonPrimitive(note))
        }
        return wireJson.decodeFromString(post("/v1/add", body))
    }

    private fun get(path: String): String = call("GET", path, null, 20_000).text

    private fun post(path: String, body: JsonObject): String = call("POST", path, body.toString(), 60_000).text

    /** What the desk answered, and its clock then, in its seconds. */
    private class Answer(val text: String, val now: Long?)

    private fun call(method: String, path: String, body: String?, readTimeoutMs: Int): Answer {
        val url = URI(pairing.url + path).toURL()
        val conn = url.openConnection() as HttpURLConnection
        var sent = false
        open = conn
        try {
            conn.requestMethod = method
            conn.connectTimeout = 6_000
            conn.readTimeout = readTimeoutMs
            conn.useCaches = false
            conn.setRequestProperty("Authorization", "Bearer ${pairing.token}")
            conn.setRequestProperty("Accept", "application/json")
            if (body != null) {
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.outputStream.use { sent = true; it.write(body.toByteArray()) }
            }
            val status = conn.responseCode
            val stream = if (status in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.use { it.readBytes().decodeToString() }.orEmpty()
            if (status !in 200..299) {
                val message = runCatching {
                    wireJson.parseToJsonElement(text).jsonObject["error"]?.jsonPrimitive?.content
                }.getOrNull()
                throw ApiError(status, message ?: "The desk answered $status.")
            }
            return Answer(text, conn.getHeaderField("Waybill-Now")?.toLongOrNull())
        } catch (e: UnknownHostException) {
            throw Unreachable("Can't find ${url.host}. Is this phone on the desk's network?", e, sent)
        } catch (e: ConnectException) {
            throw Unreachable("The desk isn't answering. Is waybill serve running?", e, sent)
        } catch (e: NoRouteToHostException) {
            throw Unreachable("Can't reach the desk. Is this phone on its network?", e, sent)
        } catch (e: SocketTimeoutException) {
            throw Unreachable("The desk took too long to answer.", e, sent)
        } catch (e: ApiError) {
            throw e
        } catch (e: SSLHandshakeException) {
            // These two say what is wrong with the certificate. Any other from
            // TLS is a connection that broke.
            throw e
        } catch (e: SSLPeerUnverifiedException) {
            throw e
        } catch (e: IOException) {
            throw Unreachable(if (sent) "The desk hung up without an answer." else "Can't reach the desk.", e, sent)
        } finally {
            conn.disconnect()
        }
    }
}
