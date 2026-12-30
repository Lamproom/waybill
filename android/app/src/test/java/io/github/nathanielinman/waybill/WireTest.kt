package io.github.nathanielinman.waybill

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The phone reads what the desk writes. A rename on the desk fails here. */
class WireTest {
    @Test
    fun readsTheDesksScreen() {
        val s = Fixtures.screen
        assertEquals(WIRE, s.wire)
        assertEquals("needs-you", s.lamp.state)
        assertEquals("12 tasks wait on you.", s.headline.count)
        assertEquals(listOf("now", "board", "desk", "lines", "log", "pulse"), s.views.map { it.id })
        assertEquals("pick", s.now.hero.first().kind)
        val blockedPhone = Fixtures.card("Checkout: playtest on a real phone")
        assertTrue(!s.now.hands.contains(blockedPhone.uuid))
        assertEquals("ready", s.columns.first().lane)
        // Every uuid the desk's plan names is a card in the snapshot.
        val named = s.columns.flatMap { it.cards } + s.desk.frees + s.desk.decisions + s.desk.hands
        named.forEach { assertNotNull("no card $it", s.card(it)) }
        assertEquals("Playtest the lantern level", s.card(s.desk.frees.first())?.title)
        assertTrue(s.snapshot.lines.any { it.name == "Checkout" })
        assertEquals(42, s.snapshot.pulse.days.size)
    }

    @Test
    fun readsTheGlanceAndPages() {
        val g = Fixtures.glance
        assertEquals(14, g.spark.size)
        val launch = g.decisions.first { it.title == "Pick the launch discount" }
        assertEquals(
            listOf("10% for the first week", "Free shipping, no discount", "No offer at launch"),
            g.options[launch.uuid],
        )
        val page = Fixtures.pages.getValue(Fixtures.card("Playtest the lantern level").uuid)
        assertEquals("Start", page.offers.first().label)
        assertTrue(page.note.any { it.check == false })
        val rule = Fixtures.pages.getValue(launch.uuid).offers.first { it.label == "No offer at launch" }
        assertEquals("rule No offer at launch", rule.words)
    }

    @Test
    fun readsHowCardsClosed() {
        val s = Fixtures.screen
        assertEquals(listOf("done", "wont", "invalid", "duplicate", "dropped"), s.outcomes.map { it.id })
        val twin = Fixtures.card("Show stock on the product grid")
        assertEquals("duplicate", twin.outcome)
        assertEquals("Add stock badges to search results", twin.dup_of?.let { s.card(it) }?.title)
        assertTrue(s.snapshot.pulse.dropped_week.total > 0)
        assertTrue(s.snapshot.log.any { it.kind == "dropped" && it.outcome == "duplicate" })
        // An open card offers Drop with its three reasons; a drop offers nothing.
        val open = Fixtures.pages.getValue(Fixtures.card("Playtest the lantern level").uuid)
        val drop = open.offers.first { it.label == "Drop" }
        assertEquals(listOf("wont", "invalid", "duplicate"), drop.choices.map { it.style })
        assertTrue(Fixtures.pages.getValue(twin.uuid).offers.isEmpty())
    }

    @Test
    fun aPairLinkCarriesTheServerAndToken() {
        val token = "a".repeat(64)
        val p = Pairing.parse("waybill://pair?url=https%3A%2F%2Fbox.lan%3A8446&token=$token")
        assertEquals(Pairing("https://box.lan:8446", token), p)
        assertEquals(null, Pairing.parse("https://box.lan/pair"))
        assertEquals(null, Pairing.parse("waybill://pair?url=ftp%3A%2F%2Fx&token=$token"))
    }

    @Test
    fun wordsWithoutAnAnswerKeepTheirId() {
        var n = 0
        val ids = Ids { "id-${n++}" }
        val first = ids.of("visit tried it", "u")
        assertEquals("sent again under the same id", first, ids.of("visit tried it", "u"))
        assertEquals("id-1", ids.of("visit tried it", "other card"))
        ids.answered("visit tried it", "u")
        assertEquals("said again later is a new thing", "id-2", ids.of("visit tried it", "u"))
        // Another answer about the card moves it on, but a visit is still the same visit.
        val start = ids.of("start", "u")
        ids.answered("high", "u")
        assertEquals("id-2", ids.of("visit tried it", "u"))
        assertNotEquals(start, ids.of("start", "u"))
    }

    @Test
    fun anOverturnNamesItsFork() {
        val h = HeadsUp("Keep the legacy endpoint?", pick = "Yes", options = listOf("Yes", "No"))
        assertEquals("overturn No :: Keep the legacy endpoint?", h.overturn("No"))
        assertEquals("box.lan:8446", Pairing("http://box.lan:8446", "").host)
    }

    @Test
    fun wordsTheBoardUses() {
        assertEquals("now", span(30))
        assertEquals("7 min", span(7 * 60))
        assertEquals("3 h", span(3 * 3600 + 5))
        assertEquals("2 d ago", ago(2 * 86_400 + 1))
        assertEquals("Nov 12", dayLabel(20_404))
        val offer = Offer(label = "Visit", words = "visit", ask = "What happened", group = "act")
        assertEquals("visit tried it", offer.with(" tried it "))
        assertEquals("done", Offer(label = "Done", words = "done", group = "act").with(""))
    }

    /** The widget said "calm" for days while the desk was off. */
    @Test
    fun anOldGlanceIsNotTrusted() {
        val at = 1_767_000_000_000L
        val minute = 60_000L
        assertEquals(null, Freshness.of(at, null, at + 20 * minute).problem)
        assertNotNull(Freshness.of(at, null, at + 60 * minute).problem)
        assertEquals("Can't reach the desk", Freshness.of(at, "Can't reach the desk", at + minute).problem)
        assertTrue(Freshness.trouble(ApiError(401, "no")).contains("pair it again"))
        // Never answered: there is no time to show, whatever went wrong.
        assertEquals(Freshness(null, null), Freshness.of(0, null, at))
    }

    @Test
    fun theGlanceCarriesTheDesksColors() {
        val tint = Fixtures.glance.tint
        assertEquals(tint.warn, tint.lamp)
        listOf(tint.lamp, tint.bad, tint.ok, tint.fg, tint.bright, tint.dim, tint.panel, tint.tile)
            .forEach { assertTrue(it, Regex("#[0-9a-f]{6}([0-9a-f]{2})?").matches(it)) }
    }
}
