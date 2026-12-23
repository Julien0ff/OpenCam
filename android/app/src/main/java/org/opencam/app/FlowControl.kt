package org.opencam.app

/**
 * Décide quelles images envoyer et à quel débit, d'après les accusés de réception du PC.
 *
 * Quand le réseau ralentit, mieux vaut sauter des images que les envoyer en retard.
 * Après un saut, seule une image clé permet au PC de reprendre.
 */
class FlowControl(var fullBitrate: Int) {
    enum class Decision { SEND, SKIP, SKIP_AND_ASK_KEY }

    private val inFlight = ArrayDeque<Long>()
    private var acked = 0L
    private var waitingForKey = true
    private var askedKeyAt = Long.MIN_VALUE / 2
    private var lastTrouble = Long.MIN_VALUE / 2
    private var lastRaise = 0L

    /** Part du débit complet autorisée par la température du téléphone. */
    var thermalShare = 1f

    private var networkShare = 1f

    val bitrate: Int get() = (fullBitrate * minOf(networkShare, thermalShare)).toInt()
    val slowedByNetwork get() = networkShare < 0.75f

    /** L'encodeur a redémarré : le PC attend une nouvelle image clé. */
    fun onNewStream() {
        waitingForKey = true
    }

    /** Retard estimé : âge de la plus ancienne image sans accusé. */
    fun delay(now: Long) = inFlight.firstOrNull()?.let { now - it } ?: 0

    fun onPicture(now: Long, key: Boolean): Decision {
        val late = delay(now)
        if (late > MAX_DELAY_MS) {
            if (now - lastTrouble > BACKOFF_MS) {
                networkShare = (networkShare * 0.7f).coerceAtLeast(MIN_SHARE)
                lastTrouble = now
            }
            waitingForKey = true
            return Decision.SKIP
        }
        if (waitingForKey && !key) {
            // Le réseau s'est dégagé : une image clé, sans la redemander à chaque image
            if (inFlight.size > 2 || now - askedKeyAt < KEY_RETRY_MS) return Decision.SKIP
            askedKeyAt = now
            return Decision.SKIP_AND_ASK_KEY
        }
        waitingForKey = false
        inFlight.addLast(now)
        return Decision.SEND
    }

    /** `n` : nombre total d'images prises en charge par le PC. */
    fun onAck(now: Long, n: Long) {
        while (acked < n && inFlight.isNotEmpty()) {
            inFlight.removeFirst()
            acked++
        }
        if (networkShare < 1f && now - lastTrouble > CALM_MS && now - lastRaise > RAISE_MS) {
            networkShare = (networkShare * 1.15f).coerceAtMost(1f)
            lastRaise = now
        }
    }

    private companion object {
        const val MAX_DELAY_MS = 300L
        const val BACKOFF_MS = 1_000L
        const val CALM_MS = 4_000L
        const val RAISE_MS = 2_000L
        const val KEY_RETRY_MS = 500L
        const val MIN_SHARE = 0.12f
    }
}
