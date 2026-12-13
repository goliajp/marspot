package com.marspot.remote

import android.app.Application
import android.os.Bundle
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import java.io.IOException
import java.security.GeneralSecurityException
import kotlinx.coroutines.launch

class MarspotApplication : Application() {
    internal var connectionRequest: ConnectionRequest? by mutableStateOf(null)
    internal var connection: RemoteConnection? by mutableStateOf(null)
    internal var isUnlocking by mutableStateOf(false)
    internal var wasDisconnected by mutableStateOf(false)

    internal fun connectionClosed(ended: RemoteConnection) {
        mainExecutor.execute {
            ended.close()
            if (connection === ended) {
                connection = null
                wasDisconnected = true
            }
        }
    }
}

class MainActivity : ComponentActivity() {
    private var status: UnlockStatus by mutableStateOf(UnlockStatus.Locked)
    private var attemptedRequest: ConnectionRequest? by mutableStateOf(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val app = application as MarspotApplication
        setContent {
            val request = app.connectionRequest
            val currentStatus = if (request === attemptedRequest) status else UnlockStatus.Locked
            val connectionStatus = when {
                app.connection != null -> R.string.connection_ready
                app.isUnlocking -> R.string.connection_unlocking
                request == null && app.wasDisconnected -> R.string.connection_disconnected
                request == null -> R.string.connection_unavailable
                else -> currentStatus.message
            }
            MaterialTheme {
                ColdStartScreen(
                    status = connectionStatus,
                    canUnlock = request != null && app.connection == null && !app.isUnlocking && currentStatus.canUnlock,
                    onUnlock = { request?.let { unlock(app, it) } },
                )
            }
        }
    }

    private fun unlock(app: MarspotApplication, request: ConnectionRequest) {
        if (app.isUnlocking || app.connection != null || app.connectionRequest !== request) return
        app.isUnlocking = true
        attemptedRequest = request
        status = UnlockStatus.Locked
        lifecycleScope.launch {
            try {
                val keys = DeviceKeyStore(this@MainActivity)
                val connection = RemoteConnection.open(
                    request, keys, BiometricSigner(this@MainActivity, keys), app::connectionClosed,
                )
                if (app.connectionRequest === request) {
                    app.connection = connection
                    app.connectionRequest = null
                    app.wasDisconnected = false
                } else {
                    connection.close()
                }
            } catch (error: BiometricAuthenticationException) {
                status = when {
                    error.wasCancelled -> UnlockStatus.Locked
                    error.isLockedOut -> UnlockStatus.BiometricsLocked
                    else -> UnlockStatus.AuthenticationFailed
                }
            } catch (error: BiometricUnavailableException) {
                status = if (error.needsEnrollment) UnlockStatus.Repair else UnlockStatus.BiometricsUnavailable
            } catch (_: KeyPermanentlyInvalidatedException) {
                status = UnlockStatus.Repair
            } catch (_: DeviceKeyUnavailableException) {
                status = UnlockStatus.Repair
            } catch (_: GeneralSecurityException) {
                status = UnlockStatus.ConnectionFailed
            } catch (_: IOException) {
                status = UnlockStatus.ConnectionFailed
            } catch (_: RemoteClientException) {
                status = UnlockStatus.ConnectionFailed
            } finally {
                app.isUnlocking = false
            }
        }
    }
}

private enum class UnlockStatus(val message: Int) {
    Locked(R.string.connection_locked),
    Repair(R.string.device_key_unavailable),
    BiometricsUnavailable(R.string.biometric_unavailable),
    BiometricsLocked(R.string.biometric_locked),
    AuthenticationFailed(R.string.biometric_failed),
    ConnectionFailed(R.string.connection_failed);

    val canUnlock: Boolean
        get() = this != Repair
}

@Composable
private fun ColdStartScreen(status: Int, canUnlock: Boolean, onUnlock: () -> Unit) {
    Column(
        modifier = Modifier.fillMaxSize().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineMedium)
        Button(onClick = onUnlock, enabled = canUnlock) {
            Text(stringResource(R.string.unlock))
        }
        Text(stringResource(status))
    }
}
