// SPDX-License-Identifier: MIT
package io.github.groovist.app

import io.github.groovist.app.core.Fetched
import io.github.groovist.app.core.Fetcher
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URI
import java.net.URL

/** The standard flavour's fetcher: Rust decides what is asked, this only asks (PRV-2 to PRV-7). */
internal fun networkFetcher(): Fetcher? = PlatformFetcher()

/** The most an answer may hold: a cover image is far smaller. */
private const val MAX_BODY = 16 * 1024 * 1024

private const val CONNECT_MS = 15_000

private const val READ_MS = 30_000

/**
 * GETs with the platform's TLS and certificates. No redirects followed (Rust checks each
 * hop's host), no cache, and no header beyond the platform's own but the User-Agent.
 */
private class PlatformFetcher : Fetcher {
    override fun fetch(
        url: String,
        userAgent: String,
        proxy: String?,
    ): Fetched =
        try {
            val connection = URL(url).openConnection(proxyOf(proxy)) as HttpURLConnection
            try {
                connection.instanceFollowRedirects = false
                connection.useCaches = false
                connection.connectTimeout = CONNECT_MS
                connection.readTimeout = READ_MS
                connection.setRequestProperty("User-Agent", userAgent)
                val status = connection.responseCode
                val stream = if (status in 200..299) connection.inputStream else connection.errorStream
                val body = stream?.use { read(it) } ?: ByteArray(0)
                Fetched(status.toUShort(), connection.getHeaderField("Location"), body)
            } finally {
                connection.disconnect()
            }
        } catch (_: Exception) {
            // Whatever went wrong, Rust sees no answer: a throw here would crash the app.
            NO_ANSWER
        }
}

private val NO_ANSWER = Fetched(0u, null, ByteArray(0))

/** Reads [stream] whole, or fails past [MAX_BODY]. */
private fun read(stream: InputStream): ByteArray {
    val out = ByteArrayOutputStream()
    val buffer = ByteArray(BUFFER)
    while (true) {
        val n = stream.read(buffer)
        if (n < 0) return out.toByteArray()
        out.write(buffer, 0, n)
        if (out.size() > MAX_BODY) throw IOException("answer too large")
    }
}

private const val BUFFER = 64 * 1024

/**
 * `socks://host:port` or `http://host:port` as a proxy (PRV-7); none if null. The host is
 * left unresolved, so a SOCKS proxy such as Orbot looks it up too.
 */
private fun proxyOf(proxy: String?): Proxy {
    if (proxy == null) return Proxy.NO_PROXY
    val uri = URI(proxy)
    val type = if (uri.scheme == "socks") Proxy.Type.SOCKS else Proxy.Type.HTTP
    return Proxy(type, InetSocketAddress.createUnresolved(uri.host, uri.port))
}
