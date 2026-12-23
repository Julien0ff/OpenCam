package org.opencam.app

import android.annotation.SuppressLint
import android.content.Context
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.util.Log
import android.util.Range
import android.util.Size
import android.view.Surface
import org.json.JSONArray
import org.json.JSONObject

data class Quality(val width: Int, val height: Int, val fps: Int) {
    val label get() = (if (height == 2160) "4K" else "${height}p") + if (fps > 30) " · $fps i/s" else ""
    val key get() = "${height}@$fps"

    /** Débit visé, en bits par seconde. */
    val bitrate: Int
        get() {
            val base = if (height >= 2160) 45_000_000 else if (height >= 1080) 14_000_000 else 7_000_000
            return if (fps > 30) base / 2 * 3 else base
        }
}

data class Lens(
    val id: String,
    val name: String,
    val front: Boolean,
    val torch: Boolean,
    val sensorOrientation: Int,
    /** De la meilleure à la plus légère, limitées à ce que ce téléphone sait faire. */
    val qualities: List<Quality>,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("id", id).put("name", name).put("front", front).put("torch", torch)
        .put("width", qualities[0].width).put("height", qualities[0].height).put("fps", qualities[0].fps)
}

fun List<Lens>.toJson() = JSONArray(map { it.toJson() })

/** Encodeur H.264 matériel si possible. */
private fun encoderFor(q: Quality): String? {
    val list = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter {
        it.isEncoder && MediaFormat.MIMETYPE_VIDEO_AVC in it.supportedTypes &&
            it.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC).videoCapabilities
                ?.areSizeAndRateSupported(q.width, q.height, q.fps.toDouble()) == true
    }
    val hardware = list.filter { Build.VERSION.SDK_INT < 29 || it.isHardwareAccelerated }
    return (hardware.firstOrNull() ?: list.firstOrNull())?.name
}

fun listLenses(context: Context): List<Lens> {
    val manager = context.getSystemService(CameraManager::class.java)
    val encodable = mutableMapOf<Quality, Boolean>()
    val found = manager.cameraIdList.mapNotNull { id ->
        val c = runCatching { manager.getCameraCharacteristics(id) }.getOrNull() ?: return@mapNotNull null
        val sizes = c[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP] ?: return@mapNotNull null
        val rates = c[CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES].orEmpty()
        val available = sizes.getOutputSizes(MediaCodec::class.java).orEmpty().toSet()
        val qualities = listOf(
            Quality(3840, 2160, 60), Quality(3840, 2160, 30), Quality(1920, 1080, 60),
            Quality(1920, 1080, 30), Quality(1280, 720, 30),
        ).filter { q ->
            val size = Size(q.width, q.height)
            size in available &&
                (q.fps == 30 || (rates.any { it.lower == q.fps && it.upper == q.fps } &&
                    sizes.getOutputMinFrameDuration(MediaCodec::class.java, size) in 1..1_000_000_000L / q.fps)) &&
                encodable.getOrPut(q) { encoderFor(q) != null }
        }
        if (qualities.isEmpty()) return@mapNotNull null
        val front = c[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_FRONT
        val focal = c[CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS]?.minOrNull() ?: 0f
        val width = c[CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE]?.width ?: 1f
        focal / width to Lens(
            id, "", front, c[CameraCharacteristics.FLASH_INFO_AVAILABLE] == true,
            c[CameraCharacteristics.SENSOR_ORIENTATION] ?: 90, qualities,
        )
    }
    // La première de chaque côté est l'objectif principal, les autres se nomment par leur champ
    val mainBack = found.firstOrNull { !it.second.front }
    val mainFront = found.firstOrNull { it.second.front }
    return found.map { entry ->
        val (reach, lens) = entry
        lens.copy(
            name = when {
                entry === mainFront -> "Avant"
                entry === mainBack -> "Arrière"
                lens.front -> "Avant ${lens.id}"
                reach < mainBack!!.first * 0.8f -> "Grand-angle"
                reach > mainBack.first * 1.3f -> "Téléobjectif"
                else -> "Arrière ${lens.id}"
            },
        )
    }.sortedBy { it.front }
}

/**
 * Caméra vers encodeur H.264, avec aperçu. S'utilise depuis le fil de [handler], où
 * arrivent aussi les rappels.
 */
class CameraStreamer(
    private val context: Context,
    private val handler: Handler,
    private val lens: Lens,
    private val quality: Quality,
    private val preview: Surface,
    bitrate: Int,
    private val callbacks: Callbacks,
) {
    interface Callbacks {
        fun onFormat(streamer: CameraStreamer, bt709: Boolean)
        /** Image Annex B, paramètres compris pour une image clé. Les deux premiers octets sont libres. */
        fun onPicture(streamer: CameraStreamer, picture: ByteArray, key: Boolean)
        /** [refused] : cette qualité ne passe pas, une plus légère peut fonctionner. */
        fun onError(streamer: CameraStreamer, message: String, refused: Boolean)
    }

    private val codec: MediaCodec
    private val input: Surface
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var parameters = ByteArray(0)
    private var bitrate = bitrate
    private var closed = false

    /** La cadence la plus stable que cette caméra annonce pour la qualité voulue. */
    private val frameRates: Range<Int> = context.getSystemService(CameraManager::class.java)
        .getCameraCharacteristics(lens.id)[CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES].orEmpty()
        .filter { it.upper == quality.fps }.maxByOrNull { it.lower } ?: Range(quality.fps, quality.fps)

    var torch = false
        private set

    init {
        val name = encoderFor(quality) ?: error("Aucun encodeur vidéo")
        codec = MediaCodec.createByCodecName(name)
        try {
            codec.setCallback(EncoderCallback(), handler)
            // Le mode temps réel n'est pas accepté partout : on retire les options une à une
            val formats = listOf(format(lowLatency = true, high = true), format(false, true), format(false, false))
            val accepted = formats.any { format ->
                runCatching { codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE) }
                    .onFailure { codec.reset(); codec.setCallback(EncoderCallback(), handler) }
                    .isSuccess
            }
            check(accepted) { "L'encodeur vidéo refuse ${quality.label}" }
            input = codec.createInputSurface()
            codec.start()
        } catch (e: Exception) {
            codec.release()
            throw e
        }
    }

    private fun format(lowLatency: Boolean, high: Boolean) =
        MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, quality.width, quality.height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, quality.fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 4)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
            if (high) {
                setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
                setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
                setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
            } else {
                setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_VBR)
            }
            if (lowLatency) {
                setInteger(MediaFormat.KEY_LATENCY, 1)
                if (Build.VERSION.SDK_INT >= 29) setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            }
        }

    @SuppressLint("MissingPermission") // Vérifiée par CameraActivity avant d'arriver ici
    fun open() {
        try {
            context.getSystemService(CameraManager::class.java).openCamera(lens.id, DeviceCallback(), handler)
        } catch (e: Exception) {
            fail("Caméra indisponible", e)
        }
    }

    private fun fail(message: String, cause: Throwable? = null, refused: Boolean = false) {
        if (closed) return
        Log.e("OpenCam", message, cause)
        callbacks.onError(this, message, refused)
    }

    private inner class DeviceCallback : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            if (closed) return camera.close()
            device = camera
            try {
                startSession(camera)
            } catch (e: Exception) {
                fail("La caméra refuse ${quality.label}", e, refused = true)
            }
        }

        override fun onDisconnected(camera: CameraDevice) {
            camera.close()
            fail("Une autre app utilise la caméra")
        }

        override fun onError(camera: CameraDevice, error: Int) {
            camera.close()
            fail(
                if (error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE) "Une autre app utilise la caméra"
                else if (error == ERROR_CAMERA_DISABLED) "La caméra est désactivée sur ce téléphone"
                else "La caméra s'est arrêtée ($error)",
            )
        }
    }

    private fun startSession(camera: CameraDevice) {
        val state = object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(configured: CameraCaptureSession) {
                if (closed) return
                session = configured
                applyRequest()
            }

            override fun onConfigureFailed(session: CameraCaptureSession) =
                fail("La caméra refuse ${quality.label}", refused = true)
        }
        if (Build.VERSION.SDK_INT >= 28) {
            val outputs = listOf(OutputConfiguration(preview), OutputConfiguration(input))
            camera.createCaptureSession(
                SessionConfiguration(SessionConfiguration.SESSION_REGULAR, outputs, { handler.post(it) }, state),
            )
        } else {
            @Suppress("DEPRECATION")
            camera.createCaptureSession(listOf(preview, input), state, handler)
        }
    }

    private fun applyRequest() {
        val camera = device ?: return
        val active = session ?: return
        try {
            val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                addTarget(preview)
                addTarget(input)
                set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, frameRates)
                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO)
                set(
                    CaptureRequest.FLASH_MODE,
                    if (torch) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF,
                )
            }
            active.setRepeatingRequest(request.build(), null, handler)
        } catch (e: Exception) {
            fail("La caméra s'est arrêtée", e)
        }
    }

    fun setTorch(on: Boolean) {
        val wanted = on && lens.torch
        if (wanted == torch) return
        torch = wanted
        applyRequest()
    }

    fun askKeyframe() = parameter(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)

    fun setBitrate(value: Int) {
        // Les petites variations ne valent pas une reconfiguration
        if (kotlin.math.abs(value - bitrate) < bitrate / 20) return
        bitrate = value
        parameter(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, value)
    }

    private fun parameter(key: String, value: Int) {
        if (!closed) runCatching { codec.setParameters(Bundle().apply { putInt(key, value) }) }
    }

    /** Quarts de tour horaires qui redressent l'image, téléphone tenu à [deviceDegrees]. */
    fun turns(deviceDegrees: Int): Int {
        val sign = if (lens.front) -1 else 1
        return Math.floorMod(lens.sensorOrientation + sign * deviceDegrees, 360) / 90
    }

    fun close() {
        if (closed) return
        closed = true
        runCatching { session?.close() }
        runCatching { device?.close() }
        runCatching { codec.stop() }
        codec.release()
        input.release()
    }

    private inner class EncoderCallback : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) = Unit

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {
            if (closed) return
            parameters = listOf("csd-0", "csd-1").mapNotNull { format.getByteBuffer(it) }
                .fold(ByteArray(0)) { all, part -> all + ByteArray(part.remaining()).also(part::get) }
            val standard = if (format.containsKey(MediaFormat.KEY_COLOR_STANDARD))
                format.getInteger(MediaFormat.KEY_COLOR_STANDARD) else 0
            callbacks.onFormat(this@CameraStreamer, standard == MediaFormat.COLOR_STANDARD_BT709)
        }

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (closed) return
            try {
                val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                val buffer = codec.getOutputBuffer(index)
                if (!config && buffer != null && info.size > 0) {
                    val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                    // Certains encodeurs joignent déjà les paramètres (type 7) aux images clés
                    val joined = info.size > 4 && buffer.get(info.offset + 4).toInt() and 31 == 7
                    val head = if (key && !joined) parameters else ByteArray(0)
                    val picture = ByteArray(2 + head.size + info.size)
                    head.copyInto(picture, 2)
                    buffer.position(info.offset)
                    buffer.get(picture, 2 + head.size, info.size)
                    callbacks.onPicture(this@CameraStreamer, picture, key)
                }
                codec.releaseOutputBuffer(index, false)
            } catch (e: IllegalStateException) {
                fail("L'encodeur vidéo s'est arrêté", e)
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) = fail("L'encodeur vidéo s'est arrêté", e)
    }
}
