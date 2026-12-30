package io.github.nathanielinman.waybill.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import io.github.nathanielinman.waybill.Card
import io.github.nathanielinman.waybill.Colors
import io.github.nathanielinman.waybill.LocalColors
import io.github.nathanielinman.waybill.Screen
import io.github.nathanielinman.waybill.Type
import kotlin.math.abs
import kotlin.math.sign
import kotlinx.coroutines.launch

fun laneColor(c: Colors, lane: String): Color = when (lane) {
    "ready" -> c.accent
    "doing" -> c.ok
    "yours" -> c.warn
    "done" -> c.ok.copy(alpha = 0.6f)
    else -> c.dim
}

/**
 * A card that acts when swiped: right finishes it, left starts it (or
 * stops it, once started). The words are the board's own `/` words.
 */
@Composable
fun SwipeCard(screen: Screen, card: Card, acts: Acts) {
    val c = LocalColors.current
    if (!card.open) {
        CardTile(screen.snapshot, card, acts)
        return
    }
    val left = if (card.lane == "doing") "stop" else "start"
    // Not the saveable kind: a swipe said once must not be said again when
    // the card scrolls back into view or the phone turns.
    val threshold = SwipeToDismissBoxDefaults.positionalThreshold
    val state = remember { SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, threshold) }
    val scope = rememberCoroutineScope()
    val say by rememberUpdatedState { words: String -> acts.say(words, card.uuid) }
    val toLeft by rememberUpdatedState(left)
    // Which way the finger went first: 1 to the end of the line (right,
    // where text runs that way), -1 to its start. The box counts so too.
    val went = remember { mutableFloatStateOf(0f) }
    // Let go past the threshold, a swipe says its words, and the card springs
    // back to wait for the desk to move it. One taken back in a hurry, a
    // little too far, is not one the other way. One value for as long as the
    // card is here: the box says a new one the same swipe again.
    val landed = remember {
        { to: SwipeToDismissBoxValue ->
            if (state.requireOffset() * went.floatValue >= 0) {
                when (to) {
                    SwipeToDismissBoxValue.StartToEnd -> say("done")
                    SwipeToDismissBoxValue.EndToStart -> say(toLeft)
                    SwipeToDismissBoxValue.Settled -> {}
                }
            }
            scope.launch { state.reset() }
            Unit
        }
    }
    val ahead = if (LocalLayoutDirection.current == LayoutDirection.Ltr) 1f else -1f
    SwipeToDismissBox(
        state,
        modifier = Modifier.pointerInput(ahead) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                went.floatValue = 0f
                do {
                    val finger = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id }
                    val dx = (finger ?: down).position.x - down.position.x
                    if (went.floatValue == 0f && abs(dx) > viewConfiguration.touchSlop) went.floatValue = sign(dx) * ahead
                } while (finger?.pressed == true)
            }
        },
        onDismiss = landed,
        backgroundContent = {
            val toEnd = state.dismissDirection == SwipeToDismissBoxValue.StartToEnd
            Box(
                Modifier.fillMaxSize().clip(RoundedCornerShape(10.dp))
                    .background(if (toEnd) c.ok else c.accent)
                    .padding(horizontal = 16.dp),
                contentAlignment = if (toEnd) Alignment.CenterStart else Alignment.CenterEnd,
            ) {
                T(if (toEnd) "✓ Done" else if (left == "stop") "Stop" else "Start", Type.title, c.well, bold = true)
            }
        },
    ) {
        CardTile(screen.snapshot, card, acts)
    }
}

/** Board: every lane, one page each, with a strip of lanes to jump between. */
@Composable
fun BoardView(screen: Screen, acts: Acts, firstLane: Int = 0) {
    val c = LocalColors.current
    val columns = screen.columns
    val pager = rememberPagerState(initialPage = firstLane) { columns.size }
    val scope = rememberCoroutineScope()
    val total = columns.sumOf { it.cards.size }.coerceAtLeast(1)
    Column {
        LazyRow(
            contentPadding = PaddingValues(horizontal = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            itemsIndexed(columns) { i, col ->
                val on = pager.currentPage == i
                val tint = laneColor(c, col.lane)
                Row(
                    Modifier.clip(RoundedCornerShape(14.dp))
                        .background(if (on) tint else c.tile)
                        .clickable { scope.launch { pager.animateScrollToPage(i) } }
                        .padding(horizontal = 11.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    T(col.title, Type.small, if (on) c.well else c.dim)
                    T(col.cards.size.toString(), Type.small, if (on) c.well else c.fg, bold = true)
                }
            }
        }
        // The share of the open work in each lane, as one bar.
        Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            columns.filter { it.cards.isNotEmpty() }.forEach { col ->
                Box(
                    Modifier.weight(col.cards.size.toFloat() / total).height(3.dp)
                        .clip(RoundedCornerShape(2.dp)).background(laneColor(c, col.lane)),
                )
            }
        }
        HorizontalPager(pager, Modifier.fillMaxSize(), beyondViewportPageCount = 1, verticalAlignment = Alignment.Top) { page ->
            val col = columns[page]
            val cards = screen.cards(col.cards)
            LazyColumn(
                contentPadding = PaddingValues(start = 14.dp, end = 14.dp, bottom = 14.dp),
                verticalArrangement = Arrangement.spacedBy(7.dp),
            ) {
                if (cards.isEmpty()) {
                    item { T(col.empty, Type.body, c.dim, Modifier.padding(top = 16.dp)) }
                }
                // The day's closes by how they ended, in the desk's order.
                if (col.lane == "done" && cards.isNotEmpty()) {
                    item {
                        val parts = screen.outcomes.map { o -> o.id to cards.count { it.outcome == o.id } }.filter { it.second > 0 }
                        Row(Modifier.fillMaxWidth().padding(bottom = 2.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                            parts.forEach { (id, n) ->
                                Box(
                                    Modifier.weight(n.toFloat()).height(3.dp).clip(RoundedCornerShape(2.dp))
                                        .background(c.outcome(id)?.color ?: c.dim),
                                )
                            }
                        }
                    }
                }
                items(cards, key = { it.uuid }) { SwipeCard(screen, it, acts) }
                if (cards.isNotEmpty() && col.lane != "done") {
                    item {
                        T(
                            "Swipe a card right to finish it, left to ${if (col.lane == "doing") "stop" else "start"} it.",
                            Type.small, c.dim, Modifier.fillMaxWidth().padding(top = 6.dp),
                        )
                    }
                }
            }
        }
    }
}
