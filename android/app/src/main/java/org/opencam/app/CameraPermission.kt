package org.opencam.app

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings

/**
 * Demande l'accès à la caméra en écartant les apps en superposition (bulles, filtres
 * d'écran) : par sécurité, Android peut ignorer les touches quand l'une d'elles est affichée.
 */
class CameraPermission(private val activity: Activity, private val onResult: (granted: Boolean) -> Unit) {
    private var asking = false
    private var canAskAgain = true

    val granted get() =
        activity.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    fun ask() {
        if (granted) return onResult(true)
        if (asking) return
        asking = true
        hideOverlays(true)
        activity.requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST)
    }

    /** À relayer depuis `onRequestPermissionsResult`. */
    fun onRequestResult(requestCode: Int) {
        if (requestCode != REQUEST) return
        asking = false
        hideOverlays(false)
        canAskAgain = activity.shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)
        onResult(granted)
    }

    /** Redemande, ou ouvre les réglages si Android n'affiche plus la demande. */
    fun retry() {
        if (granted || canAskAgain) return ask()
        activity.startActivity(
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null)),
        )
    }

    val retryLabel get() = if (canAskAgain) "Réessayer" else "Ouvrir les réglages"

    private fun hideOverlays(hide: Boolean) {
        if (Build.VERSION.SDK_INT >= 31) activity.window.setHideOverlayWindows(hide)
    }

    private companion object { const val REQUEST = 1 }
}
