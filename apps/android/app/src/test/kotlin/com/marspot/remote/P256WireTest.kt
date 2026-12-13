package com.marspot.remote

import java.security.KeyPairGenerator
import java.security.Signature
import java.security.SignatureException
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.HexFormat
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P256WireTest {
    @Test
    fun rawSignatureCanBeVerifiedByAnIndependentP1363Verifier() {
        val key = KeyPairGenerator.getInstance("EC").apply {
            initialize(ECGenParameterSpec("secp256r1"))
        }.generateKeyPair()
        val challenge = ByteArray(32) { it.toByte() }
        val der = Signature.getInstance("SHA256withECDSA").run {
            initSign(key.private)
            update(challenge)
            sign()
        }

        val raw = p256RawSignature(der)
        assertEquals(64, raw.size)
        val verifies = Signature.getInstance("SHA256withECDSAinP1363Format").run {
            initVerify(key.public)
            update(challenge)
            verify(raw)
        }
        assertTrue(verifies)
    }

    @Test
    fun shortAndSignPaddedIntegersAreNormalizedTo32BytesEach() {
        val der = HexFormat.of().parseHex("300702017f02020080")
        val expected = ByteArray(64).apply {
            this[31] = 0x7f
            this[63] = 0x80.toByte()
        }
        assertArrayEquals(expected, p256RawSignature(der))
    }

    @Test
    fun nonCanonicalIntegerIsRejected() {
        val der = HexFormat.of().parseHex("30070202007f020101")
        assertThrows(SignatureException::class.java) { p256RawSignature(der) }
    }

    @Test
    fun publicKeyIsTheFinalUncompressedPointInTheProviderSpki() {
        val key = KeyPairGenerator.getInstance("EC").apply {
            initialize(ECGenParameterSpec("secp256r1"))
        }.generateKeyPair().public as ECPublicKey
        val wire = p256PublicKey(key)
        assertEquals(65, wire.size)
        assertEquals(4, wire[0].toInt())
        assertArrayEquals(key.encoded.takeLast(65).toByteArray(), wire)
    }
}
