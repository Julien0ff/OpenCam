package org.opencam.app

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer

/** Lecture du QR code affiché par le PC. */
class ScanActivity : Activity(), SurfaceHolder.Callback {
    private val permission: CameraPermission = CameraPermission(this) { granted -> if (granted) open() else showRefused() }
    private lateinit var surface: SurfaceView
    private lateinit var message: android.widget.TextView
    private lateinit var retry: android.widget.TextView
    private var thread: HandlerThread? = null
    private var device: CameraDevice? = null
    private var images: ImageReader? = null
    private var ready = false
    private var done = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        drawBehindSystemBars()
        surface = SurfaceView(this)
        surface.holder.setFixedSize(SIZE.width, SIZE.height)
        surface.holder.addCallback(this)
        message = label(HELP, 16f).apply { gravity = Gravity.CENTER }
        retry = button("Réessayer", main = true) { permission.retry() }.apply { visibility = View.GONE }

        val panel = column(message, retry).apply {
            setBackgroundColor(0xCC1B1C1E.toInt())
            setPadding(dp(16), dp(16), dp(16), dp(16))
            (retry.layoutParams as android.widget.LinearLayout.LayoutParams).topMargin = dp(12)
        }
        val overlay = FrameLayout(this).apply {
            padForSystemBars(dp(16))
            addView(panel, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
            addView(button("Annuler") { finish() }, FrameLayout.LayoutParams(-2, -2, Gravity.TOP or Gravity.START))
        }
        setContentView(PreviewFrame(this, surface).apply { addView(overlay) })
    }

    override fun onStart() {
        super.onStart()
        if (!permission.granted) permission.ask() else open()
    }

    override fun onStop() {
        super.onStop()
        close()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) =
        permission.onRequestResult(requestCode)

    private fun showRefused() {
        message.text = "OpenCam a besoin de la caméra pour lire le code et filmer."
        retry.text = permission.retryLabel
        retry.visibility = View.VISIBLE
    }

    override fun surfaceCreated(holder: SurfaceHolder) = Unit

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        ready = true
        open()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        ready = false
        close()
    }

    @SuppressLint("MissingPermission")
    private fun open() {
        if (!ready || thread != null || !permission.granted || isFinishing) return
        message.text = HELP
        retry.visibility = View.GONE
        val worker = HandlerThread("scan").apply { start() }
        thread = worker
        val handler = Handler(worker.looper)
        val manager = getSystemService(CameraManager::class.java)
        try {
            val id = manager.cameraIdList.minByOrNull {
                if (manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] ==
                    CameraCharacteristics.LENS_FACING_BACK) 0 else 1
            } ?: return fail("Aucune caméra")
            val reader = ImageReader.newInstance(SIZE.width, SIZE.height, ImageFormat.YUV_420_888, 2)
            images = reader
            reader.setOnImageAvailableListener({ read(it) }, handler)
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(camera: CameraDevice) {
                    if (thread !== worker) return camera.close()
                    device = camera
                    runCatching { start(camera, reader, handler) }.onFailure { fail("Caméra indisponible", it) }
                }

                override fun onDisconnected(camera: CameraDevice) = camera.close()
                override fun onError(camera: CameraDevice, error: Int) {
                    camera.close()
                    fail("Caméra indisponible ($error)")
                }
            }, Handler(mainLooper))
        } catch (e: Exception) {
            fail("Caméra indisponible", e)
        }
    }

    private fun fail(text: String, cause: Throwable? = null) {
        Log.e("OpenCam", text, cause)
        message.text = text
    }

    @Suppress("DEPRECATION")
    private fun start(camera: CameraDevice, reader: ImageReader, handler: Handler) {
        val targets = listOf(surface.holder.surface, reader.surface)
        camera.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                if (device !== camera) return
                val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                    targets.forEach(::addTarget)
                    set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                }
                runCatching { session.setRepeatingRequest(request.build(), null, handler) }
            }

            override fun onConfigureFailed(session: CameraCaptureSession) = fail("Caméra indisponible")
        }, Handler(mainLooper))
    }

    private val decoder = MultiFormatReader().apply {
        setHints(mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE)))
    }

    private fun read(reader: ImageReader) {
        val (luma, stride) = try {
            (reader.acquireLatestImage() ?: return).use {
                val plane = it.planes[0]
                ByteArray(plane.buffer.remaining()).also(plane.buffer::get) to plane.rowStride
            }
        } catch (_: IllegalStateException) {
            return // Lecteur fermé entre-temps par close()
        }
        // La dernière ligne peut être plus courte que les autres
        val height = minOf(SIZE.height, luma.size / stride)
        val source = PlanarYUVLuminanceSource(luma, stride, height, 0, 0, minOf(SIZE.width, stride), height, false)
        val text = try {
            decoder.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
        } catch (_: NotFoundException) {
            return
        } finally {
            decoder.reset()
        }
        val valid = PairingLink.parse(text) != null
        runOnUiThread {
            if (done || isFinishing) return@runOnUiThread
            if (!valid) {
                message.text = "Ce code ne vient pas d'OpenCam sur PC."
                return@runOnUiThread
            }
            done = true
            close()
            startActivity(CameraActivity.pairing(this, text))
            finish()
        }
    }

    private fun close() {
        device?.close()
        device = null
        thread?.quitSafely()
        thread = null
        images?.close()
        images = null
    }

    private companion object {
        val SIZE = android.util.Size(1280, 720)
        const val HELP = "Visez le code affiché par OpenCam sur votre PC"
    }
}

/** Montre l'aperçu en entier, sans l'étirer, au milieu de l'écran. */
class PreviewFrame(context: android.content.Context, private val preview: SurfaceView) : FrameLayout(context) {
    init {
        setBackgroundColor(0xFF000000.toInt())
        addView(preview, LayoutParams(-1, -1, Gravity.CENTER))
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val (w, h) = MeasureSpec.getSize(widthSpec) to MeasureSpec.getSize(heightSpec)
        val (long, short) = maxOf(w, h) to minOf(w, h)
        // Toutes les qualités proposées sont en 16:9
        val side = minOf(short, long * 9 / 16)
        val params = preview.layoutParams
        params.width = if (w > h) side * 16 / 9 else side
        params.height = if (w > h) side else side * 16 / 9
        super.onMeasure(widthSpec, heightSpec)
    }
}
