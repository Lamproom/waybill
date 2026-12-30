package io.github.nathanielinman.waybill

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.hasAnySibling
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextInput
import com.github.takahirom.roborazzi.captureRoboImage
import io.github.nathanielinman.waybill.ui.Acts
import io.github.nathanielinman.waybill.ui.Shell
import io.github.nathanielinman.waybill.ui.Status
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Every view drawn from the demo list. `./gradlew recordRoborazziDebug`
 * writes them to docs/assets/screens/android for the README; a plain test
 * run only checks that each one composes.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h892dp-xhdpi")
class ScreensTest {
    @get:Rule
    val compose = createComposeRule()

    private val screen = Fixtures.screen

    private fun shot(name: String, content: @Composable () -> Unit) {
        compose.setContent {
            WaybillTheme(Colors.from(screen.palette, screen.projects, screen.outcomes)) { content() }
        }
        compose.waitForIdle()
        compose.onRoot().captureRoboImage("../../docs/assets/screens/android/$name.png")
    }

    @Composable
    private fun app(tab: String, open: Card? = null, since: Long = 0, lane: Int = 2) = Shell(
        screen = screen,
        tab = tab,
        onTab = {},
        openCard = open?.uuid,
        page = open?.let { Fixtures.pages[it.uuid] },
        acts = Acts.none,
        onClose = {},
        since = since,
        firstLane = lane,
    )

    @Test
    fun now() = shot("now") { app("now") }

    @Test
    fun desk() = shot("desk") { app("desk") }

    @Test
    fun board() = shot("board") { app("board", lane = 1) }

    @Test
    fun card() = shot("card") { app("desk", open = Fixtures.card("Playtest the lantern level")) }

    @Test
    fun decision() = shot("decision") { app("board", open = Fixtures.card("Pick the launch discount"), lane = 2) }

    @Test
    fun dropped() = shot("dropped") {
        app(
            "board",
            open = Fixtures.card("Show stock on the product grid"),
            lane = screen.columns.indexOfFirst { it.lane == "done" },
        )
    }

    @Test
    fun lines() = shot("lines") { app("lines") }

    @Test
    fun log() = shot("log") { app("log", since = screen.snapshot.now - 3 * 3600) }

    @Test
    fun pulse() = shot("pulse") { app("pulse") }

    @Test
    fun confirmPair() = compose.setContent {
        WaybillTheme(Colors.from(screen.palette, screen.projects, screen.outcomes)) {
            ConfirmPair(Pairing("http://box.lan:8446", "a".repeat(64)), Pairing("https://old.lan", "b".repeat(64)), {}, {})
        }
    }.also {
        compose.onNodeWithText("Pair with box.lan:8446?").assertExists()
        compose.onNodeWithText("This replaces old.lan.").assertExists()
    }

    @Test
    fun aPromptKeepsItsWordsUntilTheyGoThrough() {
        var answer: (Boolean) -> Unit = {}
        val said = mutableListOf<String>()
        val acts = object : Acts {
            override fun open(uuid: String) {}
            override fun say(text: String, card: String?, done: (Boolean) -> Unit) {
                said += text
                answer = done
            }
            override fun sayAll(words: List<Pair<String, String?>>, done: (Boolean) -> Unit) {}
            override fun view(id: String) {}
        }
        val card = Fixtures.card("Playtest the lantern level")
        var status by mutableStateOf(Status())
        compose.setContent {
            WaybillTheme(Colors.from(screen.palette, screen.projects, screen.outcomes)) {
                Shell(screen, "desk", {}, card.uuid, Fixtures.pages[card.uuid], acts, {}, status = status)
            }
        }
        compose.onNodeWithText("Visit").performClick()
        compose.onNode(hasSetTextAction() and hasAnySibling(hasText("What happened, and what is next"))).performTextInput("a long story")
        compose.onNode(hasSetTextAction() and hasText("a long story")).performImeAction()
        compose.runOnIdle {
            assertEquals(listOf("visit a long story"), said)
            status = Status(problem = "The desk isn't answering.")
            answer(false)
        }
        compose.onNodeWithText("a long story").assertExists()
        compose.onAllNodesWithText("The desk isn't answering.").onFirst().assertExists()
        compose.onNode(hasSetTextAction() and hasText("a long story")).performImeAction()
        compose.runOnIdle { answer(true) }
        compose.onNodeWithText("a long story").assertDoesNotExist()
    }

    @Test
    fun pair() = shot("pair") { PairScreen(null) }
}
