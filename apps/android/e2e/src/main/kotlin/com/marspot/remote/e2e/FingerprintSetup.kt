package com.marspot.remote.e2e

import android.app.KeyguardManager
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.UiObject2
import androidx.test.uiautomator.Until
import org.junit.Test
import org.junit.runner.RunWith

/** Enrols the emulator's finger 1 through Settings; run once, before the tests. */
@RunWith(AndroidJUnit4::class)
class FingerprintSetup {
    private val device = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

    @Test
    fun enrol() {
        unlock()
        device.executeShellCommand("am start -a android.settings.FINGERPRINT_ENROLL")
        // Settings can take long to show on an emulator that has just started
        sees("Re-enter your PIN", seconds = 90)
        enterPin()
        // the consent page has to be read to its end before it can be accepted
        tap("MORE")
        tap("I AGREE")
        sees("Touch the sensor")
        run touching@{
            repeat(20) {
                if (device.hasObject(By.text("Fingerprint added"))) return@touching
                studio("finger/match")
                Thread.sleep(700)
            }
        }
        tap("DONE")
        device.pressHome()
    }

    /** A PIN set on a running device can bring its lock screen up. */
    private fun unlock() {
        val keyguard = InstrumentationRegistry.getInstrumentation().context.getSystemService(KeyguardManager::class.java)
        repeat(10) {
            if (!keyguard.isKeyguardLocked) return
            device.wakeUp()
            device.executeShellCommand("wm dismiss-keyguard")
            // the PIN pad comes up when the lock screen is swiped away
            device.swipe(device.displayWidth / 2, device.displayHeight * 9 / 10, device.displayWidth / 2, device.displayHeight / 4, 20)
            Thread.sleep(2_000)
            enterPin()
            Thread.sleep(2_000)
        }
        throw AssertionError("still locked; on screen: ${device.texts()}")
    }

    private fun enterPin() {
        device.executeShellCommand("input text ${InstrumentationRegistry.getArguments().getString("pin")}")
        device.pressEnter()
    }

    private fun tap(text: String) {
        sees(text).click()
        device.waitForIdle()
    }

    private fun sees(text: String, seconds: Int = 20): UiObject2 =
        device.wait(Until.findObject(By.text(text)), seconds * 1_000L)
            ?: throw AssertionError("no \"$text\"; on screen: ${device.texts()}")
}
