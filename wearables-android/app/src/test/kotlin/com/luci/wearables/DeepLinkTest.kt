package com.luci.wearables

import com.luci.wearables.ui.DeepLink
import com.luci.wearables.ui.Destination
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DeepLinkTest {
    @Test
    fun everyScreenMaps() {
        val expected = mapOf(
            "device" to Destination.Device, "live" to Destination.Live, "board" to Destination.Board,
            "calibrate" to Destination.Calibrate, "assist" to Destination.Assist, "settings" to Destination.Settings,
        )
        for ((name, dest) in expected) assertEquals(dest, DeepLink.parse("wearableai://open/$name")?.destination)
    }

    @Test
    fun deviceIdIsParsedAndDecoded() {
        val link = DeepLink.parse("wearableai://open/live?device=board%201&x=2")
        assertEquals(Destination.Live, link?.destination)
        assertEquals("board 1", link?.deviceId)
        assertNull(DeepLink.parse("wearableai://open/live")?.deviceId)
        assertNull(DeepLink.parse("wearableai://open/live?device=")?.deviceId)
    }

    @Test
    fun unknownOrMissingScreenGoesHome() {
        assertEquals(Destination.Device, DeepLink.parse("wearableai://open/nonsense")?.destination)
        assertEquals(Destination.Device, DeepLink.parse("wearableai://open")?.destination)
        assertEquals(Destination.Device, DeepLink.parse("wearableai://open/")?.destination)
    }

    @Test
    fun caseAndTrailingSegmentsTolerated() {
        assertEquals(Destination.Board, DeepLink.parse("WearableAI://OPEN/Board/")?.destination)
    }

    @Test
    fun otherLinksAreIgnored() {
        assertNull(DeepLink.parse(null))
        assertNull(DeepLink.parse(""))
        assertNull(DeepLink.parse("https://open/live"))
        assertNull(DeepLink.parse("wearableai://other/live"))
        assertNull(DeepLink.parse("not a uri"))
    }
}
