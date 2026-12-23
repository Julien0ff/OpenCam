package org.opencam.app

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ScrollView

/** PC connus : toucher un nom suffit pour s'y connecter. */
class HomeActivity : Activity() {
    private lateinit var store: PcStore
    private lateinit var finder: PcFinder
    private lateinit var list: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = PcStore(this)
        finder = PcFinder(this) { refresh() }
        drawBehindSystemBars()

        list = column()
        val root = column()
        root.setBackgroundColor(getColor(R.color.background))
        root.padForSystemBars(dp(20))
        root.addView(label("OpenCam", 24f, medium = true))
        root.addView(ScrollView(this).apply { addView(list) }, wide(dp(24), 0, 1f))
        root.addView(
            button("Ajouter un PC", main = true) { startActivity(Intent(this, ScanActivity::class.java)) },
            wide(dp(16)),
        )
        setContentView(root)

        if (savedInstanceState == null && !openLink(intent)) {
            store.autoConnect?.let(store::find)?.let(::connect)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openLink(intent)
    }

    override fun onStart() {
        super.onStart()
        finder.start()
        refresh()
    }

    override fun onStop() {
        super.onStop()
        finder.stop()
    }

    /** Lien venu de la page web. Un lien peut venir de n'importe où : on demande confirmation. */
    private fun openLink(intent: Intent): Boolean {
        val text = intent.takeIf { it.action == Intent.ACTION_VIEW }?.dataString ?: return false
        val link = PairingLink.parse(text) ?: return false
        AlertDialog.Builder(this)
            .setTitle("Associer ce téléphone à ${link.pc.name} ?")
            .setMessage("Ce PC (${link.pc.host}) recevra l'image de votre caméra. N'acceptez que si c'est le vôtre.")
            .setPositiveButton("Associer") { _, _ -> startActivity(CameraActivity.pairing(this, text)) }
            .setNegativeButton("Annuler", null)
            .show()
        return true
    }

    private fun connect(pc: Pc) = startActivity(CameraActivity.connection(this, pc))

    private fun refresh() {
        list.removeAllViews()
        val pcs = store.all
        if (pcs.isEmpty()) {
            list.addView(label("Aucun PC associé", 18f, medium = true))
            list.addView(
                label("Ouvrez OpenCam sur votre PC, puis touchez « Ajouter un PC » et visez le code affiché.", dim = true),
                wide(dp(8)),
            )
            return
        }
        pcs.forEach { list.addView(row(it), wide(dp(if (list.childCount == 0) 0 else 8))) }
    }

    private fun row(pc: Pc): View {
        val near = finder.addressOf(pc) != null
        val auto = store.autoConnect == pc.fingerprint
        val state = (if (near) "Disponible" else "Pas vu sur ce réseau") + if (auto) " · connexion automatique" else ""
        val texts = column(label(pc.name, 17f, medium = true), label(state, 14f, dim = !near))
        val more = button("⋮") { menu(it, pc) }.apply {
            contentDescription = "Options de ${pc.name}"
            background = pressable(0)
        }
        return LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(72)
            setPadding(dp(16), dp(8), dp(4), dp(8))
            background = pressable(getColor(R.color.panel))
            contentDescription = "Se connecter à ${pc.name}. $state"
            addView(texts, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            addView(more)
            setOnClickListener { connect(pc) }
        }
    }

    private fun menu(anchor: View, pc: Pc) = PopupMenu(this, anchor).apply {
        menu.add("Se connecter automatiquement").apply {
            isCheckable = true
            isChecked = store.autoConnect == pc.fingerprint
            setOnMenuItemClickListener {
                store.autoConnect = if (isChecked) null else pc.fingerprint
                refresh()
                true
            }
        }
        menu.add("Oublier").setOnMenuItemClickListener {
            store.forget(pc.fingerprint)
            refresh()
            true
        }
    }.show()
}
