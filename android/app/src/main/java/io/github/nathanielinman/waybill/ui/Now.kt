package io.github.nathanielinman.waybill.ui

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.nathanielinman.waybill.LocalColors
import io.github.nathanielinman.waybill.NowHero
import io.github.nathanielinman.waybill.QueueItem
import io.github.nathanielinman.waybill.RoomCounts
import io.github.nathanielinman.waybill.Screen
import io.github.nathanielinman.waybill.SendMove
import io.github.nathanielinman.waybill.Type
import io.github.nathanielinman.waybill.ago
import io.github.nathanielinman.waybill.span

private fun copyGoLine(context: android.content.Context, go: String) {
    context.getSystemService(ClipboardManager::class.java)
        ?.setPrimaryClip(ClipData.newPlainText("go line", go))
}

@Composable
private fun RoomStrip(room: RoomCounts) {
    val c = LocalColors.current
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(c.well)
            .border(1.dp, c.border, RoundedCornerShape(10.dp))
            .padding(horizontal = 10.dp, vertical = 7.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (room.alarms > 0) {
            T("●${room.alarms} alarm", Type.small, c.bad, bold = true)
        }
        if (room.external > 0) {
            T("◈${room.external} ext", Type.small, c.accent, bold = true)
        }
        if (room.stale > 0) {
            T("✕${room.stale} stale", Type.small, c.orange, bold = true)
        }
        T("●${room.running} run", Type.small, c.ok, bold = true)
        T("●${room.idle} send", Type.small, c.accent, bold = true)
        T("◆${room.clicks} clicks", Type.small, c.violet, bold = true)
        T("■${room.bottlenecks} block", Type.small, c.warn, bold = true)
    }
}

@Composable
private fun ActionButton(
    text: String,
    accent: Color,
    filled: Boolean = false,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val c = LocalColors.current
    Box(
        modifier
            .clip(RoundedCornerShape(8.dp))
            .border(1.dp, accent.copy(alpha = if (filled) 0.9f else 0.55f), RoundedCornerShape(8.dp))
            .background(accent.copy(alpha = if (filled) 0.28f else 0.14f))
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 7.dp),
        contentAlignment = Alignment.Center,
    ) {
        T(text, Type.small, if (filled) c.bright else accent, bold = true, lines = 1)
    }
}

@Composable
private fun HeroCard(screen: Screen, hero: NowHero, hasNext: Boolean, onSkip: () -> Unit, acts: Acts) {
    val c = LocalColors.current
    val s = screen.snapshot
    val context = LocalContext.current
    var copied by remember(hero.go) { mutableStateOf(false) }

    val queueItem = if (hero.kind == "queue") screen.now.queue.firstOrNull { it.id == hero.id } else null
    val card = hero.uuid?.let(screen::card) ?: hero.lead?.let(screen::card)
    val accent = when (hero.kind) {
        "alarm" -> c.bad
        "queue" -> if (queueItem?.urgent == true) c.bad else c.accent
        "stale" -> c.orange
        "pick", "heads_up", "call" -> c.violet
        "send", "resume" -> c.ok
        else -> c.warn
    }
    val kicker = when (hero.kind) {
        "alarm" -> "● ALARM · FIX FIRST"
        "queue" -> if (queueItem?.urgent == true) "◈ SIGNAL BOX · TOUCH NEEDED" else "◈ 10-MIN QUEUE · ~${queueItem?.est_mins ?: 5}m"
        "stale" -> "✕ STALE SESSION"
        "resume" -> "▶ RESUME YOUR START"
        "pick" -> "◆ DO THIS NEXT · 5s"
        "heads_up" -> "◆ QUICK CHECK"
        "send" -> "▶ DO THIS NEXT · SEND"
        "call" -> "◆ YOUR CALL"
        else -> if ((card?.frees?.size ?: 0) > 0) "■ HIGHEST LEVERAGE" else "■ YOUR HANDS"
    }
    val title = when (hero.kind) {
        "send" -> "Send an agent to ${hero.project.orEmpty()} (${hero.ready} ready)"
        "queue" -> queueItem?.title ?: "External queue item"
        else -> card?.title ?: hero.option.orEmpty()
    }
    val sub = when (hero.kind) {
        "alarm" -> card?.let { "opened ${ago(s.now - it.entry)} · red lamp active" }
        "queue" -> queueItem?.detail?.takeIf { it.isNotEmpty() }
        "stale" -> card?.hold?.who?.takeIf { it.isNotEmpty() }?.let { "left by $it" }
        "pick" -> card?.why?.let { "Why: $it" }
        "heads_up" -> card?.heads_ups?.firstOrNull()?.let { "went ahead with ${it.pick}" }
        "send" -> card?.title?.let { "Lead: $it" }
        "call" -> card?.why?.let { "Open: $it" }
        "hands" -> card?.checks?.let { "${it.done}/${it.total} note checks done" }
            ?: card?.let { if (it.frees.isNotEmpty()) "unlocks ${it.frees.size} tasks" else "unblocked" }
        else -> null
    }
    val primaryLabel = when (hero.kind) {
        "alarm", "resume", "call" -> "Open card"
        "queue" -> if (queueItem?.url != null) queueItem.action_label.ifEmpty { "Open" } else "Act on desktop"
        "stale" -> "Stop task"
        "pick" -> "Take: ${hero.option.orEmpty()}"
        "heads_up" -> "Keep picks"
        "send" -> if (copied) "Copied go line" else "Copy go line"
        else -> "Start task"
    }
    val onPrimary: () -> Unit = {
        when (hero.kind) {
            "alarm", "resume", "call" -> hero.uuid?.let(acts::open)
            "queue" -> queueItem?.url?.let { u ->
                if (u.startsWith("https://") || u.startsWith("http://")) {
                    context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(u)))
                }
            }
            "stale" -> hero.uuid?.let { acts.say("stop", it) }
            "pick" -> if (hero.uuid != null && hero.option != null) acts.say("rule ${hero.option}", hero.uuid)
            "heads_up" -> hero.uuid?.let { acts.say("keep", it) }
            "send" -> hero.go?.let {
                copyGoLine(context, it)
                copied = true
            }
            "hands" -> hero.uuid?.let { acts.say("start", it) }
        }
    }

    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(accent.copy(alpha = 0.12f))
            .border(1.dp, accent.copy(alpha = 0.62f), RoundedCornerShape(12.dp))
            .clickable(enabled = card != null) { card?.uuid?.let(acts::open) }
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            T(kicker, Type.tiny.copy(letterSpacing = 0.8.sp), accent, Modifier.weight(1f), bold = true)
            (card?.project ?: hero.project)?.takeIf { it.isNotEmpty() }?.let { Project(it) }
        }
        T(title, Type.title.copy(fontSize = 16.sp), c.bright, lines = 2, bold = true)
        sub?.let {
            T(it, Type.small.copy(fontStyle = FontStyle.Italic), c.dim, lines = 2)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            ActionButton(primaryLabel, accent, filled = true, modifier = Modifier.weight(1f), onClick = onPrimary)
            if (hasNext) {
                Box(
                    Modifier
                        .clip(RoundedCornerShape(8.dp))
                        .border(1.dp, c.border, RoundedCornerShape(8.dp))
                        .background(c.tile)
                        .clickable(onClick = onSkip)
                        .padding(horizontal = 12.dp, vertical = 7.dp),
                ) {
                    T("Skip", Type.small, c.dim, bold = true)
                }
            }
        }
    }
}

@Composable
private fun SendCard(screen: Screen, move: SendMove, others: List<SendMove>, acts: Acts) {
    val c = LocalColors.current
    val context = LocalContext.current
    var copied by remember(move.go) { mutableStateOf(false) }
    val lead = move.lead?.let(screen::card)
    val row = screen.roster.rows.firstOrNull { it.project == move.project }

    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(11.dp))
            .background(c.tile)
            .border(1.dp, c.border, RoundedCornerShape(11.dp))
            .clickable(enabled = lead != null) { lead?.uuid?.let(acts::open) },
    ) {
        Box(Modifier.width(3.dp).height(92.dp).background(c.ok))
        Column(
            Modifier.weight(1f).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                T("▶ Send: ${move.project}", Type.title, c.bright, bold = true, lines = 1)
                T("(${move.ready} ready)", Type.small, c.ok, lines = 1)
                Spacer(Modifier.weight(1f))
                ActionButton(if (copied) "Copied" else "Send", c.ok) {
                    copyGoLine(context, move.go)
                    copied = true
                }
            }
            lead?.let { T(it.title, Type.small, c.dim, lines = 1) }
            row?.let { LaneBar(it, screen.roster.most, Modifier.fillMaxWidth()) }
            if (others.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    others.take(3).forEach { m ->
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .background(c.well)
                                .border(1.dp, c.border, RoundedCornerShape(6.dp))
                                .clickable { copyGoLine(context, m.go) }
                                .padding(horizontal = 7.dp, vertical = 3.dp),
                        ) {
                            T("${m.project} · ${m.ready}", Type.small, c.fg, lines = 1)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MiniFanOut(targets: List<String>, more: Int) {
    val c = LocalColors.current
    val shown = targets.take(3)
    if (shown.isEmpty()) return
    val h = when (shown.size) {
        1 -> 28.dp
        2 -> 44.dp
        else -> 60.dp
    }
    Row(Modifier.fillMaxWidth().height(h), verticalAlignment = Alignment.CenterVertically) {
        Canvas(Modifier.width(72.dp).height(h)) {
            val rx = 14.dp.toPx()
            val ry = size.height / 2f
            val tx = size.width - 7.dp.toPx()
            val ys = when (shown.size) {
                1 -> listOf(ry)
                2 -> listOf(size.height * 0.28f, size.height * 0.72f)
                else -> listOf(size.height * 0.18f, size.height * 0.50f, size.height * 0.82f)
            }
            ys.forEach { ty ->
                val mx = (rx + tx) / 2f
                val path = Path().apply {
                    moveTo(rx, ry)
                    cubicTo(mx, ry, mx, ty, tx, ty)
                }
                drawPath(path, c.warn.copy(alpha = 0.52f), style = Stroke(2.dp.toPx(), cap = StrokeCap.Round))
            }
            drawRoundRect(
                c.warn.copy(alpha = 0.22f),
                Offset(rx - 9.dp.toPx(), ry - 9.dp.toPx()),
                Size(18.dp.toPx(), 18.dp.toPx()),
                CornerRadius(4.dp.toPx()),
            )
            drawRoundRect(
                c.warn,
                Offset(rx - 5.5.dp.toPx(), ry - 5.5.dp.toPx()),
                Size(11.dp.toPx(), 11.dp.toPx()),
                CornerRadius(2.5.dp.toPx()),
            )
            ys.forEach { ty ->
                drawCircle(c.well, 4.dp.toPx(), Offset(tx, ty))
                drawCircle(c.accent, 4.dp.toPx(), Offset(tx, ty), style = Stroke(1.8.dp.toPx()))
            }
        }
        Column(Modifier.weight(1f).padding(start = 6.dp), verticalArrangement = Arrangement.SpaceEvenly) {
            shown.forEachIndexed { idx, name ->
                val text = if (idx == shown.lastIndex && more > 0) "+$more more" else name
                T(text, Type.small, if (idx == shown.lastIndex && more > 0) c.dim else c.fg, lines = 1)
            }
        }
    }
}

@Composable
private fun HandsCard(screen: Screen, uuid: String, acts: Acts) {
    val c = LocalColors.current
    val card = screen.card(uuid) ?: return
    val targets = screen.cards(card.frees).map { it.title }
    val more = (targets.size - 3).coerceAtLeast(0)

    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(11.dp))
            .background(c.tile)
            .border(1.dp, c.border, RoundedCornerShape(11.dp))
            .clickable { acts.open(card.uuid) },
    ) {
        Box(Modifier.width(3.dp).height(110.dp).background(c.warn))
        Column(
            Modifier.weight(1f).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                T(card.title, Type.title, c.bright, Modifier.weight(1f), lines = 2, bold = true)
                if (card.frees.isNotEmpty()) Chip("frees ${card.frees.size}", "warn")
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Project(card.project)
                Priority(card.priority)
                T("open ${span(screen.snapshot.now - card.entry)}", Type.small, c.dim)
            }
            if (targets.isNotEmpty()) {
                MiniFanOut(targets, more)
            }
            card.checks?.let { ch ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Bar(ch.done.toFloat() / ch.total.coerceAtLeast(1), c.warn, Modifier.weight(1f))
                    T("${ch.done}/${ch.total} checks", Type.small, c.dim)
                }
            }
            ActionButton("Start task", c.warn, modifier = Modifier.fillMaxWidth()) {
                acts.say("start", card.uuid)
            }
        }
    }
}

@Composable
private fun QuickClicksCard(screen: Screen, acts: Acts) {
    val c = LocalColors.current
    val n = screen.now
    if (n.quick.isEmpty() && n.open_calls.isEmpty()) return
    Tile(border = c.violet.copy(alpha = 0.5f)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            T("◆ Quick Clicks", Type.tiny.copy(letterSpacing = 0.8.sp), c.violet, Modifier.weight(1f), bold = true)
            if (n.quick.isNotEmpty()) key(n.quick) {
                T(
                    "Approve all", Type.small, c.violet,
                    Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .border(1.dp, c.violet.copy(alpha = 0.6f), RoundedCornerShape(6.dp))
                        .clickable {
                            val words = n.quick.mapNotNull { item ->
                                when (item.kind) {
                                    "pick" -> item.option?.let { "rule $it" to item.uuid }
                                    "heads_up" -> "keep" to item.uuid
                                    else -> null
                                }
                            }
                            if (words.isNotEmpty()) acts.sayAll(words)
                        }
                        .padding(horizontal = 9.dp, vertical = 3.dp),
                    bold = true,
                )
            }
        }
        val ruled = n.room.picks_taken + n.room.picks_passed
        if (ruled > 0) {
            T("${n.room.picks_taken} of $ruled rulings took the agent's pick", Type.small, c.dim)
        }
        n.quick.take(3).forEach { item ->
            val card = screen.card(item.uuid)
            val label = when (item.kind) {
                "pick" -> "✓ ${item.option ?: card?.title.orEmpty()}"
                else -> "✓ Keep: ${card?.title.orEmpty()}"
            }
            key(item) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(7.dp))
                        .background(c.well)
                        .border(1.dp, c.violet.copy(alpha = 0.4f), RoundedCornerShape(7.dp))
                        .clickable {
                            when (item.kind) {
                                "pick" -> item.option?.let { acts.say("rule $it", item.uuid) }
                                "heads_up" -> acts.say("keep", item.uuid)
                            }
                        }
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                ) {
                    T(label, Type.small, c.bright, lines = 1)
                }
            }
        }
    }
}

@Composable
private fun ExternalQueueCard(items: List<QueueItem>) {
    val c = LocalColors.current
    val context = LocalContext.current
    val urgent = items.any { it.urgent }
    Tile(border = (if (urgent) c.bad else c.accent).copy(alpha = 0.55f)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            T("◈ 10-Min Queue", Type.tiny.copy(letterSpacing = 0.8.sp), if (urgent) c.bad else c.accent, Modifier.weight(1f), bold = true)
            T("${items.size} external", Type.small, c.dim)
        }
        items.take(4).forEach { q ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(7.dp))
                    .background(c.well)
                    .border(1.dp, c.border, RoundedCornerShape(7.dp))
                    .clickable(enabled = q.url != null) {
                        q.url?.takeIf { it.startsWith("https://") || it.startsWith("http://") }?.let { u ->
                            context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(u)))
                        }
                    }
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f)) {
                    T("${q.source_label}: ${q.title}", Type.small, c.bright, lines = 1)
                    if (q.detail.isNotEmpty()) T(q.detail, Type.tiny, c.dim, lines = 1)
                }
                T("~${q.est_mins}m", Type.tiny, if (q.urgent) c.bad else c.accent, bold = true)
            }
        }
    }
}

/** Now (Tab 0): zero-thought overview matching the desktop Signal Board. */
@Composable
fun NowView(screen: Screen, acts: Acts) {
    val c = LocalColors.current
    val n = screen.now
    val firstKey = n.hero.firstOrNull()?.let { "${it.kind}:${it.uuid}:${it.project}" }
    var skipIdx by remember(firstKey) { mutableIntStateOf(0) }
    val hero = n.hero.getOrNull(if (n.hero.isEmpty()) 0 else skipIdx % n.hero.size)
    val dimDeck = n.alarms.isNotEmpty()

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        item { RoomStrip(n.room) }

        if (hero == null) {
            item {
                Column(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(c.ok.copy(alpha = 0.1f))
                        .border(1.dp, c.ok.copy(alpha = 0.42f), RoundedCornerShape(12.dp))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Box(
                            Modifier.size(34.dp).clip(CircleShape).background(c.ok.copy(alpha = 0.18f))
                                .border(1.dp, c.ok, CircleShape),
                            contentAlignment = Alignment.Center,
                        ) {
                            T("✓", Type.title, c.ok, bold = true)
                        }
                        Column {
                            T("All clear. Agents have it.", Type.title, c.bright, bold = true)
                            T("Nothing waits on you, and no project is idle.", Type.small, c.dim)
                        }
                    }
                }
            }
        } else {
            item {
                // A press belongs to the move it was made on, here and below:
                // when another takes its place under the finger, it is lost.
                key(hero.kind, hero.uuid, hero.project, hero.option) {
                    HeroCard(
                        screen = screen,
                        hero = hero,
                        hasNext = n.hero.size > 1,
                        onSkip = { skipIdx = (skipIdx + 1) % n.hero.size },
                        acts = acts,
                    )
                }
            }
            if (hero.kind == "alarm" && n.stale.isNotEmpty()) {
                val staleCard = screen.card(n.stale.first())
                if (staleCard != null) {
                    item {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(9.dp))
                                .dashed(c.orange.copy(alpha = 0.6f), 9.dp)
                                .padding(horizontal = 10.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                T("✕ Crashed · ${staleCard.project}", Type.small, c.orange, bold = true)
                                T(staleCard.title, Type.small, c.dim, lines = 1)
                            }
                            key(staleCard.uuid) { ActionButton("Stop", c.orange) { acts.say("stop", staleCard.uuid) } }
                        }
                    }
                }
            }
            if (n.queue.isNotEmpty()) {
                item { ExternalQueueCard(n.queue) }
            }
            item {
                Box(Modifier.alpha(if (dimDeck) 0.5f else 1f)) {
                    QuickClicksCard(screen, acts)
                }
            }
            n.send.firstOrNull()?.let { top ->
                item {
                    Box(Modifier.alpha(if (dimDeck) 0.5f else 1f)) {
                        key(top.project) { SendCard(screen, top, n.send.drop(1), acts) }
                    }
                }
            }
            n.hands.firstOrNull()?.let { topId ->
                item {
                    Box(Modifier.alpha(if (dimDeck) 0.5f else 1f)) {
                        key(topId) { HandsCard(screen, topId, acts) }
                    }
                }
            }
        }

        if (n.running.isNotEmpty()) {
            item { Section("Running") }
            items(n.running, key = { "run:" + it.uuid }) { r ->
                val card = screen.card(r.uuid) ?: return@items
                val color = if (r.stale && !r.person) c.orange else c.ok
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(c.well)
                        .border(1.dp, c.border, RoundedCornerShape(8.dp))
                        .clickable { acts.open(card.uuid) }
                        .padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Dot(color, 7.dp)
                    T(card.project, Type.small, c.bright, bold = true)
                    T(card.title, Type.small, c.dim, Modifier.weight(1f), lines = 1)
                    T(span(screen.snapshot.now - (card.started ?: card.entry)), Type.small, color, bold = true)
                }
            }
        }
    }
}
