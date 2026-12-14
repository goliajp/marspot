package com.marspot.remote

import android.content.Context
import android.content.pm.PackageManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec

internal class DeviceKeyUnavailableException : GeneralSecurityException("Device key unavailable")

/** The device keeps no keys in secure hardware, so it cannot be paired. */
internal class SecureHardwareUnavailableException : GeneralSecurityException("No secure hardware for the device key")

internal class DeviceKeyStore(context: Context, private val acceptsSoftware: Boolean = acceptsSoftwareKeys) {
    private val hasStrongBox = context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
    private val store = KeyStore.getInstance(PROVIDER).apply { load(null) }

    @Synchronized
    fun enroll(alias: String): ByteArray {
        check(!store.containsAlias(alias)) { "Device key already exists" }
        val key = generate(alias)
        val info = KeyFactory.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER)
            .getKeySpec(key.private, KeyInfo::class.java)
        if (!acceptsSoftware &&
            info.securityLevel != KeyProperties.SECURITY_LEVEL_STRONGBOX &&
            info.securityLevel != KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT
        ) {
            store.deleteEntry(alias)
            throw SecureHardwareUnavailableException()
        }
        return p256PublicKey(key.public as ECPublicKey)
    }

    @Synchronized
    fun publicKey(alias: String): ByteArray {
        val publicKey = store.getCertificate(alias)?.publicKey as? ECPublicKey ?: throw DeviceKeyUnavailableException()
        return p256PublicKey(publicKey)
    }

    @Synchronized
    fun forget(alias: String) {
        store.deleteEntry(alias)
    }

    @Synchronized
    fun prepareSignature(alias: String): Signature {
        val key = store.getKey(alias, null) as? PrivateKey ?: throw DeviceKeyUnavailableException()
        return Signature.getInstance("SHA256withECDSA").apply { initSign(key) }
    }

    private fun generate(alias: String): KeyPair {
        if (hasStrongBox) {
            try {
                return generate(alias, KeyStorage.StrongBox)
            } catch (_: StrongBoxUnavailableException) {
                // some devices advertise StrongBox without supporting this key configuration
            }
        }
        return generate(alias, KeyStorage.Default)
    }

    private fun generate(alias: String, storage: KeyStorage): KeyPair {
        val parameters = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setUserAuthenticationRequired(true)
            .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            .setInvalidatedByBiometricEnrollment(true)
            .setIsStrongBoxBacked(storage == KeyStorage.StrongBox)
            .build()
        return KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER)
            .apply { initialize(parameters) }
            .generateKeyPair()
    }

    private enum class KeyStorage { StrongBox, Default }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
    }
}
