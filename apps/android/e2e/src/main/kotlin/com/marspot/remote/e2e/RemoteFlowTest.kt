package com.marspot.remote.e2e

import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.FixMethodOrder
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.MethodSorters

private const val APP = "com.marspot.remote"
private const val UNPAIRED = "Make a pairing code in Marspot on your Mac"
private const val CONNECTED = "Connected to Studio, "

/**
 * The whole app against a relay and a marspot-remote on the emulator's host
 * (apps/e2e/studio.py), with the emulator's fingerprint sensor. [log] is the
 * Mac's record of how each connection was proved.
 */
// the lockout test runs last: Android counts wrong fingers across tests
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
@RunWith(AndroidJUnit4::class)
class RemoteFlowTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val device = UiDevice.getInstance(instrumentation)
    private lateinit var before: List<String>

    @Before
    fun startUnpaired() {
        device.executeShellCommand("pm clear $APP")
        before = log()
        launch()
        phase(UNPAIRED)
    }

    @After
    fun restoreTheLink() {
        stop()
        studio("up")
        studio("unmute")
    }

    @Test
    fun pairingThenResumingWithoutAFingerprintThenAColdStartWithOne() {
        pair()
        proofs("pair")

        studio("down")
        leaves(CONNECTED)
        studio("up")
        phase(CONNECTED, seconds = 60, asking = false)
        proofs("pair", "resume")

        studio("mute")
        leaves(CONNECTED)
        studio("unmute")
        phase(CONNECTED, seconds = 60, asking = false)
        proofs("pair", "resume", "resume")

        device.pressHome()
        studio("down")
        Thread.sleep(3_000)
        studio("up")
        launch()
        expect("a resume after the app was away", 90) {
            assertFalse("a fingerprint was asked for", isAsking())
            log() == before + listOf("pair", "resume", "resume", "resume")
        }
        phase(CONNECTED, asking = false)

        stop()
        launch()
        asks()
        studio("finger/match")
        phase(CONNECTED)
        proofs("pair", "resume", "resume", "resume", "full")
    }

    @Test
    fun aRefusedFingerCanBeTriedAgainOrGivenUp() {
        enter(studio("pair"))
        asks()
        studio("finger/fail")
        Thread.sleep(1_500)
        assertTrue("the prompt stays for another try", isAsking())
        cancelButton().click()
        phase(UNPAIRED)
        gone()

        // the code was not spent
        tap("Pair")
        asks()
        studio("finger/match")
        phase(CONNECTED)
        proofs("pair")
    }

    @Test
    fun aColdStartRefusedStaysLockedUntilUnlocked() {
        pair()
        stop()
        launch()
        asks()
        cancelButton().click()
        phase("Locked")
        tap("Unlock")
        asks()
        studio("finger/match")
        phase(CONNECTED)
        proofs("pair", "full")
    }

    @Test
    fun forgettingTheMacDismissesThePrompt() {
        pair()
        stop()
        launch()
        asks()
        device.executeShellCommand("am broadcast -n $APP/.ForgetReceiver")
        gone()
        phase(UNPAIRED)
        // a finger laid down after that approves nothing
        studio("finger/match")
        Thread.sleep(3_000)
        phase(UNPAIRED)
        proofs("pair")
    }

    @Test
    fun anApprovalAfterTheMacGaveUpAsksOnceMore() {
        pair()
        stop()
        launch()
        asks()
        // marspot-remote waits ten seconds for a handshake
        Thread.sleep(13_000)
        studio("finger/match")
        Thread.sleep(3_000)
        asks()
        studio("finger/match")
        phase(CONNECTED)
        proofs("pair", "full")
    }

    @Test
    fun tooManyWrongFingersLockTheSensorAndTheAppSaysSo() {
        enter(studio("pair"))
        asks()
        repeat(5) {
            studio("finger/fail")
            Thread.sleep(1_500)
        }
        phase("Biometrics are locked by Android")
        // Android's own lockout lasts 30 seconds
        Thread.sleep(32_000)
        tap("Pair")
        asks()
        studio("finger/match")
        phase(CONNECTED)
        proofs("pair")
    }

    private fun launch() {
        val intent = instrumentation.context.packageManager.getLaunchIntentForPackage(APP)!!
        instrumentation.context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    private fun stop() {
        device.executeShellCommand("am force-stop $APP")
        expect("the app to stop") { device.executeShellCommand("pidof $APP").isBlank() }
    }

    private fun enter(code: String) {
        device.findObject(By.pkg(APP).clazz("android.widget.EditText")).text = code
        tap("Pair")
    }

    private fun tap(text: String) {
        device.wait(Until.findObject(By.pkg(APP).text(text)), 10_000).click()
    }

    private fun pair() {
        enter(studio("pair"))
        asks()
        studio("finger/match")
        phase(CONNECTED)
        gone()
    }

    private fun cancelButton() = device.wait(Until.findObject(By.pkg("com.android.systemui").text("Cancel")), 10_000)

    private fun isAsking() = device.hasObject(By.pkg("com.android.systemui").text("Cancel"))

    private fun asks() {
        expect("a fingerprint prompt") { isAsking() }
        // the sensor starts shortly after the prompt is up
        Thread.sleep(1_000)
    }

    private fun gone() = expect("no fingerprint prompt") { !isAsking() }

    /** Waits for the app to show [text]; with [asking] false, fails if a fingerprint is asked for on the way. */
    private fun phase(text: String, seconds: Int = 20, asking: Boolean = true) = expect("the phase \"$text\"", seconds) {
        if (!asking) assertFalse("a fingerprint was asked for", isAsking())
        shows(text)
    }

    private fun leaves(text: String) = expect("the link to be given up", 60) { !shows(text) }

    private fun shows(text: String) = device.hasObject(By.pkg(APP).textStartsWith(text))

    private fun proofs(vararg how: String) = expect("${how.toList()} on the Mac") {
        val now = log()
        assertEquals(before, now.take(before.size))
        now.drop(before.size) == how.toList()
    }

    private fun expect(what: String, seconds: Int = 20, met: () -> Boolean) {
        val end = System.nanoTime() + seconds * 1_000_000_000L
        while (System.nanoTime() < end) {
            if (met()) return
            Thread.sleep(200)
        }
        fail("waited $seconds s for $what; on screen: ${device.texts()}; the Mac's log: ${log().drop(before.size)}")
    }

    private fun log() = studio("log").lines().filter { it.isNotEmpty() }
}
