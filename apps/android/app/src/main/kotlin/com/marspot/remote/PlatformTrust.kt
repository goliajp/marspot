package com.marspot.remote

import android.net.http.X509TrustManagerExtensions
import java.io.ByteArrayInputStream
import java.security.KeyStore
import java.security.Principal
import java.security.cert.Certificate
import java.security.cert.CertificateException
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLSession
import javax.net.ssl.SSLSessionContext
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

/**
 * Judges the relay's certificate chain the way Android judges any TLS
 * server: the platform's default trust manager (system and user roots,
 * the app's network security config) for the chain, and the platform's
 * hostname verifier for the name. Called from native code.
 */
internal class PlatformTrust(
    private val trust: X509TrustManagerExtensions = X509TrustManagerExtensions(defaultTrustManager()),
    private val hostnames: HostnameVerifier = HttpsURLConnection.getDefaultHostnameVerifier(),
) {
    /** Null when [chain] (DER, leaf first) is trusted for [host]; otherwise why not. */
    fun verify(chain: Array<ByteArray>, host: String): String? {
        val certificates = try {
            val factory = CertificateFactory.getInstance("X.509")
            Array(chain.size) { factory.generateCertificate(ByteArrayInputStream(chain[it])) as X509Certificate }
        } catch (error: CertificateException) {
            return "The relay sent a certificate Android cannot read: ${error.message}"
        }
        try {
            // TLS 1.3 names no key exchange in the suite, as Android's own client passes it
            trust.checkServerTrusted(certificates, "GENERIC", host)
        } catch (error: CertificateException) {
            return "Android does not trust the relay's certificate: ${error.message}"
        }
        if (!hostnames.verify(host, PeerCertificates(host, certificates))) {
            return "The relay's certificate is not issued for $host"
        }
        return null
    }

    private companion object {
        fun defaultTrustManager(): X509TrustManager {
            val factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
            factory.init(null as KeyStore?)
            return factory.trustManagers.filterIsInstance<X509TrustManager>().first()
        }
    }
}

/** What the hostname verifier reads from a session: the peer's host and chain. */
private class PeerCertificates(private val host: String, private val chain: Array<X509Certificate>) : SSLSession {
    override fun getPeerHost(): String = host
    override fun getPeerCertificates(): Array<Certificate> = Array(chain.size) { chain[it] }
    override fun getPeerPrincipal(): Principal = chain[0].subjectX500Principal
    override fun getPeerPort(): Int = -1
    override fun getId(): ByteArray = ByteArray(0)
    override fun getSessionContext(): SSLSessionContext? = null
    override fun getCreationTime(): Long = 0
    override fun getLastAccessedTime(): Long = 0
    override fun invalidate() = Unit
    override fun isValid(): Boolean = false
    override fun putValue(name: String, value: Any) = Unit
    override fun getValue(name: String): Any? = null
    override fun removeValue(name: String) = Unit
    override fun getValueNames(): Array<String> = emptyArray()
    override fun getLocalCertificates(): Array<Certificate>? = null
    override fun getLocalPrincipal(): Principal? = null
    override fun getCipherSuite(): String = "TLS_NULL_WITH_NULL_NULL"
    override fun getProtocol(): String = "TLSv1.3"
    override fun getPacketBufferSize(): Int = 0
    override fun getApplicationBufferSize(): Int = 0

    @Deprecated("javax.security.cert is deprecated")
    @Suppress("DEPRECATION")
    override fun getPeerCertificateChain(): Array<javax.security.cert.X509Certificate> =
        throw UnsupportedOperationException()
}
