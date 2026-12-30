package io.github.nathanielinman.waybill

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.compose.ui.graphics.toArgb
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Looks at the desk now and then while the app is closed: the glance
 * feeds the widget and the tile, and a new decision or alarm becomes a
 * notification whose buttons are the decision's options.
 */
class Watch(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {

    override suspend fun doWork(): Result {
        // One look at a time: a slow one must not write over a newer one.
        one.withLock { look() }
        return Result.success()
    }

    private suspend fun look() {
        val pairing = Store.pairing(applicationContext) ?: return
        val answer = runCatching { Api(pairing).ask { glance() } }
        // Paired with another desk meanwhile: this one's news is not for it.
        if (Store.pairing(applicationContext) != pairing) return
        answer
            .onSuccess { glance ->
                // A list that could not be read says nothing about what waits
                // or what is settled: what it last said stays, with the reason.
                if (glance.lamp.state == "error") {
                    Store.setTrouble(applicationContext, glance.lamp.why.trimEnd('.'))
                } else {
                    Store.setGlance(applicationContext, glance)
                    Notices.show(applicationContext, glance)
                }
            }
            .onFailure {
                // Replaced by a newer look, which will say for itself.
                if (it is kotlinx.coroutines.CancellationException) throw it
                Store.setTrouble(applicationContext, Freshness.trouble(it))
            }
        WidgetProvider.update(applicationContext)
        LampTile.refresh(applicationContext)
    }

    companion object {
        private val one = Mutex()
        private const val PERIODIC = "watch"
        private const val ONCE = "watch-now"

        /**
         * Every 15 minutes, the shortest Android allows. Without a network
         * too: the widget then says the desk is out of reach. UPDATE, so an
         * install that still waits for a network stops doing so.
         */
        fun schedule(ctx: Context) {
            val req = PeriodicWorkRequestBuilder<Watch>(15, TimeUnit.MINUTES).build()
            WorkManager.getInstance(ctx).enqueueUniquePeriodicWork(PERIODIC, ExistingPeriodicWorkPolicy.UPDATE, req)
        }

        /** Right away, after something changed from this phone. */
        fun now(ctx: Context) {
            val req = OneTimeWorkRequestBuilder<Watch>().build()
            WorkManager.getInstance(ctx).enqueueUniqueWork(ONCE, ExistingWorkPolicy.REPLACE, req)
        }
    }
}

/** The notifications: one per open decision and per alarm. */
object Notices {
    const val DECISIONS = "decisions"
    const val ALARMS = "alarms"
    const val EXTRA_CARD = "card"
    const val EXTRA_WORDS = "words"
    const val EXTRA_NOTICE = "notice"
    const val EXTRA_ID = "id"
    const val REPLY = "reply"

    fun channels(ctx: Context) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(DECISIONS, "Decisions", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "A decision an agent filed for you, with its options as buttons"
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(ALARMS, "Alarms", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "Something broke and should be looked at first"
            },
        )
    }

    fun id(uuid: String) = uuid.hashCode()

    /** Opens the app on a card. */
    fun openCard(ctx: Context, uuid: String): PendingIntent {
        val i = Intent(ctx, MainActivity::class.java)
            .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(EXTRA_CARD, uuid)
        return PendingIntent.getActivity(ctx, uuid.hashCode(), i, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    }

    private fun sayIntent(ctx: Context, uuid: String, words: String, code: Int, ask: String, mutable: Boolean = false): PendingIntent {
        val i = Intent(ctx, SayReceiver::class.java)
            .putExtra(EXTRA_CARD, uuid)
            .putExtra(EXTRA_WORDS, words)
            .putExtra(EXTRA_NOTICE, id(uuid))
            .putExtra(EXTRA_ID, ask)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or if (mutable) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE
        return PendingIntent.getBroadcast(ctx, code, i, flags)
    }

    fun show(ctx: Context, g: Glance) {
        if (!allowed(ctx)) return
        val nm = NotificationManagerCompat.from(ctx)
        val seen = Store.seen(ctx)
        val now = g.alarms.associateWith { "${it.uuid} alarm" } + g.decisions.associateWith { asked(g, it) }
        // What closed since: its notification goes too.
        val open = now.keys.map { it.uuid }.toSet()
        seen.map { it.substringBefore(' ') }.filter { it !in open }.forEach { nm.cancel(id(it)) }
        // A version that kept no more than the uuid had shown these as well.
        fun isNew(card: Card) = now[card] !in seen && card.uuid !in seen
        g.alarms.filter(::isNew).forEach { card ->
            val n = NotificationCompat.Builder(ctx, ALARMS)
                .setSmallIcon(R.drawable.ic_lamp)
                .setColor(hex(g.tint.bad).toArgb())
                .setContentTitle("Something broke.")
                .setContentText(card.title)
                .setSubText(card.project)
                .setCategory(NotificationCompat.CATEGORY_ERROR)
                .setContentIntent(openCard(ctx, card.uuid))
                .setAutoCancel(true)
                .addAction(0, "Take it", sayIntent(ctx, card.uuid, "mine", id(card.uuid) + 1, UUID.randomUUID().toString()))
                .build()
            nm.notify(id(card.uuid), n)
        }
        g.decisions.filter(::isNew).forEach { nm.notify(id(it.uuid), decision(ctx, g, it).build()) }
        Store.setSeen(ctx, now.values.toSet())
    }

    /** What a decision asks, to tell when the same card asks something else. */
    private fun asked(g: Glance, card: Card) =
        "${card.uuid} ${(listOf(card.title) + g.options[card.uuid].orEmpty()).hashCode()}"

    /** Whether Android lets the app notify at all; before Android 13 nobody was asked. */
    private fun allowed(ctx: Context) =
        ContextCompat.checkSelfPermission(ctx, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    /**
     * Gives back an answer the desk did not take: its notification again,
     * with what was said in it. Android keeps the reply field spinning until
     * the notification changes. What was [sent] may still be done.
     */
    fun giveBack(ctx: Context, uuid: String, words: String, why: String, ask: String, sent: Boolean) {
        val g = Store.glance(ctx) ?: return
        val card = g.decisions.firstOrNull { it.uuid == uuid } ?: return
        if (!allowed(ctx)) return
        val text = "${if (sent) "No answer yet" else "Not sent"}: ${words.removePrefix("rule ")}. $why"
        val n = decision(ctx, g, card, ask)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOnlyAlertOnce(true)
        NotificationManagerCompat.from(ctx).notify(id(uuid), n.build())
    }

    /** A decision's notification. The desk does what is pressed in it once for each [ask]. */
    private fun decision(
        ctx: Context, g: Glance, card: Card, ask: String = UUID.randomUUID().toString(),
    ): NotificationCompat.Builder {
        val options = g.options[card.uuid].orEmpty()
        val b = NotificationCompat.Builder(ctx, DECISIONS)
            .setSmallIcon(R.drawable.ic_lamp)
            .setColor(hex(g.tint.warn).toArgb())
            .setContentTitle(card.title)
            .setContentText(options.joinToString(" · ").ifEmpty { "A decision waits on you." })
            .setSubText(card.project)
            .setCategory(NotificationCompat.CATEGORY_REMINDER)
            .setContentIntent(openCard(ctx, card.uuid))
            .setAutoCancel(true)
        // Android shows three buttons: the options, or two and a reply in your own words.
        val shown = if (options.size >= 3) options.take(3) else options
        shown.forEachIndexed { i, option ->
            b.addAction(0, option, sayIntent(ctx, card.uuid, "rule $option", id(card.uuid) + 1 + i, ask))
        }
        if (shown.size < 3) {
            val input = RemoteInput.Builder(REPLY).setLabel("Your ruling").build()
            val reply = NotificationCompat.Action.Builder(
                0, if (options.isEmpty()) "Rule" else "Something else",
                sayIntent(ctx, card.uuid, "rule", id(card.uuid) + 9, ask, mutable = true),
            ).addRemoteInput(input).build()
            b.addAction(reply)
        }
        return b
    }
}
