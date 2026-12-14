package com.marspot.remote

import android.app.Activity
import android.app.Application
import android.content.Context
import android.os.Bundle
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.SecureRandom
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class MarspotApplication : Application() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var job: Job? = null
    private var coldStarted = false

    /** The activity a biometric prompt can show in, while one is resumed. */
    internal var activity: Activity? = null

    internal var phase: Phase by mutableStateOf(Phase.Unpaired)
        private set
    internal var messages by mutableIntStateOf(0)
        private set

    internal val controller by lazy {
        RemoteController(
            access = AndroidStudioAccess(this),
            store = PreferencesStudioStore(this),
            delayFor = { attempt -> reconnectDelay(attempt) },
            sleep = { delay(it) },
            describe = { failureText(this, it) },
            onPhase = { phase = it },
            onMessage = { messages++ },
        )
    }

    override fun onCreate() {
        super.onCreate()
        phase = controller.phase
    }

    /** A cold start opens the paired studio once, as if unlocked. */
    internal fun coldStart() {
        if (coldStarted) return
        coldStarted = true
        if (controller.phase == Phase.Locked) launchOnce { controller.unlock() }
    }

    internal fun unlock() = launchOnce { controller.unlock() }

    internal fun pair(code: String) = launchOnce { controller.pair(code) }

    internal fun forget() {
        val running = job
        scope.launch {
            running?.cancel()
            running?.join()
            controller.forget()
            messages = 0
        }
    }

    private fun launchOnce(action: suspend () -> Unit) {
        if (job?.isActive == true) return
        job = scope.launch { action() }
    }
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val app = application as MarspotApplication
        setContent {
            MaterialTheme {
                RemoteScreen(
                    phase = app.phase,
                    paired = app.controller.studio != null,
                    messages = app.messages,
                    onPair = app::pair,
                    onUnlock = app::unlock,
                    onForget = app::forget,
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        val app = application as MarspotApplication
        app.activity = this
        app.coldStart()
    }

    override fun onPause() {
        val app = application as MarspotApplication
        if (app.activity === this) app.activity = null
        super.onPause()
    }
}

/** The real calls behind the controller: Keystore keys, biometrics, the relay link. */
private class AndroidStudioAccess(private val app: MarspotApplication) : StudioAccess<RemoteConnection> {
    private val keys by lazy { DeviceKeyStore(app) }
    private val trust by lazy { PlatformTrust() }

    private fun signer(): BiometricSigner {
        val activity = app.activity ?: throw IOException("Open Marspot to approve with biometrics")
        return BiometricSigner(activity, keys)
    }

    override suspend fun pair(code: String): Pair<PairedStudio, RemoteConnection> {
        val alias = "marspot-device-${UUID.randomUUID()}"
        val deviceId = ByteArray(16).also { SecureRandom().nextBytes(it) }
        keys.enroll(alias)
        try {
            val request = PairingRequest(deviceId, alias) { endpoint -> RelayTransport.open(endpoint, trust) }
            val paired = RemoteConnection.pair(code, request, keys, signer()) {}
            follow(paired.connection)
            return PairedStudio(paired.studio, deviceId, alias) to paired.connection
        } catch (error: Throwable) {
            keys.forget(alias)
            throw error
        }
    }

    override suspend fun open(studio: PairedStudio): RemoteConnection {
        val request = ConnectionRequest(
            studioIdentity = studio.endpoint.identity,
            deviceId = studio.deviceId,
            deviceKeyAlias = studio.deviceKeyAlias,
            openTransport = { RelayTransport.open(studio.endpoint, trust) },
        )
        return RemoteConnection.open(request, keys, signer()) {}.also { follow(it) }
    }

    override suspend fun resume(
        previous: RemoteConnection,
        studio: PairedStudio,
        resumed: (RemoteConnection) -> Unit,
    ): RemoteConnection {
        val connection = previous.resume(RelayTransport.open(studio.endpoint, trust))
        resumed(connection)
        // a link failure here leaves the connection disconnected and resumable;
        // the controller resumes or closes it
        connection.subscribe()
        return connection
    }

    override fun forget(studio: PairedStudio) = keys.forget(studio.deviceKeyAlias)

    // the pane list is what the app follows once connected
    private suspend fun follow(connection: RemoteConnection) {
        try {
            connection.subscribe()
        } catch (error: Throwable) {
            connection.close()
            throw error
        }
    }
}

private class PreferencesStudioStore(context: Context) : StudioStore {
    private val preferences = context.getSharedPreferences("paired-studio", Context.MODE_PRIVATE)

    override fun load(): PairedStudio? = PairedStudio.from { preferences.getString(it, null) }

    override fun save(studio: PairedStudio) {
        val editor = preferences.edit().clear()
        studio.fields().forEach { (key, value) -> editor.putString(key, value) }
        check(editor.commit()) { "Could not keep the paired studio" }
    }

    override fun clear() {
        check(preferences.edit().clear().commit()) { "Could not forget the paired studio" }
    }
}

private val spread = SecureRandom()

private fun reconnectDelay(attempt: Int): Long? =
    reconnectDelayMs(attempt, spread.nextDouble()).takeIf { it >= 0 }

/** Null when the person cancelled and nothing needs saying. */
private fun failureText(context: Context, error: Throwable): String? = when (error) {
    is BiometricAuthenticationException -> when {
        error.wasCancelled -> null
        error.isLockedOut -> context.getString(R.string.biometric_locked)
        else -> context.getString(R.string.biometric_failed)
    }
    is BiometricUnavailableException -> context.getString(
        if (error.needsEnrollment) R.string.device_key_unavailable else R.string.biometric_unavailable,
    )
    is KeyPermanentlyInvalidatedException, is DeviceKeyUnavailableException ->
        context.getString(R.string.device_key_unavailable)
    is LinkException -> linkFailureText(error)
    is RemoteClientException -> when (error.status) {
        1 -> context.getString(R.string.pairing_code_invalid)
        14 -> context.getString(R.string.pairing_code_expired)
        else -> context.getString(R.string.connection_failed)
    }
    is IOException, is GeneralSecurityException ->
        context.getString(R.string.connection_failed) + error.message?.let { ": $it" }.orEmpty()
    else -> context.getString(R.string.connection_failed)
}

@Composable
private fun RemoteScreen(
    phase: Phase,
    paired: Boolean,
    messages: Int,
    onPair: (String) -> Unit,
    onUnlock: () -> Unit,
    onForget: () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxSize().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineMedium)
        val working = phase is Phase.Pairing || phase is Phase.Connecting || phase is Phase.Reconnecting ||
            phase is Phase.Waiting
        if (working) CircularProgressIndicator()
        Text(phaseText(phase, messages), modifier = Modifier.testTag("phase"))
        when {
            !paired -> PairingForm(enabled = !working, onPair = onPair)
            else -> {
                if (!working && phase !is Phase.Connected) {
                    Button(onClick = onUnlock) { Text(stringResource(R.string.unlock)) }
                }
                // also ends a connection or a reconnect that is still running
                TextButton(onClick = onForget, modifier = Modifier.testTag("forget")) {
                    Text(stringResource(R.string.forget_studio))
                }
            }
        }
    }
}

@Composable
private fun PairingForm(enabled: Boolean, onPair: (String) -> Unit) {
    var code by rememberSaveable { mutableStateOf("") }
    OutlinedTextField(
        value = code,
        onValueChange = { code = it },
        label = { Text(stringResource(R.string.pairing_code)) },
        singleLine = true,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth().testTag("pairing-code"),
    )
    Button(onClick = { onPair(code) }, enabled = enabled && code.isNotBlank()) {
        Text(stringResource(R.string.pair))
    }
}

@Composable
private fun phaseText(phase: Phase, messages: Int): String = when (phase) {
    Phase.Unpaired -> stringResource(R.string.pairing_prompt)
    Phase.Pairing -> stringResource(R.string.pairing)
    Phase.Locked -> stringResource(R.string.connection_locked)
    is Phase.Connecting -> stringResource(R.string.connection_unlocking)
    Phase.Connected -> stringResource(R.string.connection_ready, messages)
    is Phase.Reconnecting -> stringResource(R.string.connection_resuming)
    is Phase.Waiting -> stringResource(R.string.connection_waiting, phase.reason, (phase.delayMs + 999) / 1000)
    is Phase.Failed -> phase.reason
}
