package org.opencam.app

import android.content.Context
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import android.view.Surface
import org.json.JSONObject

enum class Link { CONNECTING, CONNECTED, LOST, REFUSED }

/** Ce que l'écran affiche. */
data class StreamState(
    val link: Link = Link.CONNECTING,
    val pcName: String = "",
    /** Vrai si le PC a reçu des images dans les deux dernières secondes. */
    val sending: Boolean = false,
    val fps: Int = 0,
    val megabits: Float = 0f,
    val delayMs: Long = 0,
    val slowNetwork: Boolean = false,
    val hot: Boolean = false,
    val lens: Lens? = null,
    val quality: Quality? = null,
    val torch: Boolean = false,
    val problem: String? = null,
)

/**
 * Relie la caméra au PC et refait la liaison quand elle tombe. Tout se passe sur un fil
 * à part, les méthodes publiques peuvent être appelées de n'importe où.
 */
class StreamEngine(context: Context, private var pc: Pc, private var code: String?, private val onState: (StreamState) -> Unit) {
    private val context = context.applicationContext
    private val store = PcStore(context)
    private val thread = HandlerThread("stream").apply { start() }
    private val handler = Handler(thread.looper)
    private val main = Handler(Looper.getMainLooper())
    private val power = context.getSystemService(PowerManager::class.java)

    val lenses: List<Lens> = listLenses(context)
    private var lens = lenses.find { it.id == store.camera } ?: lenses.firstOrNull()
    private var quality = lens?.let(::preferredQuality)

    private var state = StreamState(pcName = pc.name)
    private var running = false
    private var preview: Surface? = null
    private var streamer: CameraStreamer? = null
    private var format: JSONObject? = null
    private var link: PcLink? = null
    private var welcomed = false
    private var flow = FlowControl(0)
    private var nearby: PcFinder.Address? = null
    private var attempts = 0
    private var thermalShare = 1f

    @Volatile var deviceDegrees = 0

    // Mesures de la dernière seconde
    private var acks = 0L
    private var lastAcks = 0L
    private var lastAckAt = 0L
    private var bytes = 0L
    private var ticks = 0
    private var encoded = 0
    private var skipped = 0

    private val thermalListener = if (Build.VERSION.SDK_INT >= 29) {
        PowerManager.OnThermalStatusChangedListener { status -> handler.post { onThermal(status) } }
    } else null

    private fun preferredQuality(lens: Lens): Quality =
        lens.qualities.find { it.key == store.quality }
            ?: lens.qualities.find { it.height <= 1080 && it.fps == 30 }
            ?: lens.qualities.last()

    private fun update(change: StreamState.() -> StreamState) {
        val next = state.change()
        if (next == state) return
        state = next
        main.post { onState(next) }
    }

    // --- Commandes de l'écran ---

    fun start() = handler.post {
        if (running) return@post
        running = true
        if (Build.VERSION.SDK_INT >= 29) power.addThermalStatusListener(context.mainExecutor, thermalListener!!)
        update { copy(lens = this@StreamEngine.lens, quality = this@StreamEngine.quality) }
        if (lens == null) update { copy(problem = "Aucune caméra utilisable sur ce téléphone") }
        connect()
        handler.postDelayed(tick, 1_000)
    }

    fun stop() = handler.post {
        if (!running) return@post
        running = false
        if (Build.VERSION.SDK_INT >= 29) power.removeThermalStatusListener(thermalListener!!)
        handler.removeCallbacksAndMessages(null)
        closeCamera()
        link?.close()
        link = null
    }

    fun release() {
        stop()
        thread.quitSafely()
    }

    /** `null` quand l'écran n'est plus visible. Rend la main une fois la caméra détachée. */
    fun setPreview(surface: Surface?) {
        if (surface != null) {
            handler.post {
                preview = surface
                openCamera()
            }
            return
        }
        val detached = java.util.concurrent.CountDownLatch(1)
        val posted = handler.postAtFrontOfQueue {
            preview = null
            closeCamera()
            detached.countDown()
        }
        if (posted) detached.await(2, java.util.concurrent.TimeUnit.SECONDS)
    }

    fun choose(newLens: Lens? = null, newQuality: Quality? = null) = handler.post { change(newLens, newQuality) }

    fun setTorch(on: Boolean) = handler.post { torch(on) }

    fun retryCamera() = handler.post { openCamera() }

    /** Le PC vient d'être vu à cette adresse. */
    fun onAddress(address: PcFinder.Address?) = handler.post {
        val news = address != null && address != nearby
        nearby = address ?: nearby
        if (news && running && state.link == Link.LOST) {
            handler.removeCallbacks(reconnect)
            connect()
        }
    }

    // --- Caméra ---

    private fun change(newLens: Lens?, newQuality: Quality?) {
        val chosen = newLens ?: lens ?: return
        val better = newQuality ?: quality?.takeIf { it in chosen.qualities } ?: preferredQuality(chosen)
        if (chosen == lens && better == quality) return
        lens = chosen
        quality = better
        store.camera = chosen.id
        if (newQuality != null) store.quality = newQuality.key
        openCamera()
    }

    private fun openCamera() {
        closeCamera()
        val surface = preview ?: return
        val lens = lens ?: return
        val quality = quality ?: return
        flow.fullBitrate = quality.bitrate
        flow.onNewStream()
        update { copy(lens = lens, quality = quality, torch = false, problem = null) }
        try {
            streamer = CameraStreamer(context, handler, lens, quality, surface, flow.bitrate, cameraCallbacks).also { it.open() }
        } catch (e: Exception) {
            Log.e(TAG, "Encodeur refusé", e)
            lowerQuality("Ce téléphone refuse ${quality.label}")
        }
    }

    private fun closeCamera() {
        streamer?.close()
        streamer = null
        format = null
    }

    private fun lowerQuality(message: String) {
        val current = quality ?: return
        val lighter = lens?.qualities?.dropWhile { it != current }?.drop(1)?.firstOrNull()
        closeCamera()
        if (lighter == null) return update { copy(problem = message) }
        quality = lighter
        openCamera()
        main.post { android.widget.Toast.makeText(context, "$message : passage en ${lighter.label}", android.widget.Toast.LENGTH_LONG).show() }
    }

    private fun torch(on: Boolean) {
        val current = streamer ?: return
        current.setTorch(on)
        update { copy(torch = current.torch) }
        sendStatus()
    }

    private val cameraCallbacks = object : CameraStreamer.Callbacks {
        override fun onFormat(streamer: CameraStreamer, bt709: Boolean) {
            if (streamer !== this@StreamEngine.streamer) return
            val (width, height, fps) = quality ?: return
            format = JSONObject().put("type", "stream").put("width", width).put("height", height)
                .put("fps", fps).put("camera_id", lens?.id).put("bt709", bt709)
            announceFormat()
        }

        override fun onPicture(streamer: CameraStreamer, picture: ByteArray, key: Boolean) {
            val link = link
            if (streamer !== this@StreamEngine.streamer || link == null || !welcomed || format == null) return
            streamer.setBitrate(flow.bitrate)
            encoded++
            val decision = flow.onPicture(PcLink.now(), key)
            if (decision != FlowControl.Decision.SEND) skipped++
            when (decision) {
                FlowControl.Decision.SEND -> {
                    picture[0] = if (key) 1 else 0
                    picture[1] = streamer.turns(deviceDegrees).toByte()
                    bytes += picture.size
                    link.send(picture)
                }
                FlowControl.Decision.SKIP -> Unit
                FlowControl.Decision.SKIP_AND_ASK_KEY -> streamer.askKeyframe()
            }
        }

        override fun onError(streamer: CameraStreamer, message: String, refused: Boolean) {
            if (streamer !== this@StreamEngine.streamer) return
            if (refused) return lowerQuality(message)
            closeCamera()
            update { copy(problem = message, torch = false) }
        }
    }

    // --- Liaison ---

    private val reconnect = Runnable { connect() }

    private fun connect() {
        if (!running) return
        link?.close()
        welcomed = false
        update { copy(link = if (attempts == 0) Link.CONNECTING else Link.LOST) }
        // Une fois sur deux, l'adresse mémorisée : la recherche réseau peut être périmée ou bloquée
        val saved = PcFinder.Address(pc.host, pc.port)
        val address = if (attempts % 2 == 0) nearby ?: saved else saved
        link = PcLink(handler, pc, address, code, store.phoneId, lenses.toJson(), linkCallbacks)
        currentAddress = address
    }

    private var currentAddress: PcFinder.Address? = null

    private fun announceFormat() {
        val message = format ?: return
        if (!welcomed) return
        link?.send(message)
        flow.onNewStream()
    }

    private val linkCallbacks = object : PcLink.Callbacks {
        override fun onWelcome(link: PcLink, pcName: String, token: String?) {
            if (link !== this@StreamEngine.link) return
            attempts = 0
            welcomed = true
            code = null
            val address = currentAddress ?: PcFinder.Address(pc.host, pc.port)
            pc = pc.copy(name = pcName, host = address.host, port = address.port, token = token ?: pc.token)
            store.save(pc)
            flow = FlowControl(quality?.bitrate ?: 0).also { it.thermalShare = thermalShare }
            acks = 0
            lastAcks = 0
            update { copy(link = Link.CONNECTED, pcName = pcName) }
            announceFormat()
            sendStatus()
        }

        override fun onAck(link: PcLink, n: Long) {
            if (link !== this@StreamEngine.link) return
            acks = n
            lastAckAt = PcLink.now()
            flow.onAck(lastAckAt, n)
        }

        override fun onKeyframeAsked(link: PcLink) { streamer?.askKeyframe() }

        override fun onCameraAsked(link: PcLink, id: String) {
            lenses.find { it.id == id }?.let { change(it, null) }
        }

        override fun onTorchAsked(link: PcLink, on: Boolean) = torch(on)

        override fun onDenied(link: PcLink, reason: String) {
            if (link !== this@StreamEngine.link) return
            this@StreamEngine.link = null
            welcomed = false
            val problem = when (reason) {
                "code" -> "Ce code a déjà servi. Visez le nouveau code affiché sur le PC."
                "decoder" -> "Le PC ne peut pas lire la vidéo. Sous Linux, installez ffmpeg, puis relancez OpenCam."
                else -> "Ce PC ne reconnaît plus ce téléphone. Associez-le à nouveau."
            }
            update { copy(link = Link.REFUSED, sending = false, problem = problem) }
        }

        override fun onLost(link: PcLink) {
            if (link !== this@StreamEngine.link || !running) return
            this@StreamEngine.link = null
            welcomed = false
            attempts++
            update { copy(link = Link.LOST, sending = false) }
            handler.postDelayed(reconnect, (attempts * 500L).coerceAtMost(3_000))
        }
    }

    private fun sendStatus() {
        if (!welcomed) return
        val battery = context.getSystemService(BatteryManager::class.java)
            .getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY).coerceIn(0, 100)
        link?.send(JSONObject().put("type", "status").put("battery", battery).put("torch", state.torch))
    }

    private fun onThermal(status: Int) {
        thermalShare = when {
            Build.VERSION.SDK_INT < 29 || status < PowerManager.THERMAL_STATUS_SEVERE -> 1f
            status == PowerManager.THERMAL_STATUS_SEVERE -> 0.5f
            else -> 0.25f
        }
        flow.thermalShare = thermalShare
        update { copy(hot = thermalShare < 1f) }
    }

    private val tick = object : Runnable {
        override fun run() {
            val now = PcLink.now()
            update {
                copy(
                    sending = welcomed && acks > 0 && now - lastAckAt < 2_000,
                    fps = (acks - lastAcks).toInt(),
                    megabits = Math.round(bytes * 8 / 100_000f) / 10f,
                    delayMs = flow.delay(now),
                    slowNetwork = flow.slowedByNetwork,
                )
            }
            if (Log.isLoggable(TAG, Log.DEBUG)) {
                Log.d(TAG, "encodées $encoded, sautées $skipped, reçues ${acks - lastAcks}, retard ${flow.delay(now)} ms, débit ${flow.bitrate / 1000} kbit/s, angle $deviceDegrees")
            }
            lastAcks = acks
            bytes = 0
            encoded = 0
            skipped = 0
            if (++ticks % 2 == 0) sendStatus()
            handler.postDelayed(this, 1_000)
        }
    }

    private companion object { const val TAG = "OpenCam" }
}
