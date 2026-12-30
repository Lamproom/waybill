package io.github.nathanielinman.waybill

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.TouchInjectionScope
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasAnyDescendant
import androidx.compose.ui.test.hasAnySibling
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import io.github.nathanielinman.waybill.ui.Acts
import io.github.nathanielinman.waybill.ui.BoardView
import io.github.nathanielinman.waybill.ui.LinesView
import io.github.nathanielinman.waybill.ui.NowView
import io.github.nathanielinman.waybill.ui.Shell
import io.github.nathanielinman.waybill.ui.SwipeCard
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** A finger on a list that changes under it: nothing is said that the finger did not mean. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h892dp-xhdpi")
class TouchTest {
    @get:Rule
    val compose = createComposeRule()

    /** What was said, answered with [answer] as the desk would (null leaves it hanging). */
    private class Heard(val answer: Boolean? = null) : Acts {
        val said = mutableListOf<String>()
        override fun open(uuid: String) {}
        override fun say(text: String, card: String?, done: (Boolean) -> Unit) {
            said += text
            answer?.let(done)
        }
        override fun sayAll(words: List<Pair<String, String?>>, done: (Boolean) -> Unit) { said += words.map { it.first } }
        override fun view(id: String) {}
    }

    private val demo = Fixtures.screen
    private val swiped = Fixtures.card("Playtest the lantern level")
    private val ready = demo.card(demo.columns.first { it.lane == "ready" }.cards.first())!!

    private fun show(content: @androidx.compose.runtime.Composable () -> Unit) =
        compose.setContent { WaybillTheme(Colors.from(demo.palette)) { content() } }

    /** A slow drag past the middle of the card, let go there. */
    private fun TouchInjectionScope.swipe(right: Boolean) {
        down(if (right) Offset(10f, centerY) else Offset(this.right - 10f, centerY))
        repeat(14) { moveBy(Offset(if (right) 40f else -40f, 0f)); advanceEventTime(30) }
        up()
    }

    @Test
    fun twoLinesOfOneNameAreBothDrawn() {
        val line = demo.snapshot.lines.first()
        val twin = line.copy(stops = line.stops.map { it.copy(uuid = "twin-${it.uuid}") })
        val cards = demo.snapshot.cards + line.stops.mapNotNull { s -> demo.card(s.uuid)?.copy(uuid = "twin-${s.uuid}") }
        val both = demo.copy(snapshot = demo.snapshot.copy(cards = cards, lines = listOf(line, twin)))
        show { LinesView(both, Acts.none) }
        compose.onAllNodesWithText(line.name).onFirst().assertIsDisplayed()
    }

    @Test
    fun aPressStaysWithTheCardItWasMadeOn() {
        val (a, b) = demo.snapshot.cards.filter { it.open }
        fun hero(c: Card, option: String) = NowHero(kind = "pick", uuid = c.uuid, option = option)
        fun at(vararg h: NowHero) = demo.copy(now = NowPlan(hero = h.toList()))
        var screen by mutableStateOf(at(hero(a, "Keep the old data"), hero(b, "Delete the old data")))
        val heard = Heard()
        show { NowView(screen, heard) }
        compose.onNodeWithText("Take: Keep the old data").performTouchInput { down(center) }
        compose.runOnIdle { screen = at(hero(b, "Delete the old data")) }
        compose.onNodeWithText("Take: Delete the old data").performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), heard.said)
    }

    @Test
    fun aQuickClickStaysWithTheCardItWasMadeOn() {
        val (a, b) = demo.snapshot.cards.filter { it.open }
        fun row(c: Card, option: String) = NowQuickItem(kind = "pick", uuid = c.uuid, option = option)
        fun at(vararg q: NowQuickItem) = demo.copy(now = demo.now.copy(quick = q.toList()))
        var screen by mutableStateOf(at(row(a, "Keep the old data"), row(b, "Delete the old data")))
        val heard = Heard()
        show { NowView(screen, heard) }
        compose.onNodeWithText("✓ Keep the old data").performTouchInput { down(center) }
        compose.runOnIdle { screen = at(row(b, "Delete the old data")) }
        compose.onNodeWithText("✓ Delete the old data").performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), heard.said)
    }

    @Test
    fun aSwipeTakenBackSaysNothing() {
        val heard = Heard(answer = true)
        show { SwipeCard(demo, swiped, heard) }
        val card = compose.onNodeWithText(swiped.title)
        card.performTouchInput { down(Offset(10f, centerY)); repeat(12) { moveBy(Offset(40f, 0f)) } }
        compose.waitForIdle()
        card.performTouchInput { repeat(12) { moveBy(Offset(-40f, 0f)) }; up() }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), heard.said)
    }

    /** Let go while the desk is away: the card comes back, after a slow drag and after a flick. */
    @Test
    fun aSwipeTheDeskNeverTookSpringsBack() {
        val heard = Heard(answer = false)
        show { SwipeCard(demo, swiped, heard) }
        val card = compose.onNodeWithText(swiped.title)
        fun x() = card.fetchSemanticsNode().positionInRoot.x
        val rest = x()
        fun settle() { compose.waitForIdle(); compose.mainClock.advanceTimeBy(5_000); compose.waitForIdle() }
        card.performTouchInput { swipe(right = true) }
        settle()
        assertEquals(1, heard.said.size)
        assertEquals(rest, x(), 1f)
        card.performTouchInput { down(Offset(10f, centerY)); repeat(6) { moveBy(Offset(50f, 0f), 8) }; up() }
        settle()
        assertEquals(rest, x(), 1f)
    }

    /** Swiped to start or to finish, then back in Ready by somebody else's hand: it is not said again. */
    @Test
    fun aCardThatComesBackIsNotStartedAgain() = comesBack(right = false) { it.copy(lane = "doing") }

    @Test
    fun aReopenedCardIsNotFinishedAgain() = comesBack(right = true) { it.copy(lane = "done", ended = demo.snapshot.now) }

    private fun comesBack(right: Boolean, moved: (Card) -> Card) {
        val to = moved(ready).lane
        val gone = demo.copy(
            snapshot = demo.snapshot.copy(cards = demo.snapshot.cards.map { if (it.uuid == ready.uuid) moved(it) else it }),
            columns = demo.columns.map {
                when (it.lane) {
                    "ready" -> it.copy(cards = it.cards - ready.uuid)
                    to -> it.copy(cards = listOf(ready.uuid) + it.cards)
                    else -> it
                }
            },
        )
        var screen by mutableStateOf(demo)
        val heard = Heard(answer = true)
        show { BoardView(screen, heard, 0) }
        compose.onNodeWithText(ready.title).performTouchInput { swipe(right) }
        compose.waitForIdle()
        for (next in listOf(gone, demo)) { compose.runOnIdle { screen = next }; compose.waitForIdle() }
        assertEquals(1, heard.said.size)
    }

    /** Swiped while the desk is away, scrolled off and back, then the phone turns. */
    @Test
    fun aSwipeIsSaidOnce() {
        val heard = Heard(answer = false)
        val tester = StateRestorationTester(compose)
        tester.setContent { WaybillTheme(Colors.from(demo.palette)) { BoardView(demo, heard, 0) } }
        // The pager comes first, then the list on the page.
        fun list(holding: String) = compose.onAllNodes(hasScrollToIndexAction() and hasAnyDescendant(hasText(holding, substring = true)))[1]
        compose.onNodeWithText(ready.title).performTouchInput { swipe(right = true) }
        compose.waitForIdle()
        list(ready.title).performScrollToIndex(12); compose.waitForIdle()
        list("left to start it").performScrollToIndex(0); compose.waitForIdle()
        tester.emulateSavedInstanceStateRestore(); compose.waitForIdle()
        assertEquals(1, heard.said.size)
    }

    @Test
    fun typedWordsOutliveARotation() {
        val tester = StateRestorationTester(compose)
        var open by mutableStateOf<String?>(null)
        tester.setContent {
            WaybillTheme(Colors.from(demo.palette)) { Shell(demo, "desk", {}, open, open?.let { Fixtures.pages[it] }, Acts.none, {}) }
        }
        compose.onNode(hasSetTextAction()).performTextInput("new buy a longer cable")
        tester.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("new buy a longer cable").assertExists()

        compose.runOnIdle { open = swiped.uuid }
        compose.onNodeWithText("Visit").performClick()
        compose.onNode(hasSetTextAction() and hasAnySibling(hasText("What happened, and what is next"))).performTextInput("a long story")
        tester.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("a long story").assertExists()
    }

    /** Said just before Android ends the app: the desk has it, and Send again would say it twice. */
    @Test
    fun wordsOnTheirWayAreNotBroughtBack() {
        val tester = StateRestorationTester(compose)
        var open by mutableStateOf<String?>(null)
        val heard = Heard()
        tester.setContent {
            WaybillTheme(Colors.from(demo.palette)) { Shell(demo, "desk", {}, open, open?.let { Fixtures.pages[it] }, heard, {}) }
        }
        compose.onNode(hasSetTextAction()).performTextInput("new buy a longer cable")
        compose.onNode(hasSetTextAction()).performImeAction()
        compose.onNodeWithText("new buy a longer cable").assertExists()
        tester.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("new buy a longer cable").assertDoesNotExist()

        compose.runOnIdle { open = swiped.uuid }
        compose.onNodeWithText("Visit").performClick()
        compose.onNode(prompt("What happened, and what is next")).performTextInput("a long story")
        compose.onNode(hasSetTextAction() and hasText("a long story")).performImeAction()
        tester.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("a long story").assertDoesNotExist()
        assertEquals(listOf("new buy a longer cable", "visit a long story"), heard.said)
    }

    /** A visit's answer lands while the closing line is being typed. */
    @Test
    fun anAnswerClosesOnlyWhatItAnswers() {
        val answers = mutableListOf<(Boolean) -> Unit>()
        val desk = object : Acts by Acts.none {
            override fun say(text: String, card: String?, done: (Boolean) -> Unit) { answers += done }
        }
        show { Shell(demo, "desk", {}, swiped.uuid, Fixtures.pages[swiped.uuid], desk, {}) }
        compose.onNodeWithText("Visit").performClick()
        compose.onNode(prompt("What happened, and what is next")).performTextInput("tried the lantern")
        compose.onNode(hasSetTextAction() and hasText("tried the lantern")).performImeAction()
        compose.onNodeWithText("Done").performClick()
        compose.onNode(prompt("A closing line, or just Enter")).performTextInput("plays fine now")
        compose.runOnIdle { answers.single()(true) }
        compose.onNodeWithText("plays fine now").assertExists()
    }

    /** Both presses land before the screen has drawn the first. */
    @Test
    fun sendPressedTwiceIsSentOnce() {
        val answers = mutableListOf<(Boolean) -> Unit>()
        val desk = object : Acts by Acts.none {
            override fun say(text: String, card: String?, done: (Boolean) -> Unit) { answers += done }
        }
        show { Shell(demo, "desk", {}, swiped.uuid, Fixtures.pages[swiped.uuid], desk, {}) }
        compose.onNodeWithText("Visit").performClick()
        compose.onNode(prompt("What happened, and what is next")).performTextInput("tried the lantern")
        val send = compose.onNode(hasSetTextAction() and hasText("tried the lantern"))
            .fetchSemanticsNode().config[androidx.compose.ui.semantics.SemanticsActions.OnImeAction].action!!
        compose.runOnUiThread { send(); send() }
        compose.runOnIdle { answers.single()(true) }
        compose.onNodeWithText("tried the lantern").assertDoesNotExist()
    }

    private fun prompt(hint: String) = hasSetTextAction() and hasAnySibling(hasText(hint))

    /** Android ends the app in the background; it comes back with no card open, and another one is. */
    @Test
    fun wordsForOneCardAreNotHandedToAnother() {
        val tester = StateRestorationTester(compose)
        var opener: (String) -> Unit = {}
        tester.setContent {
            var open by remember { mutableStateOf<String?>(null) }
            opener = { open = it }
            WaybillTheme(Colors.from(demo.palette)) { Shell(demo, "desk", {}, open, open?.let { Fixtures.pages[it] }, Acts.none, {}) }
        }
        val hint = hasSetTextAction() and hasAnySibling(hasText("A closing line, or just Enter"))
        compose.runOnIdle { opener(swiped.uuid) }
        compose.onNodeWithText("Done").performClick()
        compose.onNode(hint).performTextInput("lantern plays fine now")
        tester.emulateSavedInstanceStateRestore()
        compose.runOnIdle { opener(ready.uuid) }
        compose.onNode(hint).assertDoesNotExist()
        // Nor when its own prompt is opened.
        compose.onNodeWithText("Done").performClick()
        compose.onNode(hint).assertExists()
        compose.onNodeWithText("lantern plays fine now").assertDoesNotExist()
    }

    /** A line keeps a finished stop for two weeks, the list its card for one. */
    @Test
    fun aStopWithoutACardLeavesTheLineAlone() {
        val gone = demo.snapshot.lines.first().stops.first().uuid
        val screen = demo.copy(snapshot = demo.snapshot.copy(cards = demo.snapshot.cards.filter { it.uuid != gone }))
        val about = mutableListOf<String?>()
        val acts = object : Acts by Acts.none {
            override fun say(text: String, card: String?, done: (Boolean) -> Unit) { about += card }
        }
        show { Shell(screen, "lines", {}, gone, null, acts, {}) }
        compose.onNode(hasSetTextAction()).performTextInput("new buy milk")
        compose.onNode(hasSetTextAction()).performImeAction()
        assertEquals(listOf<String?>(null), about)
    }
}
