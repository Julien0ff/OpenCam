package org.opencam.app

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.util.Size
import android.view.Gravity
import android.view.OrientationEventListener
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView

/** Caméra en plein écran, envoyée au PC. */
class CameraActivity : Activity(), SurfaceHolder.Callback {
    private val permission: CameraPermission = CameraPermission(this) { granted -> if (granted) begin() else showRefused() }
    private var engine: StreamEngine? = null
    private lateinit var finder: PcFinder
    private lateinit var pc: Pc
    private var code: String? = null
    private lateinit var tilt: OrientationEventListener

    private lateinit var surface: SurfaceView
    private lateinit var title: TextView
    private lateinit var details: TextView
    private lateinit var problem: TextView
    private lateinit var action: TextView
    private lateinit var lensButton: TextView
    private lateinit var qualityButton: TextView
    private lateinit var torchButton: TextView
    private var started = false
    private var surfaceReady = false
    private var state = StreamState()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!readIntent(intent)) return finish()
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        drawBehindSystemBars()
        buildScreen()

        finder = PcFinder(this) { engine?.onAddress(finder.addressOf(pc)) }
        tilt = object : OrientationEventListener(this) {
            override fun onOrientationChanged(degrees: Int) {
                // Posé à plat, le téléphone garde la dernière orientation
                if (degrees == ORIENTATION_UNKNOWN) return
                val current = engine?.deviceDegrees ?: return
                val gap = Math.floorMod(degrees - current + 180, 360) - 180
                if (kotlin.math.abs(gap) > 60) engine?.deviceDegrees = (degrees + 45) / 90 * 90 % 360
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        engine?.release()
        engine = null
        if (readIntent(intent)) { if (started) resume() } else finish()
    }

    private fun readIntent(intent: Intent): Boolean {
        val store = PcStore(this)
        val link = intent.getStringExtra(EXTRA_LINK)?.let(PairingLink::parse)
        pc = link?.pc ?: intent.getStringExtra(EXTRA_PC)?.let(store::find) ?: return false
        code = link?.code
        return true
    }

    override fun onStart() {
        super.onStart()
        started = true
        finder.start()
        if (tilt.canDetectOrientation()) tilt.enable()
        resume()
    }

    private fun resume() = if (permission.granted) begin() else permission.ask()

    override fun onStop() {
        super.onStop()
        started = false
        tilt.disable()
        finder.stop()
        engine?.stop()
    }

    override fun onDestroy() {
        super.onDestroy()
        engine?.release()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, results: IntArray) =
        permission.onRequestResult(requestCode)

    private fun begin() {
        if (!started) return
        val current = engine ?: StreamEngine(this, pc, code, ::show).also {
            engine = it
            it.deviceDegrees = displayDegrees()
        }
        current.start()
        if (surfaceReady) current.setPreview(surface.holder.surface)
    }

    @Suppress("DEPRECATION")
    private fun displayDegrees() = when (windowManager.defaultDisplay.rotation) {
        Surface.ROTATION_90 -> 270
        Surface.ROTATION_180 -> 180
        Surface.ROTATION_270 -> 90
        else -> 0
    }

    // --- Aperçu ---

    override fun surfaceCreated(holder: SurfaceHolder) = Unit

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (surfaceReady || width != PREVIEW.width || height != PREVIEW.height) return
        surfaceReady = true
        engine?.setPreview(holder.surface)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        surfaceReady = false
        engine?.setPreview(null)
    }

    // --- Écran ---

    private fun buildScreen() {
        surface = SurfaceView(this)
        surface.holder.setFixedSize(PREVIEW.width, PREVIEW.height)
        surface.holder.addCallback(this)

        title = label(pc.name, 17f, medium = true)
        title.compoundDrawablePadding = dp(8)
        details = label("", 14f)
        val status = column(title, details).apply {
            setPadding(dp(14), dp(10), dp(14), dp(10))
            background = pressable(SHADE)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }

        problem = label("", 16f).apply { gravity = Gravity.CENTER }
        action = button("", main = true) { }
        val alert = column(problem, action).apply {
            setPadding(dp(20), dp(20), dp(20), dp(20))
            background = pressable(getColor(R.color.panel))
            (action.layoutParams as LinearLayout.LayoutParams).apply {
                topMargin = dp(16)
                gravity = Gravity.CENTER_HORIZONTAL
            }
            tag = "alert"
            visibility = View.GONE
        }

        lensButton = button("Caméra", onClick = ::chooseLens)
        qualityButton = button("Qualité", onClick = ::chooseQuality)
        torchButton = button("Torche") { engine?.setTorch(!state.torch) }
        val stop = button("Arrêter") { finish() }
        val bar = LinearLayout(this).apply {
            gravity = Gravity.CENTER
            listOf(lensButton, qualityButton, torchButton, stop).forEachIndexed { i, view ->
                view.setPadding(dp(12), dp(8), dp(12), dp(8))
                addView(view, LinearLayout.LayoutParams(-2, -2).apply { if (i > 0) leftMargin = dp(8) })
            }
        }

        val overlay = FrameLayout(this).apply {
            padForSystemBars(dp(12))
            addView(status, FrameLayout.LayoutParams(-2, -2, Gravity.TOP or Gravity.START))
            addView(alert, FrameLayout.LayoutParams(minOf(dp(360), resources.displayMetrics.widthPixels - dp(48)), -2, Gravity.CENTER))
            addView(bar, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
        }
        setContentView(PreviewFrame(this, surface).apply { addView(overlay) })
        show(StreamState(pcName = pc.name))
    }

    private fun show(new: StreamState) {
        state = new
        title.text = when {
            new.link == Link.REFUSED -> "Non connecté à ${new.pcName}"
            new.link == Link.LOST -> "${new.pcName} est injoignable, nouvel essai…"
            new.link == Link.CONNECTING -> "Connexion à ${new.pcName}…"
            new.sending -> "Envoi vers ${new.pcName}"
            else -> "Connecté à ${new.pcName}, pas encore d'image"
        }
        title.setCompoundDrawablesRelative(if (new.sending) liveDot() else null, null, null, null)
        val notes = listOfNotNull(
            if (new.sending) "${new.fps} i/s · ${"%.1f".format(new.megabits)} Mbit/s" else null,
            "Liaison lente, qualité réduite".takeIf { new.slowNetwork && new.sending },
            "Téléphone chaud, qualité réduite".takeIf { new.hot },
        )
        details.text = notes.joinToString("\n")
        details.visibility = if (notes.isEmpty()) View.GONE else View.VISIBLE

        lensButton.text = new.lens?.name ?: "Caméra"
        qualityButton.text = new.quality?.label ?: "Qualité"
        torchButton.text = if (new.torch) "Torche allumée" else "Torche"
        torchButton.visibility = if (new.lens?.torch == true) View.VISIBLE else View.GONE

        if (new.link == Link.REFUSED) {
            alert(new.problem.orEmpty(), "Viser le code") {
                startActivity(Intent(this, ScanActivity::class.java))
                finish()
            }
        } else if (new.problem != null) {
            alert(new.problem, "Réessayer") { engine?.retryCamera() }
        } else {
            alert(null, "") { }
        }
    }

    private fun showRefused(): Unit = alert(
        "OpenCam a besoin de la caméra pour filmer. Si rien ne s'affiche, une app en superposition peut bloquer la demande.",
        permission.retryLabel,
    ) { permission.retry() }

    private fun alert(text: String?, actionText: String, onAction: () -> Unit) {
        (problem.parent as View).visibility = if (text == null) View.GONE else View.VISIBLE
        problem.text = text
        action.text = actionText
        action.setOnClickListener { onAction() }
    }

    private fun chooseLens(anchor: View) = PopupMenu(this, anchor).apply {
        engine?.lenses?.forEach { lens ->
            menu.add(0, 0, 0, lens.name).apply { isCheckable = true; isChecked = lens == state.lens }
                .setOnMenuItemClickListener { engine?.choose(newLens = lens); true }
        }
    }.show()

    private fun chooseQuality(anchor: View) = PopupMenu(this, anchor).apply {
        state.lens?.qualities?.forEach { quality ->
            menu.add(0, 0, 0, quality.label).apply { isCheckable = true; isChecked = quality == state.quality }
                .setOnMenuItemClickListener { engine?.choose(newQuality = quality); true }
        }
    }.show()

    companion object {
        private const val EXTRA_PC = "pc"
        private const val EXTRA_LINK = "link"
        private const val SHADE = 0xB31B1C1E.toInt()
        private val PREVIEW = Size(1280, 720)

        fun connection(context: Context, pc: Pc): Intent =
            Intent(context, CameraActivity::class.java).putExtra(EXTRA_PC, pc.fingerprint)

        /** [link] : texte du QR code, déjà validé. */
        fun pairing(context: Context, link: String): Intent =
            Intent(context, CameraActivity::class.java).putExtra(EXTRA_LINK, link)
    }
}
