package io.github.nathanielinman.waybill

import android.app.AlarmManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.os.Build
import android.os.SystemClock
import android.view.View
import android.widget.RemoteViews
import androidx.compose.ui.graphics.toArgb

/**
 * The drawer on the home screen: the lamp, the headline, the top of your
 * queue (decisions first) and the day's count, from the last glance.
 */
class WidgetProvider : AppWidgetProvider() {
    override fun onUpdate(ctx: Context, manager: AppWidgetManager, ids: IntArray) {
        ids.forEach { manager.updateAppWidget(it, views(ctx)) }
        // Not before there is a desk: with no other work waiting, each look
        // that ends would have Android ask for this update again.
        if (Store.pairing(ctx) != null) Watch.now(ctx)
    }

    companion object {
        private val ROWS = listOf(R.id.row1, R.id.row2, R.id.row3)

        fun update(ctx: Context) {
            val manager = AppWidgetManager.getInstance(ctx)
            val ids = manager.getAppWidgetIds(ComponentName(ctx, WidgetProvider::class.java))
            if (ids.isEmpty()) return
            ids.forEach { manager.updateAppWidget(it, views(ctx)) }
            whenOld(ctx, ids)
        }

        /**
         * Draws them again once this look is too old to trust, if no other
         * comes first: when looks stop, nothing else would say so. It wakes
         * no sleeping phone, and is due the moment somebody does.
         */
        private fun whenOld(ctx: Context, ids: IntArray) {
            val again = Intent(ctx, WidgetProvider::class.java)
                .setAction(AppWidgetManager.ACTION_APPWIDGET_UPDATE)
                .putExtra(AppWidgetManager.EXTRA_APPWIDGET_IDS, ids)
            ctx.getSystemService(AlarmManager::class.java).set(
                AlarmManager.ELAPSED_REALTIME,
                SystemClock.elapsedRealtime() + Freshness.OLD + 60_000,
                PendingIntent.getBroadcast(ctx, 0, again, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE),
            )
        }

        private fun views(ctx: Context): RemoteViews {
            val v = RemoteViews(ctx.packageName, R.layout.widget)
            val open = PendingIntent.getActivity(
                ctx, 0, Intent(ctx, MainActivity::class.java).setFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE,
            )
            v.setOnClickPendingIntent(R.id.widget, open)
            val g = Store.glance(ctx)
            val fresh = Freshness.of(ctx)
            if (g == null) {
                v.setTextViewText(R.id.count, "")
                v.setTextViewText(R.id.headline, when {
                    Store.pairing(ctx) == null -> "Open Waybill to pair it with your desk."
                    else -> fresh.problem?.let { "$it." } ?: "Waiting for the desk…"
                })
                ROWS.forEach { v.setViewVisibility(it, View.GONE) }
                return v
            }
            val tint = g.tint
            // A desk nobody has heard from lights no lamp.
            val lamp = hex(if (fresh.problem == null) tint.lamp else tint.dim).toArgb()
            paint(v, tint)
            v.setTextColor(R.id.lamp, lamp)
            v.setTextViewText(R.id.counts, "${g.counts.ready} ready · ${g.counts.doing} doing")
            v.setTextViewText(R.id.count, g.counts.yours.toString())
            v.setTextColor(R.id.count, lamp)
            v.setTextViewText(R.id.headline, 
                fresh.problem?.let { "$it. As of ${fresh.asOf}:" + " ${g.headline.count}" }
                    ?: listOfNotNull(g.headline.broke, g.headline.count, g.headline.holding).joinToString(" "),
            )
            val rows = g.alarms.map { "! ${it.title}" } +
                g.decisions.map { "◆ ${it.title}" } +
                g.rest.map { if (it.frees.isNotEmpty()) "${it.frees.size} ${it.title}" else "■ ${it.title}" }
            ROWS.forEachIndexed { i, id ->
                val text = rows.getOrNull(i)
                v.setViewVisibility(id, if (text == null) View.GONE else View.VISIBLE)
                v.setTextViewText(id, text ?: "")
            }
            v.setTextViewText(
                R.id.today,
                "${fresh.asOf} · ${g.counts.done} finished today, ${g.done_week} this week" +
                    if (g.dropped_week > 0) ", ${g.dropped_week} dropped" else "",
            )
            return v
        }

        /** The desk's own colors, as of the last glance. */
        private fun paint(v: RemoteViews, tint: Tint) {
            v.setTextColor(R.id.brand, hex(tint.bright).toArgb())
            v.setTextColor(R.id.counts, hex(tint.dim).toArgb())
            v.setTextColor(R.id.headline, hex(tint.fg).toArgb())
            v.setTextColor(R.id.today, hex(tint.ok).toArgb())
            ROWS.forEach { v.setTextColor(it, hex(tint.bright).toArgb()) }
            // Older Android can't tint a background here: it keeps the layout's.
            if (Build.VERSION.SDK_INT >= 31) {
                v.setColorStateList(R.id.widget, "setBackgroundTintList", ColorStateList.valueOf(hex(tint.panel).toArgb()))
                ROWS.forEach {
                    v.setColorStateList(it, "setBackgroundTintList", ColorStateList.valueOf(hex(tint.tile).toArgb()))
                }
            }
        }
    }
}
