package io.github.nathanielinman.waybill

import android.app.Application
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.nathanielinman.waybill.ui.Status
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Everything the app shows, in one value. */
data class UiState(
    val pairing: Pairing? = null,
    val screen: Screen? = null,
    val tab: String = "now",
    val openCard: String? = null,
    val page: Page? = null,
    val status: Status = Status(),
    /** When the Log was last looked at, in the desk's seconds. */
    val since: Long = 0,
    /** A pair link that came from outside the app and waits for a yes. */
    val proposed: Pairing? = null,
    /** The desk does not take this phone's token any more. */
    val unpaired: Boolean = false,
    /** Goes up at each pairing, so following starts over. */
    val pairings: Int = 0,
)

/**
 * Follows the desk while the app is open and hands it what you say. It
 * keeps no rules of its own: the screen it holds is the one the desk sent.
 */
class Model(app: Application) : AndroidViewModel(app) {
    private val ctx = app.applicationContext
    private val _state = MutableStateFlow(UiState(pairing = Store.pairing(ctx), since = Store.lastLook(ctx)))
    val state: StateFlow<UiState> = _state

    private fun api(): Api? = _state.value.pairing?.let(::Api)

    /**
     * Keeps the screen current: one read, then a long wait on the desk for
     * anything newer, again and again. Runs while the app is on screen, and
     * starts over whenever the phone is paired.
     */
    suspend fun follow() = coroutineScope {
        launch { tick() }
        _state.map { it.pairing to it.pairings }.distinctUntilChanged().collectLatest { (pairing, _) ->
            if (pairing != null) followDesk(Api(pairing))
        }
    }

    private suspend fun followDesk(api: Api) {
        while (true) {
            // The desk holds an answer until there is news. While it is said to
            // be away, or not to take this phone, the answer itself is the news.
            val after = _state.value.takeIf { it.status.away == null && !it.unpaired }?.screen?.version
            try {
                val screen = api.ask { screen(after) }
                if (screen.version != after) {
                    val before = _state.value.screen
                    ids.moved { uuid -> before?.card(uuid) != screen.card(uuid) }
                    readAt = SystemClock.elapsedRealtime()
                    deskTime = screen.snapshot.now
                    _state.update { st ->
                        st.copy(
                            screen = screen, unpaired = false, status = st.status.copy(away = null),
                            // One that has left the list is not open any more.
                            openCard = st.openCard?.takeIf { screen.card(it) != null },
                        )
                    }
                    refreshPage()
                } else {
                    _state.update { it.copy(unpaired = false, status = it.status.copy(away = null)) }
                    // Opened while the desk was away, the card has no buttons yet.
                    if (_state.value.openCard != null && _state.value.page == null) refreshPage()
                }
            } catch (e: CancellationException) {
                // Left the screen, or paired again: not a problem to show.
                throw e
            } catch (e: NewerDesk) {
                away(e.message)
                delay(60_000)
            } catch (e: ApiError) {
                away(e.message ?: "The desk said no.")
                if (e.status == 401) {
                    // The pair screen says why it is there, not what failed before.
                    _state.update { it.copy(unpaired = true, status = it.status.copy(problem = null)) }
                    return
                }
                delay(10_000)
            } catch (e: Exception) {
                away(e.message ?: "Can't reach the desk.")
                delay(5_000)
            }
        }
    }

    /** When the screen was read, on this phone's clock, and the desk's time then. */
    private var readAt = 0L
    private var deskTime = 0L

    /** Moves the desk's time on between readings, so "held 12 min" keeps counting. */
    private suspend fun tick() {
        while (true) {
            delay(30_000)
            val now = deskTime + (SystemClock.elapsedRealtime() - readAt) / 1000
            _state.update { st ->
                val screen = st.screen ?: return@update st
                st.copy(screen = screen.copy(snapshot = screen.snapshot.copy(now = now)))
            }
        }
    }

    private fun away(why: String?) = _state.update { it.copy(status = it.status.copy(away = why)) }

    fun tab(id: String) {
        _state.update { it.copy(tab = id, status = it.status.copy(problem = null)) }
        if (id == "log") markLooked()
    }

    /** "Since you looked" counts from the next time the Log is opened. */
    private fun markLooked() {
        val now = _state.value.screen?.snapshot?.now ?: return
        val before = Store.lastLook(ctx)
        Store.setLastLook(ctx, now)
        _state.update { it.copy(since = if (before == 0L) now else before) }
    }

    fun open(uuid: String?) {
        _state.update {
            it.copy(
                openCard = uuid, page = if (uuid == it.page?.uuid) it.page else null,
                status = it.status.copy(problem = null),
            )
        }
        if (uuid != null) refreshPage()
    }

    /** The card's page being read: an older answer must not come after a newer one. */
    private var paging: Job? = null

    private fun refreshPage() {
        paging?.cancel()
        val uuid = _state.value.openCard ?: return
        val api = api() ?: return
        paging = viewModelScope.launch {
            val page = runCatching { api.ask { page(uuid) } }.getOrNull()
            if (page != null && _state.value.openCard == uuid) _state.update { it.copy(page = page) }
        }
    }

    private val ids = Ids()
    private val sending = mutableSetOf<Pair<String, String?>>()

    /**
     * Hands words to the desk, about [card] when one is open, and tells
     * [done] whether they went through. The same words are not sent again
     * while they are on their way.
     */
    fun say(text: String, card: String?, done: (Boolean) -> Unit = {}) = sayAll(listOf(text to card), done)

    /** Several things one after another, up to the first that fails. */
    fun sayAll(words: List<Pair<String, String?>>, done: (Boolean) -> Unit = {}) {
        val api = api() ?: return done(false)
        if (words.any { it in sending }) return done(false)
        sending += words
        _state.update { it.copy(status = it.status.copy(busy = true, problem = null, line = null)) }
        viewModelScope.launch {
            // What was said just before the app was left is still sent, all of it.
            withContext(NonCancellable) {
                var went = true
                try {
                    for ((text, card) in words) sayOne(api, text, card)
                } catch (e: Exception) {
                    went = false
                    // A desk that is not there is a problem only until it is.
                    if (e is IOException && e !is ApiError) away(e.message ?: "Can't reach the desk.")
                    else _state.update { it.copy(status = it.status.copy(problem = e.message ?: "That did not work.", away = null)) }
                } finally {
                    sending -= words.toSet()
                }
                // After a failure too: the desk may have done some of it.
                Watch.now(ctx)
                _state.update { it.copy(status = it.status.copy(busy = sending.isNotEmpty())) }
                done(went)
            }
        }
    }

    private suspend fun sayOne(api: Api, text: String, card: String?) {
        val id = ids.of(text, card)
        val said = try {
            api.ask { say(text, card, id) }
        } catch (e: ApiError) {
            // The desk refused, which is an answer.
            ids.answered(text, card)
            throw e
        }
        when {
            said.view != null -> {
                _state.update { it.copy(tab = said.view, openCard = null) }
                if (said.view == "log") markLooked()
            }
            said.new != null -> {
                val added = api.ask { add(said.new, "", "", mine = false, note = "", id = "$id-add") }
                did(added)
                ids.answered(text, card)
                return
            }
        }
        ids.answered(text, card)
        did(said)
        // A finished card leaves the sheet; anything else stays open.
        val closes = said.result?.let { it.startsWith("Finished") || it.startsWith("Ruled") } == true
        if (closes) _state.update { if (it.openCard == card) it.copy(openCard = null, page = null) else it }
    }

    /** Why something else was refused stays: this is not its answer. */
    private fun did(said: Said) =
        _state.update { it.copy(status = it.status.copy(away = null, line = said.result ?: said.said)) }

    /** A `waybill://pair` link from the camera, a page or another app: it waits for a yes. */
    fun propose(link: String) {
        val pairing = Pairing.parse(link)
        if (pairing == null) {
            _state.update { it.copy(status = it.status.copy(problem = "That is not a waybill pair link.")) }
            return
        }
        if (pairing == _state.value.pairing && !_state.value.unpaired) return
        if (pairing != _state.value.proposed) joining?.cancel()
        _state.update { it.copy(proposed = pairing) }
    }

    /** The pairing on its way, for as long as it can be taken back. */
    private var joining: Job? = null

    fun dismiss() {
        joining?.cancel()
        _state.update { it.copy(proposed = null) }
    }

    /** Pairs with the desk from a `waybill://pair` link, checking it answers first. */
    fun pair(link: String, done: (String?) -> Unit) {
        pair(Pairing.parse(link) ?: return done("That is not a waybill pair link."), done)
    }

    fun pair(pairing: Pairing, done: (String?) -> Unit) {
        joining?.cancel()
        joining = viewModelScope.launch {
            val hello = runCatching { Api(pairing).ask { hello() } }
            hello.onSuccess {
                Store.pair(ctx, pairing)
                _state.update { s ->
                    s.copy(
                        pairing = pairing, proposed = null, unpaired = false, pairings = s.pairings + 1,
                        screen = null, openCard = null, page = null, status = Status(),
                    )
                }
                Watch.schedule(ctx)
                Watch.now(ctx)
                done(null)
            }.onFailure {
                if (it is CancellationException) throw it
                done(it.message ?: "The desk did not answer.")
            }
        }
    }
}
