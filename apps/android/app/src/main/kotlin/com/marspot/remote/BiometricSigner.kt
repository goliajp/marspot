package com.marspot.remote

import android.app.Activity
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import java.security.GeneralSecurityException
import java.security.Signature
import java.security.SignatureException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine

internal class BiometricUnavailableException(val code: Int) :
    GeneralSecurityException("Strong biometrics unavailable: $code") {
    val needsEnrollment: Boolean
        get() = code == BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED
}

internal class BiometricAuthenticationException(val code: Int, message: CharSequence) :
    GeneralSecurityException(message.toString()) {
    val wasCancelled: Boolean
        get() = code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED ||
            code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED

    val isLockedOut: Boolean
        get() = code == BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT ||
            code == BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT
}

internal class BiometricSigner(private val activity: Activity, private val keys: DeviceKeyStore) {
    suspend fun sign(alias: String, challenge: ByteArray): ByteArray {
        val manager = activity.getSystemService(BiometricManager::class.java)
        val availability = manager?.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            ?: BiometricManager.BIOMETRIC_ERROR_NO_HARDWARE
        if (availability != BiometricManager.BIOMETRIC_SUCCESS) throw BiometricUnavailableException(availability)
        return try {
            authenticate(keys.prepareSignature(alias), challenge)
        } catch (error: BiometricAuthenticationException) {
            if (error.isLockedOut) keys.forget(alias)
            throw error
        }
    }

    private suspend fun authenticate(signature: Signature, challenge: ByteArray): ByteArray =
        suspendCancellableCoroutine { continuation ->
            val cancellation = CancellationSignal()
            val executor = activity.mainExecutor
            val prompt = BiometricPrompt.Builder(activity)
                .setTitle(activity.getString(R.string.unlock))
                .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                .setNegativeButton(activity.getString(R.string.cancel), executor) { _, _ ->
                    if (!continuation.isActive) return@setNegativeButton
                    continuation.resumeWithException(
                        BiometricAuthenticationException(
                            BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED, activity.getString(R.string.cancel),
                        ),
                    )
                }
                .build()

            continuation.invokeOnCancellation { cancellation.cancel() }
            prompt.authenticate(
                BiometricPrompt.CryptoObject(signature), cancellation, executor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        if (!continuation.isActive) return
                        try {
                            val authorized = result.cryptoObject?.signature
                                ?: throw SignatureException("Biometric prompt returned no signing operation")
                            authorized.update(challenge)
                            continuation.resume(p256RawSignature(authorized.sign()))
                        } catch (error: SignatureException) {
                            continuation.resumeWithException(error)
                        }
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        if (continuation.isActive) {
                            continuation.resumeWithException(BiometricAuthenticationException(errorCode, errString))
                        }
                    }
                },
            )
        }
}
