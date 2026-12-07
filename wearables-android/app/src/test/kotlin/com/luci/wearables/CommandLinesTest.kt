package com.luci.wearables

import com.luci.wearables.protocol.CommandLines
import com.luci.wearables.protocol.ConfirmMode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Test

class CommandLinesTest {
    @Test fun unauthenticatedLinesCarryNoKeyMaterial() {
        val line = CommandLines.build(3, "status")
        assertEquals("{\"v\":1,\"id\":3,\"op\":\"status\"}", line)
        assertFalse(line.contains("mac"))
    }

    @Test fun argsAreCompactAndValidated() {
        assertEquals("{\"enabled\":false,\"rate_hz\":50}", CommandLines.Args.setStream(false, 50))
        assertEquals("{\"mode\":\"face_down\"}", CommandLines.Args.confirmMode(ConfirmMode.FaceDown))
        assertThrows(IllegalArgumentException::class.java) { CommandLines.Args.setStream(true, 30) }
    }

    @Test fun idsStayInWireRange() {
        assertThrows(IllegalArgumentException::class.java) { CommandLines.build(0, "ping") }
        CommandLines.build(Int.MAX_VALUE, "ping")
    }

    @Test fun opNamesCannotInjectJson() {
        assertThrows(IllegalArgumentException::class.java) { CommandLines.build(1, "ping\",\"x\":\"1") }
    }
}
