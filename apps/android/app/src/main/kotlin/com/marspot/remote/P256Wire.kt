package com.marspot.remote

import java.math.BigInteger
import java.security.SignatureException
import java.security.interfaces.ECPublicKey

private const val COORDINATE_BYTES = 32
internal const val P256_PUBLIC_KEY_BYTES = 1 + COORDINATE_BYTES * 2

internal fun p256PublicKey(publicKey: ECPublicKey): ByteArray =
    byteArrayOf(0x04) + coordinate(publicKey.w.affineX) + coordinate(publicKey.w.affineY)

private fun coordinate(value: BigInteger): ByteArray {
    val bytes = value.toByteArray()
    val start = if (bytes.size > COORDINATE_BYTES && bytes[0] == 0.toByte()) 1 else 0
    val size = bytes.size - start
    require(value.signum() >= 0 && size <= COORDINATE_BYTES)
    return ByteArray(COORDINATE_BYTES).also { bytes.copyInto(it, COORDINATE_BYTES - size, start) }
}

internal fun p256RawSignature(der: ByteArray): ByteArray = DerSignature(der).raw()

private class DerSignature(private val der: ByteArray) {
    private var offset = 0

    fun raw(): ByteArray {
        if (next() != 0x30 || next() != der.size - 2 || der.size > 72) invalid()
        val raw = ByteArray(2 * COORDINATE_BYTES)
        copyInteger(raw, 0)
        copyInteger(raw, COORDINATE_BYTES)
        if (offset != der.size) invalid()
        return raw
    }

    private fun copyInteger(raw: ByteArray, destination: Int) {
        if (next() != 0x02) invalid()
        var size = next()
        if (size !in 1..(COORDINATE_BYTES + 1) || offset + size > der.size) invalid()
        if (der[offset] < 0) invalid()
        if (der[offset] == 0.toByte()) {
            if (size == 1 || der[offset + 1] >= 0) invalid()
            offset++
            size--
        }
        if (size > COORDINATE_BYTES) invalid()
        der.copyInto(raw, destination + COORDINATE_BYTES - size, offset, offset + size)
        offset += size
    }

    private fun next(): Int {
        if (offset == der.size) invalid()
        return der[offset++].toInt() and 0xff
    }

    private fun invalid(): Nothing = throw SignatureException("Invalid DER P-256 signature")
}
