package io.github.nathanielinman.waybill.ui

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import io.github.nathanielinman.waybill.LocalColors
import io.github.nathanielinman.waybill.RosterRow
import io.github.nathanielinman.waybill.Screen
import io.github.nathanielinman.waybill.Type

/** How many projects the Desk shows before "Show all". */
private const val FOLDED = 4

/** The chip color for a verdict, as the board draws it. */
fun verdictKind(verdict: String) = when (verdict) {
    "send" -> "ok"
    "picks", "call" -> "violet"
    "hands" -> "warn"
    "running" -> "accent"
    else -> "plain"
}

/** A project's open cards by lane, on the roster's one scale. */
@Composable
fun LaneBar(row: RosterRow, most: Int, modifier: Modifier = Modifier) {
    val c = LocalColors.current
    val parts = listOf(
        row.doing to c.ok,
        row.ready to c.accent,
        row.decisions to c.violet,
        row.hands to c.warn,
        row.held to c.fg.copy(alpha = 0.3f),
        row.parked to c.dim.copy(alpha = 0.3f),
        (most - row.open).coerceAtLeast(0) to Color.Transparent,
    ).filter { it.first > 0 }
    Row(modifier.height(5.dp).clip(RoundedCornerShape(3.dp)).background(c.border)) {
        parts.forEach { (n, color) ->
            Box(Modifier.weight(n.toFloat()).height(5.dp).padding(end = 1.dp).background(color))
        }
    }
}

/** One project: its verdict, its lanes, the card the verdict is about, and Send. */
@Composable
fun RosterTile(screen: Screen, row: RosterRow, acts: Acts) {
    val c = LocalColors.current
    val context = LocalContext.current
    var copied by remember(row.go) { mutableStateOf(false) }
    Tile(onClick = row.lead?.let { { acts.open(it) } }) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Chip(row.name, verdictKind(row.verdict))
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Dot(c.project(row.project), 6.dp)
                T(row.project.ifEmpty { "no project" }, Type.title, c.bright, lines = 1)
            }
            if (row.picks.isNotEmpty() && row.verdict == "picks") {
                var taken by remember(row.picks) { mutableStateOf(false) }
                T(
                    if (taken) "Taking…" else if (row.picks.size == 1) "Take it" else "Take all", Type.small, c.violet,
                    Modifier.clip(RoundedCornerShape(6.dp)).border(1.dp, c.violet.copy(alpha = 0.6f), RoundedCornerShape(6.dp))
                        .clickable(enabled = !taken) {
                            taken = true
                            acts.sayAll(row.picks.map { "rule ${it.option}" to it.uuid }) { taken = it }
                        }
                        .padding(horizontal = 10.dp, vertical = 3.dp),
                )
            }
            row.go?.let { go ->
                T(
                    if (copied) "Copied" else "Send", Type.small, c.ok,
                    Modifier.clip(RoundedCornerShape(6.dp)).border(1.dp, c.ok.copy(alpha = 0.5f), RoundedCornerShape(6.dp))
                        .clickable {
                            context.getSystemService(ClipboardManager::class.java)
                                ?.setPrimaryClip(ClipData.newPlainText("go line", go))
                            copied = true
                        }
                        .padding(horizontal = 10.dp, vertical = 3.dp),
                )
            }
        }
        LaneBar(row, screen.roster.most, Modifier.fillMaxWidth())
        T(row.counts, Type.small, c.fg, lines = 1)
        row.lead?.let(screen::card)?.let { lead ->
            val pick = lead.pick?.takeIf { row.verdict == "picks" }
            T(if (pick != null) "${lead.title}: $pick" else lead.title, Type.small, c.dim, lines = 1)
        }
    }
}

/** The roster: which project an agent can be sent to, and which wait on you. */
@Composable
fun Roster(screen: Screen, acts: Acts) {
    val c = LocalColors.current
    val r = screen.roster
    if (r.rows.isEmpty() && r.waiting.isEmpty()) return
    var all by remember { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Section("Projects", Modifier.width(72.dp))
            T(r.tally, Type.small, c.dim, Modifier.padding(top = 8.dp).weight(1f), lines = 1)
        }
        val shown = if (all) r.rows else r.rows.take(FOLDED)
        shown.forEach { key(it.project, it.picks) { RosterTile(screen, it, acts) } }
        if (r.rows.size > FOLDED) {
            T(
                if (all) "Show fewer" else "Show all ${r.rows.size}", Type.small, c.accent,
                Modifier.clip(RoundedCornerShape(6.dp)).clickable { all = !all }.padding(vertical = 4.dp, horizontal = 2.dp),
            )
        }
        if (r.waiting.isNotEmpty()) {
            T("Waiting on a date or other work: ${r.waiting.joinToString(", ")}", Type.small, c.dim, lines = 2)
        }
    }
}
