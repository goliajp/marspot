package com.marspot.remote.e2e

import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.UiDevice
import java.io.ByteArrayOutputStream
import java.net.Socket

/** One command to apps/e2e/studio.py on the emulator's host. */
internal fun studio(command: String): String {
    val port = InstrumentationRegistry.getArguments().getString("control")
    checkNotNull(port) { "run by bin/test-mobile-android.sh" }
    // 10.0.2.2 is the emulator's address for its host
    Socket("10.0.2.2", port.toInt()).use { socket ->
        socket.getOutputStream().write("GET /$command HTTP/1.0\r\n\r\n".encodeToByteArray())
        val (head, body) = socket.getInputStream().readBytes().decodeToString().split("\r\n\r\n", limit = 2)
        check(head.substringBefore("\r\n").endsWith(" 200 OK")) { "$command: $head" }
        return body
    }
}

/** Every text on the screen, for a failure's message. */
internal fun UiDevice.texts(): List<String> {
    val screen = ByteArrayOutputStream().also { dumpWindowHierarchy(it) }.toString()
    return Regex("text=\"([^\"]+)\"").findAll(screen).map { it.groupValues[1] }.toList()
}
