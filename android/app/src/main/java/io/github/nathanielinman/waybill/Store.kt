package io.github.nathanielinman.waybill

import android.content.Context
import android.content.SharedPreferences
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.edit

/**
 * What the app keeps between runs, in its private preferences (no backup:
 * a token is good for this install only).
 */
object Store {
    private const val URL = "url"
    private const val TOKEN = "token"
    private const val SEEN = "seen"
    private const val LAST_LOOK = "last_look"
    private const val GLANCE = "glance"
    private const val GLANCE_AT = "glance_at"
    private const val TROUBLE = "trouble"

    private fun prefs(ctx: Context): SharedPreferences =
        ctx.applicationContext.getSharedPreferences("waybill", Context.MODE_PRIVATE)

    fun pairing(ctx: Context): Pairing? {
        val p = prefs(ctx)
        val url = p.getString(URL, null) ?: return null
        val token = p.getString(TOKEN, null) ?: return null
        return Pairing(url, token)
    }

    /** Pairs with a desk. Nothing the last one said stays, its notifications included. */
    fun pair(ctx: Context, pairing: Pairing) {
        prefs(ctx).edit {
            putString(URL, pairing.url)
            putString(TOKEN, pairing.token)
            remove(SEEN)
            remove(GLANCE)
            remove(GLANCE_AT)
            remove(TROUBLE)
        }
        NotificationManagerCompat.from(ctx).cancelAll()
    }

    /**
     * What a notification has already been shown for: each by its uuid, with
     * "alarm" for one and what it asked for a decision.
     */
    fun seen(ctx: Context): Set<String> = prefs(ctx).getStringSet(SEEN, emptySet()) ?: emptySet()

    fun setSeen(ctx: Context, uuids: Set<String>) = prefs(ctx).edit { putStringSet(SEEN, uuids) }

    /** When the Log was last looked at, in the desk's seconds, for "since you left". */
    fun lastLook(ctx: Context): Long = prefs(ctx).getLong(LAST_LOOK, 0)

    fun setLastLook(ctx: Context, at: Long) = prefs(ctx).edit { putLong(LAST_LOOK, at) }

    /** The last glance, so the widget and the tile draw something while the desk is away. */
    fun glance(ctx: Context): Glance? =
        prefs(ctx).getString(GLANCE, null)?.let { runCatching { wireJson.decodeFromString<Glance>(it) }.getOrNull() }

    fun setGlance(ctx: Context, g: Glance, at: Long = System.currentTimeMillis()) = prefs(ctx).edit {
        putString(GLANCE, wireJson.encodeToString(Glance.serializer(), g))
        putLong(GLANCE_AT, at)
        remove(TROUBLE)
    }

    /** When the desk last answered, in milliseconds; 0 for never. */
    fun glanceAt(ctx: Context): Long = prefs(ctx).getLong(GLANCE_AT, 0)

    /** Why the last look at the desk got no answer; null when it did. */
    fun trouble(ctx: Context): String? = prefs(ctx).getString(TROUBLE, null)

    fun setTrouble(ctx: Context, why: String) = prefs(ctx).edit { putString(TROUBLE, why) }
}

/**
 * How far to trust the last glance. The lamp on the home screen must not
 * say "calm" for a desk nobody has heard from.
 */
data class Freshness(
    /** "14:05", or "Tue 14:05" on another day; null before the first answer. */
    val asOf: String?,
    /** What is wrong, in a few words; null while the glance can be trusted. */
    val problem: String?,
) {
    /** The same where only a few letters fit, as under the tile. */
    val short: String
        get() = when (problem) {
            REFUSED -> "pair it again"
            NEWER -> "update this app"
            UNREADABLE -> "list unreadable"
            else -> if (asOf != null) "no news since $asOf" else "no answer yet"
        }

    companion object {
        /** Three looks missed: Android runs them 15 minutes apart, loosely. */
        const val OLD = 50 * 60_000L

        const val REFUSED = "The desk refused this phone: pair it again"
        const val NEWER = "The desk is newer: update this app"
        const val UNREADABLE = "The task list could not be read"

        fun of(ctx: Context, now: Long = System.currentTimeMillis()): Freshness =
            of(Store.glanceAt(ctx), Store.trouble(ctx), now)

        fun of(at: Long, trouble: String?, now: Long): Freshness {
            if (at == 0L) return Freshness(null, trouble)
            val zone = java.time.ZoneId.systemDefault()
            val then = java.time.Instant.ofEpochMilli(at).atZone(zone)
            val today = java.time.Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
            val pattern = if (then.toLocalDate() == today) "HH:mm" else "EEE HH:mm"
            val asOf = then.format(java.time.format.DateTimeFormatter.ofPattern(pattern))
            return Freshness(asOf, trouble ?: "No news from the desk".takeIf { now - at > OLD })
        }

        /** What a failed look says about the desk. */
        fun trouble(e: Throwable): String = when {
            e is ApiError && e.status == 401 -> REFUSED
            e is ApiError -> "The desk answered with an error"
            e is NewerDesk -> NEWER
            else -> "Can't reach the desk"
        }
    }
}
