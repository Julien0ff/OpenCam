package org.opencam.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.opencam.app.FlowControl.Decision.SEND
import org.opencam.app.FlowControl.Decision.SKIP
import org.opencam.app.FlowControl.Decision.SKIP_AND_ASK_KEY

class LogicTest {
    private val key = "A".repeat(43)

    @Test
    fun `le QR code du PC est compris`() {
        val link = PairingLink.parse("https://192.168.1.29:8766/#k=$key&c=a-_b&n=PC%20d%27%C3%A9t%C3%A9")!!
        assertEquals(Pc(key, "PC d'été", "192.168.1.29", 8766), link.pc)
        assertEquals("a-_b", link.code)
        assertEquals(link, PairingLink.parse("opencam://pair#a=192.168.1.29:8766&k=$key&c=a-_b&n=PC%20d%27%C3%A9t%C3%A9"))
    }

    @Test
    fun `les autres QR codes sont ignorés`() {
        listOf(
            "", "bonjour", "https://exemple.fr", "https://1.2.3.4:8766/",
            "https://1.2.3.4:8766/#k=court&c=x", "https://1.2.3.4:99999/#k=$key&c=x",
            "http://1.2.3.4:8766/#k=$key&c=x", "https://a@b:1/#k=$key&c=x", "https://1.2.3.4:1/#k=$key&c=%ZZ",
        ).forEach { assertNull(it, PairingLink.parse(it)) }
    }

    @Test
    fun `un bon réseau laisse tout passer`() {
        val flow = FlowControl(1000)
        assertEquals(SEND, flow.onPicture(0, true))
        for (i in 1..100L) {
            flow.onAck(i * 33 - 10, i)
            assertEquals(SEND, flow.onPicture(i * 33, false))
        }
        assertEquals(1000, flow.bitrate)
    }

    @Test
    fun `un réseau bloqué saute des images puis reprend par une image clé`() {
        val flow = FlowControl(1000)
        flow.onPicture(0, true)
        var sent = 1L
        var time = 0L
        while (flow.onPicture(time + 33, false) == SEND) { time += 33; sent++ }
        assertTrue("trop d'images en attente : $sent", sent <= 11)
        assertEquals(700, flow.bitrate)
        assertTrue(flow.slowedByNetwork)

        flow.onAck(1000, sent)
        assertEquals(SKIP_AND_ASK_KEY, flow.onPicture(1001, false))
        assertEquals(SKIP, flow.onPicture(1034, false))
        assertEquals(SEND, flow.onPicture(1067, true))
        assertEquals(SEND, flow.onPicture(1100, false))

        // Le débit remonte une fois le calme revenu
        var n = sent
        for (t in 1200..30_000L step 33) { flow.onAck(t, ++n); flow.onPicture(t, false) }
        assertEquals(1000, flow.bitrate)
    }

    @Test
    fun `la chaleur limite le débit`() {
        val flow = FlowControl(1000)
        flow.thermalShare = 0.5f
        assertEquals(500, flow.bitrate)
    }
}
