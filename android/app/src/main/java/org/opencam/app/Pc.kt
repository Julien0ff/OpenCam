package org.opencam.app

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.net.URLDecoder

/** Un PC connu. L'empreinte de sa clé l'identifie, son adresse peut changer. */
data class Pc(
    val fingerprint: String,
    val name: String,
    val host: String,
    val port: Int,
    /** Preuve d'association donnée par le PC, vide avant la première connexion. */
    val token: String = "",
) {
    /** Identifiant court annoncé par le PC sur le réseau local. */
    val shortId get() = fingerprint.take(16)

    fun toJson(): JSONObject = JSONObject()
        .put("fingerprint", fingerprint).put("name", name)
        .put("host", host).put("port", port).put("token", token)

    companion object {
        fun fromJson(o: JSONObject) = Pc(
            o.getString("fingerprint"), o.getString("name"),
            o.getString("host"), o.getInt("port"), o.getString("token"),
        )
    }
}

/** Contenu du QR code affiché par le PC. */
data class PairingLink(val pc: Pc, val code: String) {
    companion object {
        private val ADDRESS = Regex("""([0-9A-Za-z.\-]+):(\d{1,5})""")

        /**
         * Accepte `https://hôte:port/#k=…&c=…&n=…` (QR code) et
         * `opencam://pair#a=hôte:port&k=…&c=…&n=…` (page web). `null` pour tout autre texte.
         */
        fun parse(text: String): PairingLink? {
            val fields = text.substringAfter('#', "").split('&').mapNotNull {
                val (key, value) = it.split('=', limit = 2).takeIf { p -> p.size == 2 } ?: return@mapNotNull null
                key to (runCatching { URLDecoder.decode(value.replace("+", "%2B"), "UTF-8") }.getOrNull() ?: return null)
            }.toMap()
            val address = when {
                text.startsWith("https://") -> text.removePrefix("https://").substringBefore('/').substringBefore('#')
                text.startsWith("opencam://pair") -> fields["a"].orEmpty()
                else -> return null
            }
            val (host, port) = ADDRESS.matchEntire(address)?.destructured ?: return null
            val portNumber = port.toInt().takeIf { it in 1..65535 } ?: return null
            val key = fields["k"]?.takeIf { it.length == 43 } ?: return null
            val code = fields["c"]?.takeIf { it.isNotEmpty() } ?: return null
            val name = fields["n"]?.take(60)?.ifBlank { null } ?: host
            return PairingLink(Pc(key, name, host, portNumber), code)
        }
    }
}

/** PC mémorisés, du plus récemment utilisé au plus ancien. */
class PcStore(context: Context) {
    private val prefs = context.getSharedPreferences("pcs", Context.MODE_PRIVATE)

    val all: List<Pc>
        get() = runCatching {
            val list = JSONArray(prefs.getString("list", "[]"))
            List(list.length()) { Pc.fromJson(list.getJSONObject(it)) }
        }.getOrDefault(emptyList())

    fun find(fingerprint: String) = all.find { it.fingerprint == fingerprint }

    /** Ajoute ou met à jour un PC et le place en tête. */
    fun save(pc: Pc) = write(listOf(pc) + all.filter { it.fingerprint != pc.fingerprint })

    fun forget(fingerprint: String) {
        write(all.filter { it.fingerprint != fingerprint })
        if (autoConnect == fingerprint) autoConnect = null
    }

    private fun write(list: List<Pc>) {
        prefs.edit().putString("list", JSONArray(list.map { it.toJson() }).toString()).apply()
    }

    /** PC rejoint dès l'ouverture de l'app, si l'utilisateur l'a demandé. */
    var autoConnect: String?
        get() = prefs.getString("auto", null)
        set(value) = prefs.edit().putString("auto", value).apply()

    /** Identifiant de ce téléphone, tiré au hasard à la première utilisation. */
    val phoneId: String
        get() = prefs.getString("phone", null)
            ?: java.util.UUID.randomUUID().toString().also { prefs.edit().putString("phone", it).apply() }

    var quality: String?
        get() = prefs.getString("quality", null)
        set(value) = prefs.edit().putString("quality", value).apply()

    var camera: String?
        get() = prefs.getString("camera", null)
        set(value) = prefs.edit().putString("camera", value).apply()
}
