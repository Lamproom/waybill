package io.github.nathanielinman.waybill

import android.app.AlarmManager
import android.app.Application
import android.app.NotificationManager
import android.appwidget.AppWidgetManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Looper
import android.widget.TextView
import androidx.core.app.RemoteInput
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.work.Configuration
import androidx.work.testing.SynchronousExecutor
import androidx.work.testing.TestListenableWorkerBuilder
import androidx.work.testing.WorkManagerTestInitHelper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.Closeable
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread

/** A desk on loopback. [answer] may block; null hangs up without a word. */
class FakeDesk(val answer: (path: String, body: String) -> Pair<Int, String>?) : Closeable {
    private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    val pairing = Pairing("http://127.0.0.1:${socket.localPort}", "a".repeat(64))
    val hits = CopyOnWriteArrayList<String>()
    private val open = CopyOnWriteArrayList<Socket>()

    init {
        thread(isDaemon = true) {
            while (!socket.isClosed) {
                val s = runCatching { socket.accept() }.getOrNull() ?: break
                open += s
                thread(isDaemon = true) { runCatching { serve(s) }; runCatching { s.close() } }
            }
        }
    }

    private fun serve(s: Socket) {
        val r = s.getInputStream().bufferedReader()
        val path = r.readLine()?.split(' ')?.get(1) ?: return
        var length = 0
        while (true) {
            val l = r.readLine() ?: return
            if (l.isEmpty()) break
            if (l.startsWith("Content-Length:", true)) length = l.substringAfter(':').trim().toInt()
        }
        val body = CharArray(length).also { var n = 0; while (n < length) n += r.read(it, n, length - n) }.concatToString()
        hits += "$path $body".trim()
        val (status, text) = answer(path, body) ?: return
        val bytes = text.toByteArray()
        s.getOutputStream().apply {
            write("HTTP/1.1 $status X\r\nContent-Type: application/json\r\nContent-Length: ${bytes.size}\r\nConnection: close\r\n\r\n".toByteArray())
            write(bytes); flush()
        }
    }

    override fun close() { socket.close(); open.forEach { runCatching { it.close() } } }
}

/** The phone against a desk that goes away, comes back, refuses it or asks something new. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class DeskTest {
    private val app: Application get() = RuntimeEnvironment.getApplication()
    private val scope = CoroutineScope(Dispatchers.Main.immediate + Job())
    private val desks = mutableListOf<FakeDesk>()
    private val main get() = shadowOf(Looper.getMainLooper())
    private val nm get() = shadowOf(app.getSystemService(NotificationManager::class.java))

    private fun desk(answer: (String, String) -> Pair<Int, String>?) = FakeDesk(answer).also { desks += it }
    private fun screen(version: Long, wire: Int = WIRE) = wireJson.encodeToString(Screen.serializer(), Fixtures.screen.copy(version = version, wire = wire))
    private fun glance(g: Glance) = wireJson.encodeToString(Glance.serializer(), g)

    /** Runs the main thread's due work for [ms] of real time; delays do not elapse. */
    private fun run(ms: Long, until: () -> Boolean = { false }): Long {
        val t = System.nanoTime()
        while ((System.nanoTime() - t) / 1_000_000 < ms && !until()) { main.idle(); Thread.sleep(5) }
        return (System.nanoTime() - t) / 1_000_000
    }

    @Before
    fun setUp() {
        WorkManagerTestInitHelper.initializeTestWorkManager(app, Configuration.Builder().setExecutor(SynchronousExecutor()).build())
        shadowOf(app).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        Notices.channels(app)
        // Robolectric delivers nothing to the manifest's receivers.
        for (it in listOf(SayReceiver(), WidgetProvider())) app.registerReceiver(it, IntentFilter("by name"), Context.RECEIVER_NOT_EXPORTED)
    }

    @After
    fun tearDown() { scope.cancel(); desks.forEach { it.close() } }

    // ---- the long poll

    /** The number goes up when this app could no longer read the rest. */
    @Test
    fun aNewerWireSaysToUpdateAndIsNotAskedForInATightLoop() {
        for (body in listOf(screen(5, wire = WIRE + 1), """{"wire":${WIRE + 1},"version":5,"tasks":[]}""")) {
            val d = desk { _, _ -> 200 to body }
            Store.pair(app, d.pairing)
            val m = Model(app)
            val job = scope.launch { m.follow() }
            run(2_000)
            job.cancel()
            assertEquals(NewerDesk().message, m.state.value.status.wrong)
            assertTrue("${d.hits.size} requests in 2 s with no delay elapsed", d.hits.size <= 2)
        }
    }

    @Test
    fun notNowStopsAPairingOnItsWay() {
        val old = desk { _, _ -> 200 to screen(1) }
        val gate = java.util.concurrent.CountDownLatch(1)
        val new = desk { _, _ -> gate.await(); 200 to """{"wire":1,"version":9}""" }
        Store.pair(app, old.pairing)
        val m = Model(app)
        m.propose("waybill://pair?url=${java.net.URLEncoder.encode(new.pairing.url, "UTF-8")}&token=${new.pairing.token}")
        m.pair(m.state.value.proposed!!) {}
        run(3_000) { new.hits.isNotEmpty() }
        m.dismiss()
        gate.countDown(); run(500)
        assertEquals(old.pairing, Store.pairing(app))
    }

    @Test
    fun pairingAgainDoesNotWaitForTheOldPoll() {
        val held = 6_000L // the real desk holds a poll for 25 s
        val old = desk { p, _ -> if ("after" in p) Thread.sleep(held); 200 to screen(1) }
        val new = desk { p, _ -> if ("after" in p) Thread.sleep(held); 200 to if (p == "/v1/hello") """{"wire":1,"version":9}""" else screen(9) }
        Store.pair(app, old.pairing)
        val m = Model(app)
        scope.launch { m.follow() }
        run(3_000) { old.hits.any { "after" in it } }
        m.pair(new.pairing) {}
        run(3_000) { m.state.value.pairing == new.pairing }
        val ms = run(held + 3_000) { m.state.value.screen?.version == 9L }
        assertTrue("waited $ms ms", ms < 2_000)
    }

    @Test
    fun comingBackDoesNotWaitForAPollThatDied() {
        val dead = 6_000L // the real read timeout is 40 s
        var polls = 0
        val d = desk { p, _ ->
            // The first poll is lost on the way: no answer, no hang-up.
            if ("after" in p && ++polls == 1) { Thread.sleep(dead); null } else if ("after" in p) 200 to screen(2) else 200 to screen(1)
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        val owner = object : LifecycleOwner { override val lifecycle = LifecycleRegistry(this) }
        owner.lifecycle.currentState = Lifecycle.State.CREATED
        owner.lifecycleScope.launch { owner.repeatOnLifecycle(Lifecycle.State.STARTED) { m.follow() } }
        owner.lifecycle.currentState = Lifecycle.State.STARTED
        run(3_000) { polls == 1 }
        owner.lifecycle.currentState = Lifecycle.State.CREATED
        run(200)
        owner.lifecycle.currentState = Lifecycle.State.STARTED
        val ms = run(dead + 3_000) { m.state.value.screen?.version == 2L }
        assertTrue("waited $ms ms", ms < 2_000)
    }

    @Test
    fun aDeskThatTakesThePhoneAgainClearsThePairScreen() {
        var refuse = false
        val d = desk { p, _ -> if (refuse) 401 to """{"error":"This phone is not paired."}""" else 200 to screen(1) }
        Store.pair(app, d.pairing)
        val m = Model(app)
        var job = scope.launch { m.follow() }
        run(3_000) { m.state.value.screen != null }
        refuse = true
        run(3_000) { m.state.value.unpaired }
        assertTrue(m.state.value.unpaired)
        refuse = false
        job.cancel(); run(100)
        job = scope.launch { m.follow() } // the app comes back to the front
        run(1_500)
        job.cancel()
        assertFalse(m.state.value.unpaired)
    }

    @Test
    fun aCardOpenedDuringAHiccupGetsItsButtonsLater() {
        val card = Fixtures.card("Playtest the lantern level")
        var down = false
        val d = desk { p, _ ->
            when {
                down -> null
                p.startsWith("/v1/card/") -> 200 to wireJson.encodeToString(Page.serializer(), Fixtures.pages.getValue(card.uuid))
                else -> { if ("after" in p) Thread.sleep(300); 200 to screen(1) }
            }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        scope.launch { m.follow() }
        run(3_000) { m.state.value.screen != null }
        down = true
        m.open(card.uuid)
        run(700)
        down = false
        repeat(5) { main.idleFor(Duration.ofSeconds(11)); run(500) }
        assertNull("the desk is back", m.state.value.status.wrong)
        assertNotNull("the open card still has no buttons and no note", m.state.value.page)
    }

    // ---- saying things

    /** Other agents write to the list all day, and each write answers the poll. */
    @Test
    fun whyTheDeskRefusedStaysOnTheScreen() {
        val refused = "That is not a date Taskwarrior reads."
        val said = java.util.concurrent.CountDownLatch(1)
        val d = desk { p, _ ->
            when {
                p == "/v1/say" -> 422 to """{"error":"$refused"}"""
                "after=1" in p -> { said.await(); 200 to screen(2) }
                "after" in p -> { Thread.sleep(5_000); null }
                else -> 200 to screen(1)
            }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        scope.launch { m.follow() }
        run(3_000) { m.state.value.screen != null }
        var went: Boolean? = null
        m.say("park blursday", "u1") { went = it }
        run(3_000) { went != null }
        said.countDown()
        run(3_000) { m.state.value.screen?.version == 2L }
        assertEquals(refused, m.state.value.status.wrong)
    }

    @Test
    fun aBatchThatIsNotSentSaysSo() {
        val gate = java.util.concurrent.CountDownLatch(1)
        val d = desk { p, _ -> if (p == "/v1/say") { gate.await(); 200 to """{"said":"x","result":"Ruled: x"}""" } else 200 to screen(1) }
        Store.pair(app, d.pairing)
        val m = Model(app)
        m.say("rule A", "u1")
        run(300)
        var answered: Boolean? = null
        m.sayAll(listOf("rule A" to "u1", "rule B" to "u2")) { answered = it }
        run(300); gate.countDown(); run(1_000)
        assertNotNull("Take all stays on Taking… and u2 was never ruled", answered)
    }

    /**
     * "start" went through but its answer was lost; later "stop", then "start" again.
     * The desk here keeps answers by id, as `Server::once` in serve.rs does.
     */
    @Test
    fun anActionSaidAgainLaterIsDoneAgain() {
        val answers = java.util.concurrent.ConcurrentHashMap<String, String>()
        val did = CopyOnWriteArrayList<String>()
        var lose = true
        val d = desk { p, b ->
            if (p != "/v1/say") return@desk 200 to screen(1)
            val o = wireJson.parseToJsonElement(b) as kotlinx.serialization.json.JsonObject
            fun word(k: String) = (o.getValue(k) as kotlinx.serialization.json.JsonPrimitive).content
            val a = answers.getOrPut(word("id")) { did += word("text"); """{"said":"x","result":"Did ${word("text")}"}""" }
            if (lose) null else 200 to a
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        val went = mutableListOf<Boolean>()
        m.say("start", "u1") { went += it }
        run(3_000) { went.size == 1 }
        lose = false
        m.say("stop", "u1") { went += it }
        run(3_000) { went.size == 2 }
        m.say("start", "u1") { went += it }
        run(3_000) { went.size == 3 }
        assertEquals(listOf("start", "stop", "start"), did.toList())
    }

    /** Start's answer is lost, somebody else stops the card, and Start is pressed again. */
    @Test
    fun anActionSaidAgainAfterTheCardMovedIsDoneAgain() {
        val answers = mutableMapOf<String, String>()
        val did = mutableListOf<String>()
        var lose = true
        val card = Fixtures.screen.snapshot.cards.first { it.lane == "ready" }
        fun at(v: Long, lane: String) = Fixtures.screen.let { s ->
            wireJson.encodeToString(Screen.serializer(), s.copy(version = v, snapshot = s.snapshot.copy(cards = listOf(card.copy(lane = lane)))))
        }
        var shown = 1L to "ready"
        val d = desk { path, body ->
            if (path != "/v1/say") {
                if ("after=${shown.first}" in path) Thread.sleep(300)
                return@desk 200 to at(shown.first, shown.second)
            }
            val id = Regex("\"id\":\"([^\"]+)").find(body)!!.groupValues[1]
            val a = answers.getOrPut(id) { did += "start"; """{"said":"Start it","result":"Started"}""" }
            if (lose) null else 200 to a
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        scope.launch { m.follow() }
        run(3_000) { m.state.value.screen != null }
        var went: Boolean? = null
        m.say("start", card.uuid) { went = it }
        run(3_000) { went != null }
        lose = false
        for (next in listOf(2L to "doing", 3L to "ready")) {
            shown = next
            run(3_000) { m.state.value.screen?.version == next.first }
        }
        went = null
        m.say("start", card.uuid) { went = it }
        run(3_000) { went != null }
        assertEquals(listOf("start", "start"), did)
    }

    /** One press goes wrong and another right after it goes through: each has its own answer. */
    @Test
    fun anotherAnswerDoesNotHideARefusal() {
        val second = java.util.concurrent.CountDownLatch(1)
        val d = desk { _, body ->
            if ("\"u1\"" in body) 422 to """{"error":"\"Card one\" is already started"}"""
            else { second.await(); 200 to """{"said":"Start it","result":"Started"}""" }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        val went = mutableListOf<Boolean>()
        m.say("start", "u1") { went += it }
        m.say("start", "u2") { went += it }
        run(3_000) { went.size == 1 }
        assertTrue(m.state.value.status.busy)
        second.countDown()
        run(3_000) { went.size == 2 }
        assertEquals("\"Card one\" is already started", m.state.value.status.wrong)
    }

    /** The other press finishes the card that is open, which closes it. */
    @Test
    fun aCardThatClosesDoesNotHideARefusal() {
        val second = java.util.concurrent.CountDownLatch(1)
        val d = desk { path, body ->
            when {
                path != "/v1/say" -> 200 to screen(1)
                "\"u1\"" in body -> 422 to """{"error":"\"Card one\" is already started"}"""
                else -> { second.await(); 200 to """{"said":"Finish it","result":"Finished"}""" }
            }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        m.open("u2")
        val went = mutableListOf<Boolean>()
        m.say("start", "u1") { went += it }
        m.say("done", "u2") { went += it }
        run(3_000) { went.size == 1 }
        second.countDown()
        run(3_000) { went.size == 2 }
        assertNull(m.state.value.openCard)
        assertEquals("\"Card one\" is already started", m.state.value.status.wrong)
    }

    /** The desk goes, a press fails, the desk is back and has nothing new: it holds the answer. */
    @Test
    fun aDeskThatIsBackIsNotSaidToBeAway() {
        var down = false
        val d = desk { path, _ ->
            when {
                down -> null
                "after" in path -> { Thread.sleep(6_000); 200 to screen(1) }
                else -> 200 to screen(1)
            }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        val first = scope.launch { m.follow() }
        run(3_000) { m.state.value.screen != null }
        first.cancel()
        down = true
        scope.launch { m.follow() }
        var went: Boolean? = null
        m.say("done", "u1") { went = it }
        run(3_000) { went != null && m.state.value.status.wrong != null }
        assertNotNull(m.state.value.status.wrong)
        down = false
        main.idleFor(Duration.ofSeconds(6))
        run(3_000) { m.state.value.status.wrong == null }
        assertNull(m.state.value.status.wrong)
    }

    /** "Take all" stopped halfway: what was ruled must not stay in the notifications. */
    @Test
    fun aBatchThatIsHalfDoneIsLookedAt() {
        val d = desk { path, body ->
            when {
                path == "/v1/glance" -> 200 to glance(Fixtures.glance)
                "\"u2\"" in body -> 422 to """{"error":"no"}"""
                else -> 200 to """{"said":"x","result":"Ruled: x"}"""
            }
        }
        Store.pair(app, d.pairing)
        val m = Model(app)
        m.sayAll(listOf("rule A" to "u1", "rule B" to "u2"))
        run(3_000) { d.hits.any { "glance" in it } }
        assertTrue("${d.hits}", d.hits.any { "glance" in it })
    }

    // ---- the widget and the tile

    private fun widget(): Pair<Int, () -> android.view.View> {
        val s = shadowOf(AppWidgetManager.getInstance(app))
        val id = s.createWidget(WidgetProvider::class.java, R.layout.widget)
        return id to { s.getViewFor(id) }
    }
    private fun android.view.View.text(id: Int) = findViewById<TextView>(id).text.toString()
    private val calm = Fixtures.glance.let {
        it.copy(lamp = LampLine("calm"), headline = Headline("Nothing is waiting on you."), counts = LaneCounts(ready = 3), alarms = emptyList(), decisions = emptyList(), rest = emptyList())
    }

    /** Looks stop (Doze, Battery Saver, a killed app): the widget's own alarm is what says so. */
    @Test
    fun theWidgetNoticesThatNobodyHasLooked() {
        var away = false
        val d = desk { _, _ -> if (away) null else 200 to glance(calm) }
        Store.pair(app, d.pairing)
        val (_, view) = widget()
        runBlocking { TestListenableWorkerBuilder<Watch>(app).build().doWork() }
        assertEquals(calm.headline.count, view().text(R.id.headline))
        away = true
        Store.setGlance(app, calm, System.currentTimeMillis() - Freshness.OLD - 60_000)
        val alarms = shadowOf(app.getSystemService(AlarmManager::class.java))
        alarms.fireAlarm(alarms.scheduledAlarms.single())
        main.idle()
        assertNotEquals(calm.headline.count, view().text(R.id.headline))
    }

    @Test
    fun aListThatCannotBeReadIsNotDrawnAsNothingWaiting() {
        val g = calm.copy(lamp = LampLine("error", "The task list could not be read"), counts = LaneCounts())
        val d = desk { _, _ -> 200 to glance(g) }
        Store.pair(app, d.pairing)
        val (_, view) = widget()
        runBlocking { TestListenableWorkerBuilder<Watch>(app).build().doWork() }
        val tile = Robolectric.buildService(LampTile::class.java).create().get()
        tile.onStartListening()
        val all = listOf(R.id.counts, R.id.count, R.id.headline, R.id.today).map { view().text(it) }
        assertTrue("$all", all.any { "could not be read" in it })
    }

    @Test
    fun theTileSaysTheTokenWasRefused() {
        val d = desk { _, _ -> 401 to """{"error":"This phone is not paired."}""" }
        Store.pair(app, d.pairing)
        Store.setGlance(app, calm)
        runBlocking { TestListenableWorkerBuilder<Watch>(app).build().doWork() }
        val tile = Robolectric.buildService(LampTile::class.java).create().get()
        tile.onStartListening()
        assertFalse(tile.qsTile!!.subtitle.toString().startsWith("desk away"))
    }

    // ---- notifications

    private val decision = Fixtures.glance.decisions.first { it.title == "Pick the launch discount" }
    private fun asked(options: List<String>, title: String = decision.title) =
        Fixtures.glance.copy(alarms = emptyList(), decisions = listOf(decision.copy(title = title)), options = mapOf(decision.uuid to options))

    /** `waybill ask` a second time on one task between two looks: same card, a new question. */
    @Test
    fun aNewQuestionReplacesTheOldButtons() {
        Notices.show(app, asked(listOf("Keep the table", "Drop the table")))
        Notices.show(app, asked(listOf("Ship on Friday", "Ship on Monday")))
        val n = nm.getNotification(Notices.id(decision.uuid))
        val buttons = n.actions.map { it.title.toString() }
        n.actions[1].actionIntent.send(); main.idle()
        assertEquals("Ship on Friday", buttons.first())
    }

    @Test
    fun anAlarmThatBecomesADecisionIsAsked() {
        val g = asked(listOf("Roll back", "Fix forward"))
        Notices.show(app, g.copy(alarms = g.decisions, decisions = emptyList(), options = emptyMap()))
        Notices.show(app, g)
        assertEquals("Roll back", nm.getNotification(Notices.id(decision.uuid)).actions.first().title.toString())
    }

    @Test
    fun pairingAgainTakesDownTheOldDesksNotifications() {
        Store.pair(app, Pairing("http://old", "a".repeat(64)))
        Notices.show(app, asked(listOf("A", "B")))
        assertEquals(1, nm.size())
        Store.pair(app, Pairing("http://new", "b".repeat(64)))
        Notices.show(app, calm) // the new desk has no such decision
        assertEquals(0, nm.size())
    }

    /** Your own words typed into the notification while the desk is away. */
    @Test
    fun aReplyTheDeskNeverGotIsGivenBack() {
        val d = desk { _, _ -> null }
        Store.pair(app, d.pairing)
        Store.setGlance(app, asked(listOf("A", "B")))
        Notices.show(app, asked(listOf("A", "B")))
        val shown = nm.getNotification(Notices.id(decision.uuid))
        val reply = shown.actions.last()
        val intent = Intent(shadowOf(reply.actionIntent).savedIntent)
        RemoteInput.addResultsToIntent(
            arrayOf(RemoteInput.Builder(Notices.REPLY).build()), intent,
            android.os.Bundle().apply { putCharSequence(Notices.REPLY, "Neither: ship it free to members, and say why") },
        )
        app.sendBroadcast(intent)
        run(4_000) { org.robolectric.shadows.ShadowToast.shownToastCount() > 0 }
        val after = nm.getNotification(Notices.id(decision.uuid))
        assertTrue("the notification was never updated after the reply", after !== shown)
        // It got there and no answer came back: the desk may have done it.
        assertTrue(after.extras.getCharSequence("android.text").toString().startsWith("No answer yet"))
    }

    /** A look that started before you ruled answers after the one that followed the ruling. */
    @Test
    fun anOlderAnswerDoesNotReplaceANewerOne() {
        val before = asked(listOf("A", "B")).copy(version = 10)
        val settled = calm.copy(version = 11)
        var n = 0
        val d = desk { _, _ -> if (++n == 1) { Thread.sleep(1_000); 200 to glance(before) } else 200 to glance(settled) }
        Store.pair(app, d.pairing)
        runBlocking {
            val periodic = async(Dispatchers.IO) { TestListenableWorkerBuilder<Watch>(app).build().doWork() }
            Thread.sleep(300)
            async(Dispatchers.IO) { TestListenableWorkerBuilder<Watch>(app).build().doWork() }.await()
            periodic.await()
        }
        assertEquals(11L, Store.glance(app)?.version)
    }
}
