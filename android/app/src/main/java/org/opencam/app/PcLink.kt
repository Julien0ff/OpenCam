package org.opencam.app

import android.os.Build
import android.os.Handler
import android.os.SystemClock
import android.util.Base64
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.json.JSONArray
import org.json.JSONObject
import java.net.InetAddress
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.SocketFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/**
 * Liaison chiffrée avec un PC. Les rappels arrivent sur [handler], et les méthodes
 * s'appellent depuis ce même fil.
 */
class PcLink(
    private val handler: Handler,
    private val pc: Pc,
    private val address: PcFinder.Address,
    /** Code du QR, seulement pour une nouvelle association. */
    private val code: String?,
    private val phoneId: String,
    private val cameras: JSONArray,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        /** `token` n'est donné qu'après une nouvelle association. */
        fun onWelcome(link: PcLink, pcName: String, token: String?)
        fun onAck(link: PcLink, n: Long)
        fun onKeyframeAsked(link: PcLink)
        fun onCameraAsked(link: PcLink, id: String)
        fun onTorchAsked(link: PcLink, on: Boolean)
        /** Refusé par le PC : `code`, `unknown` ou `decoder`. Inutile de réessayer. */
        fun onDenied(link: PcLink, reason: String)
        fun onLost(link: PcLink)
    }

    private val client = client(pc.fingerprint)
    private var finished = false
    private val socket: WebSocket = client.newWebSocket(
        Request.Builder().url("https://${literal(address.host)}:${address.port}/app").build(),
        Listener(),
    )

    fun send(message: JSONObject) {
        if (!finished) socket.send(message.toString())
    }

    fun send(picture: ByteArray) {
        if (!finished) socket.send(picture.toByteString())
    }

    fun close() {
        if (finished) return
        finished = true
        if (!socket.close(1000, null)) socket.cancel()
        // Si le PC ne répond pas à la fermeture, on coupe
        handler.postDelayed({ socket.cancel() }, 1_000)
        client.dispatcher.executorService.shutdown()
    }

    private fun finish(notify: () -> Unit) {
        if (finished) return
        finished = true
        client.dispatcher.executorService.shutdown()
        notify()
    }

    private inner class Listener : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
            val hello = JSONObject()
                .put("type", "hello").put("phone_id", phoneId)
                .put("name", phoneName()).put("os", "Android ${Build.VERSION.RELEASE}")
                .put("cameras", cameras)
            if (code != null) hello.put("code", code) else hello.put("token", pc.token)
            webSocket.send(hello.toString())
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            val message = runCatching { JSONObject(text) }.getOrNull() ?: return
            handler.post { if (!finished) receive(message) }
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) = Unit

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
            handler.post { finish { callbacks.onLost(this@PcLink) } }
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            android.util.Log.i("OpenCam", "Liaison perdue : $t")
            handler.post { finish { callbacks.onLost(this@PcLink) } }
        }
    }

    private fun receive(message: JSONObject) {
        when (message.optString("type")) {
            "welcome" -> callbacks.onWelcome(
                this, message.optString("pc_name").ifBlank { pc.name },
                message.optString("token").ifEmpty { null },
            )
            "ack" -> callbacks.onAck(this, message.optLong("n"))
            "keyframe" -> callbacks.onKeyframeAsked(this)
            "camera" -> callbacks.onCameraAsked(this, message.optString("id"))
            "torch" -> callbacks.onTorchAsked(this, message.optBoolean("on"))
            "denied" -> finish {
                socket.close(1000, null)
                callbacks.onDenied(this, message.optString("reason"))
            }
        }
    }

    companion object {
        fun now() = SystemClock.elapsedRealtime()

        private fun phoneName(): String {
            val maker = Build.MANUFACTURER.replaceFirstChar(Char::uppercase)
            return if (Build.MODEL.startsWith(maker, ignoreCase = true)) Build.MODEL else "$maker ${Build.MODEL}"
        }

        private fun literal(host: String) =
            if (':' in host) "[${host.substringBefore('%')}]" else host

        /** N'accepte que le PC dont la clé a été apprise par le QR code. */
        private fun client(fingerprint: String): OkHttpClient {
            val trust = object : X509TrustManager {
                override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                    val digest = MessageDigest.getInstance("SHA-256").digest(chain[0].publicKey.encoded)
                    val seen = Base64.encodeToString(digest, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
                    if (seen != fingerprint) throw CertificateException("Ce n'est pas le PC associé")
                }

                override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) =
                    throw CertificateException()

                override fun getAcceptedIssuers() = emptyArray<X509Certificate>()
            }
            val ssl = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), SecureRandom()) }
            return OkHttpClient.Builder()
                .socketFactory(PromptSockets)
                .sslSocketFactory(ssl.socketFactory, trust)
                // La clé fait foi, pas le nom : l'adresse du PC change avec le réseau
                .hostnameVerifier { _, _ -> true }
                .connectTimeout(4, TimeUnit.SECONDS)
                .writeTimeout(5, TimeUnit.SECONDS)
                .pingInterval(5, TimeUnit.SECONDS)
                .build()
        }
    }
}

/** Connexions qui envoient chaque image tout de suite, sans attendre de remplir un paquet. */
private object PromptSockets : SocketFactory() {
    override fun createSocket() = Socket().apply { tcpNoDelay = true }

    // OkHttp n'utilise que la version sans argument
    override fun createSocket(host: String, port: Int) = throw UnsupportedOperationException()
    override fun createSocket(host: String, port: Int, from: InetAddress, fromPort: Int) = throw UnsupportedOperationException()
    override fun createSocket(host: InetAddress, port: Int) = throw UnsupportedOperationException()
    override fun createSocket(host: InetAddress, port: Int, from: InetAddress, fromPort: Int) = throw UnsupportedOperationException()
}
