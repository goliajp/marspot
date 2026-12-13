package com.marspot.remote

import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.spec.X509EncodedKeySpec
import javax.crypto.KeyAgreement

private val X25519_SPKI_PREFIX = byteArrayOf(0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00)
private const val X25519_PUBLIC_KEY_BYTES = 32

internal class X25519 {
    private val keyPair = KeyPairGenerator.getInstance("XDH").generateKeyPair()

    val publicKey: ByteArray
        get() {
            val spki = keyPair.public.encoded
            check(spki.size == X25519_SPKI_PREFIX.size + X25519_PUBLIC_KEY_BYTES)
            check(spki.copyOf(X25519_SPKI_PREFIX.size).contentEquals(X25519_SPKI_PREFIX))
            return spki.copyOfRange(X25519_SPKI_PREFIX.size, spki.size)
        }

    fun agree(peer: ByteArray): ByteArray {
        require(peer.size == X25519_PUBLIC_KEY_BYTES)
        val key = KeyFactory.getInstance("XDH")
            .generatePublic(X509EncodedKeySpec(X25519_SPKI_PREFIX + peer))
        return KeyAgreement.getInstance("XDH").run {
            init(keyPair.private)
            doPhase(key, true)
            generateSecret()
        }
    }
}
