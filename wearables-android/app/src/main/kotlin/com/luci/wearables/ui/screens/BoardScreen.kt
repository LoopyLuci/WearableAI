package com.luci.wearables.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.LockReset
import androidx.compose.material.icons.outlined.Security
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.protocol.CommandLines
import com.luci.wearables.protocol.ConfirmMode
import com.luci.wearables.service.LinkState
import com.luci.wearables.service.PairingUi
import com.luci.wearables.ui.components.Banner
import com.luci.wearables.ui.components.ConfirmDialog
import com.luci.wearables.ui.components.EmptyState
import com.luci.wearables.ui.components.KeyValue
import com.luci.wearables.ui.components.SectionCard
import com.luci.wearables.ui.components.StatusPill
import com.luci.wearables.ui.theme.LocalSignals

@Composable
fun BoardScreen(container: AppContainer) {
    val session = container.session
    val link by session.link.collectAsStateWithLifecycle()
    val caps by session.capabilities.collectAsStateWithLifecycle()
    val commands by session.commands.collectAsStateWithLifecycle()
    val pairing by session.pairing.collectAsStateWithLifecycle()
    val viaBluetooth by session.viaBluetooth.collectAsStateWithLifecycle()
    val signals = LocalSignals.current
    var confirm by remember { mutableStateOf<String?>(null) }

    ScreenScaffold("Board", "Pairing and settings on the board itself") {
        if (link !is LinkState.Connected) {
            SectionCard("Not connected") {
                EmptyState(Icons.Outlined.Key, "Connect the board first", "Pairing works over USB, or over Bluetooth after holding the board face down, in the same session that starts it.")
            }
            return@ScreenScaffold
        }
        if (caps?.commandsVersion == null) {
            SectionCard("Telemetry-only firmware") {
                Banner(
                    if (caps == null) "Waiting for the board to describe itself…" else "This firmware doesn't have the command channel. Flash 0.3.0 or newer from WearableAI Studio's Firmware tab.",
                    signals.warn, Icons.Outlined.WarningAmber,
                )
            }
            return@ScreenScaffold
        }
        val info = commands.info
        val status = commands.status

        SectionCard(
            "Pairing",
            icon = Icons.Outlined.Key,
            subtitle = "Lets this tablet change the board's settings",
            trailing = { StatusPill(if (commands.paired) "Paired" else "Not paired", if (commands.paired) signals.good else signals.idle) },
        ) {
            when (val p = pairing) {
                PairingUi.Working -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    CircularProgressIndicator(strokeWidth = 3.dp); Text("Talking to the board…")
                }
                is PairingUi.AwaitingConfirm -> PairingCode(p.code, p.confirm, p.holdMs, onConfirm = session::confirmPairing, onCancel = session::cancelPairing)
                is PairingUi.AwaitingReset -> {
                    Banner(
                        if (p.confirm == ConfirmMode.FaceDown) "Strict mode: hold the board flat and face down for ${p.holdMs / 1000} s to clear all pairings. Studio-style confirmation is refused."
                        else "Confirm to clear every pairing on the board and rotate its identity. Every host must pair again.",
                        signals.warn, Icons.Outlined.LockReset,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (p.confirm == ConfirmMode.Host) Button(onClick = { session.confirmReset() }) { Text("Clear all pairings") }
                        OutlinedButton(onClick = { session.cancelPairing() }) { Text("Cancel") }
                    }
                }
                is PairingUi.Done -> {
                    Banner(p.message, signals.good, Icons.Outlined.CheckCircle)
                    TextButton(onClick = session::dismissPairingMessage) { Text("OK") }
                }
                is PairingUi.Error -> {
                    Banner(p.message, signals.bad, Icons.Outlined.ErrorOutline)
                    TextButton(onClick = session::dismissPairingMessage) { Text("Dismiss") }
                }
                PairingUi.Idle -> if (commands.paired) {
                    Text("This tablet is paired. The board remembers pairings until it restarts (RAM only in firmware 0.3.0).", style = MaterialTheme.typography.bodyMedium)
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        OutlinedButton(onClick = { confirm = "unpair" }, enabled = !commands.busy) { Text("Unpair") }
                        TextButton(onClick = { confirm = "forget" }) { Text("Forget on this tablet") }
                    }
                } else {
                    Text(
                        if (viaBluetooth) "Over Bluetooth the board always asks for the face-down hold: hold it flat and face down for about two seconds to open pairing, tap Pair, check the code, then release it and hold it again after you confirm."
                        else if (info?.confirmMode == ConfirmMode.FaceDown) "Strict mode is on: after you confirm here, hold the board flat and face down."
                        else "You'll see a 6-digit code that this tablet checks against the board, then confirm here. No button presses on the board.",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    Button(onClick = { session.beginPairing() }, enabled = !commands.busy && info?.rng != "unavailable") { Text("Pair this tablet") }
                    if (info?.rng == "unavailable") Banner("The board's random number generator failed its check, so pairing is unavailable.", signals.bad, Icons.Outlined.ErrorOutline)
                    if ((info?.pairedHosts ?: 0) >= 4) Banner("The board already remembers 4 hosts. Clear its pairings below first.", signals.warn, Icons.Outlined.WarningAmber)
                }
            }
            commands.message?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }

        SectionCard("Streaming", icon = Icons.Outlined.Tune, subtitle = "Changes last until the board restarts") {
            val paired = commands.paired
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Send IMU samples", style = MaterialTheme.typography.bodyLarge)
                    Text("Currently ${if (status?.streaming == true) "on at ${status.rateHz} Hz" else "paused"}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Switch(
                    checked = status?.streaming == true,
                    enabled = paired && !commands.busy,
                    onCheckedChange = { on -> session.setStream(on, status?.rateHz?.takeIf { it in CommandLines.STREAM_RATES } ?: 20) },
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CommandLines.STREAM_RATES.forEach { rate ->
                    FilterChip(
                        selected = status?.rateHz == rate,
                        enabled = paired && !commands.busy,
                        onClick = { session.setStream(true, rate) },
                        label = { Text("$rate Hz") },
                    )
                }
            }
            if (!paired) Text("Pair first to change these.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }

        SectionCard("Security", icon = Icons.Outlined.Security) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Strict mode", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        "Also require holding the board face down to pair or reset. Stored on the board.",
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = info?.confirmMode == ConfirmMode.FaceDown,
                    enabled = commands.paired && !commands.busy && !viaBluetooth,
                    onCheckedChange = { on -> session.setConfirmMode(if (on) ConfirmMode.FaceDown else ConfirmMode.Host) },
                )
            }
            info?.let {
                KeyValue("Board identity", it.devicePub.take(16) + "…", mono = true)
                KeyValue("Hosts paired", "${it.pairedHosts} of 4")
                KeyValue("Pairing storage", it.pairingPersistence.uppercase())
                KeyValue("Radios", it.radios)
                status?.let { s -> KeyValue("Commands", "${s.commandsReceived} received, ${s.commandsRejected} rejected") }
            }
            OutlinedButton(onClick = { session.requestReset() }, enabled = !commands.busy && pairing == PairingUi.Idle && !viaBluetooth) { Text("Clear all pairings on the board…") }
            if (viaBluetooth) Text("Strict mode and clearing pairings only work over USB.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }

    when (confirm) {
        "unpair" -> ConfirmDialog("Unpair this tablet?", "The board forgets this tablet's key. You can pair again any time over USB.", "Unpair", { session.unpair() }, { confirm = null })
        "forget" -> ConfirmDialog(
            "Forget the key here?", "This tablet deletes its key for the board, but the board keeps its slot until it restarts or is reset.", "Forget",
            { session.forgetLocalPairing() }, { confirm = null }, destructive = true,
        )
    }
}

@Composable
private fun PairingCode(code: String, mode: ConfirmMode, holdMs: Long, onConfirm: () -> Unit, onCancel: () -> Unit) {
    Surface(color = MaterialTheme.colorScheme.primaryContainer, shape = MaterialTheme.shapes.large, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Comparison code", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onPrimaryContainer)
            Text(
                code.chunked(3).joinToString(" "),
                fontSize = 40.sp, fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onPrimaryContainer,
            )
            Text(
                "Checked: this matches the code the board computed." +
                    if (mode == ConfirmMode.FaceDown) " Strict mode: hold the board flat and face down for ${"%.1f".format(holdMs / 1000.0)} s, then confirm." else "",
                style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onPrimaryContainer,
            )
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button(onClick = onConfirm) { Text("Confirm pairing") }
        OutlinedButton(onClick = onCancel) { Text("Cancel") }
    }
}
