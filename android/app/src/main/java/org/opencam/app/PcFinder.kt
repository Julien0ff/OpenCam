package org.opencam.app

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Handler
import android.os.Looper
import android.util.Log

/** Cherche les PC OpenCam du réseau local. Tout se passe sur le fil principal. */
@Suppress("DEPRECATION") // resolveService reste le seul moyen avant Android 14
class PcFinder(context: Context, private val onChange: () -> Unit) {
    data class Address(val host: String, val port: Int)

    private val nsd = context.getSystemService(NsdManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private val found = mutableMapOf<String, Pair<String, Address>>() // nom du service -> (id, adresse)
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private var listener: NsdManager.DiscoveryListener? = null

    fun addressOf(pc: Pc): Address? = found.values.find { it.first == pc.shortId }?.second

    fun start() {
        if (listener != null) return
        val created = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(service: NsdServiceInfo) = post(this) {
                waiting.addLast(service)
                resolveNext()
            }

            override fun onServiceLost(service: NsdServiceInfo) = post(this) {
                if (found.remove(service.serviceName) != null) onChange()
            }

            override fun onStartDiscoveryFailed(type: String, error: Int) = post(this) {
                Log.w(TAG, "Recherche impossible : $error")
                listener = null
            }

            override fun onDiscoveryStarted(type: String) = Unit
            override fun onDiscoveryStopped(type: String) = Unit
            override fun onStopDiscoveryFailed(type: String, error: Int) = Unit
        }
        listener = created
        runCatching { nsd.discoverServices("_opencam._tcp", NsdManager.PROTOCOL_DNS_SD, created) }
            .onFailure { listener = null }
    }

    fun stop() {
        listener?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        listener = null
        waiting.clear()
        found.clear()
    }

    private fun post(from: NsdManager.DiscoveryListener, action: () -> Unit) {
        main.post { if (listener === from) action() }
    }

    /** Android ne sait traiter qu'une résolution à la fois. */
    private fun resolveNext() {
        if (resolving) return
        val service = waiting.removeFirstOrNull() ?: return
        resolving = true
        nsd.resolveService(service, object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) = done {
                val id = info.attributes["id"]?.toString(Charsets.UTF_8)
                val host = info.host?.hostAddress
                if (id != null && host != null && listener != null) {
                    found[info.serviceName] = id to Address(host, info.port)
                    onChange()
                }
            }

            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done {
                Log.w(TAG, "PC non résolu : $error")
            }

            private fun done(action: () -> Unit) {
                main.post {
                    resolving = false
                    action()
                    resolveNext()
                }
            }
        })
    }

    private companion object { const val TAG = "OpenCam" }
}
