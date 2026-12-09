package com.luci.wearables.ui.screens

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Bluetooth
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Sensors
import androidx.compose.material.icons.outlined.Usb
import androidx.compose.material.icons.outlined.UsbOff
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.radio.BlePermissions
import com.luci.wearables.service.LinkState
import com.luci.wearables.ui.Destination
import com.luci.wearables.ui.components.Banner
import com.luci.wearables.ui.components.KeyValue
import com.luci.wearables.ui.components.SectionCard
import com.luci.wearables.ui.components.StatTile
import com.luci.wearables.ui.components.StatusPill
import com.luci.wearables.ui.theme.LocalSignals

@Composable
fun DeviceScreen(container: AppContainer, navigate: (Destination) -> Unit) {
    val session = container.session
    val link by session.link.collectAsStateWithLifecycle()
    val caps by session.capabilities.collectAsStateWithLifecycle()
    val telemetry by session.telemetry.collectAsStateWithLifecycle()
    val commands by session.commands.collectAsStateWithLifecycle()
    val events by session.events.collectAsStateWithLifecycle()
    val viaBluetooth by session.viaBluetooth.collectAsStateWithLifecycle()
    val bleBoards by session.bleBoards.collectAsStateWithLifecycle()
    val scanning by session.bleScanning.collectAsStateWithLifecycle()
    val bleMessage by session.bleMessage.collectAsStateWithLifecycle()
    val signals = LocalSignals.current
    val context = LocalContext.current
    val permissions = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { result ->
        if (result.isNotEmpty() && result.values.all { it }) session.scanBle() else session.reportBleMessage("Bluetooth access was refused, so the board can't be found. Allow it in Android's settings for Wearables.")
    }

    ScreenScaffold("Wearable", "Your ARP-2040 board over USB or Bluetooth") {
        // Hero: connection
        Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = MaterialTheme.shapes.extraLarge) {
            Column(Modifier.fillMaxWidth().padding(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        Modifier.size(56.dp).clip(CircleShape).background(linkColor(link).copy(alpha = 0.18f)),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (link is LinkState.Connecting) {
                            CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 3.dp)
                        } else {
                            Icon(
                                if (viaBluetooth) Icons.Outlined.Bluetooth else if (link is LinkState.NoUsbHost || link is LinkState.NoDevice) Icons.Outlined.UsbOff else Icons.Outlined.Usb,
                                null, tint = linkColor(link), modifier = Modifier.size(28.dp),
                            )
                        }
                    }
                    Spacer(Modifier.width(16.dp))
                    Column(Modifier.weight(1f)) {
                        Text(linkTitle(link), style = MaterialTheme.typography.titleLarge)
                        Text(linkDetail(link), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    StatusPill(if (link is LinkState.Connected) "%.1f Hz".format(telemetry.rateHz) else "Offline", linkColor(link))
                }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    when (link) {
                        is LinkState.Connected -> {
                            Button(onClick = { navigate(Destination.Live) }) { Text("View live data") }
                            OutlinedButton(onClick = { session.disconnect() }) { Text("Disconnect") }
                        }
                        is LinkState.NeedsPermission, is LinkState.PermissionDenied ->
                            Button(onClick = { session.requestPermission() }) { Text("Allow USB access") }
                        is LinkState.Ready, is LinkState.Failed -> Button(onClick = { session.connectBest() }) { Text("Connect") }
                        LinkState.NoDevice -> OutlinedButton(onClick = { session.refreshDevices() }) { Text("Check again") }
                        else -> Unit
                    }
                }
            }
        }

        if (session.hasBluetoothLe && !viaBluetooth) {
            SectionCard("Bluetooth", icon = Icons.Outlined.Bluetooth, subtitle = "Connect without a cable") {
                Text(
                    "The first Bluetooth connection is for pairing only: hold the board face down for about two seconds to open pairing, " +
                        "connect here, then pair on the Board screen. After that every Bluetooth message is authenticated and encrypted with the pairing key. " +
                        "The board shares one radio between Bluetooth and Wi-Fi, so it may take a few seconds to show up.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Button(
                        onClick = { if (BlePermissions.granted(context)) session.scanBle() else permissions.launch(BlePermissions.required()) },
                        enabled = !scanning && link !is LinkState.Connecting,
                    ) { Text(if (scanning) "Looking…" else "Look for boards") }
                    if (scanning) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                }
                bleBoards.forEach { board ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.weight(1f)) {
                            Text(board.name.ifBlank { "Wearable board" }, style = MaterialTheme.typography.bodyLarge)
                            Text("${board.address} · ${board.rssi} dBm", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        OutlinedButton(onClick = { session.connectBle(board.address, board.name) }, enabled = link !is LinkState.Connecting) { Text("Connect") }
                    }
                }
                if (!scanning && bleBoards.isEmpty() && bleMessage == null) {
                    Text("Nothing found yet. The board must have firmware 0.5.0 or later with its radio on.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                bleMessage?.let { Banner(it, signals.warn, Icons.Outlined.WarningAmber) }
            }
        }

        if (link == LinkState.NoDevice || link == LinkState.NoUsbHost) {
            SectionCard("How to connect", icon = Icons.Outlined.Info) {
                Text(
                    "1. Plug the board into a USB OTG adapter (or a powered USB-C hub) on this tablet.\n" +
                        "2. When Android asks, allow Wearables to use the Nano RP2040 Connect. Tick \"Always\" to skip this next time.\n" +
                        "3. Data starts streaming at once. No setup on the board is needed.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                if (link == LinkState.NoUsbHost) {
                    Banner("This device doesn't report USB host support, so the board can't be read here.", signals.bad, Icons.Outlined.WarningAmber)
                }
            }
        }

        if (link is LinkState.Connected) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
                StatTile("Rate", "%.1f Hz".format(telemetry.rateHz), Modifier.weight(1f))
                StatTile("Samples", "%,d".format(telemetry.total), Modifier.weight(1f))
                StatTile("Gaps", telemetry.gaps.toString(), Modifier.weight(1f), accent = if (telemetry.gaps > 0) signals.warn else signals.good)
                StatTile("Bad lines", telemetry.malformed.toString(), Modifier.weight(1f), accent = if (telemetry.malformed > 0) signals.warn else signals.good)
            }

            SectionCard("Right now", icon = Icons.Outlined.Sensors, subtitle = "Last ${container.settings.value.summaryWindowSeconds} s") {
                val summary = telemetry.summary
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
                    StatTile("Motion", summary.state.label, Modifier.weight(1f), accent = MaterialTheme.colorScheme.primary)
                    StatTile("Orientation", summary.orientation.label, Modifier.weight(1f))
                    StatTile("Peak", "%.2f g".format(summary.peakAccelG), Modifier.weight(1f))
                }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedButton(onClick = { navigate(Destination.Assist) }) {
                        Icon(Icons.Outlined.Bolt, null, Modifier.size(18.dp)); Spacer(Modifier.width(6.dp)); Text("Ask about this")
                    }
                }
            }

            SectionCard("Board", icon = Icons.Outlined.Info) {
                val c = caps
                if (c == null) {
                    Text("Waiting for the board's capabilities record…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    KeyValue("Device", c.device)
                    commands.info?.let { KeyValue("Firmware", it.firmware) }
                    KeyValue("IMU", if (c.imuAvailable) "LSM6DSOX ready" else "Not available")
                    KeyValue("Sample rate", "${c.sampleRateHz} Hz (sensor ${c.sensorRateHz} Hz)")
                    KeyValue("Commands", c.commandsVersion?.let { "v$it" } ?: "Telemetry only (update the firmware for pairing)")
                    KeyValue("Pairing", if (commands.paired) "Paired with this tablet" else if (c.commandsVersion != null) "Not paired" else "—")
                    KeyValue("Radios", commands.info?.radios?.replaceFirstChar { it.uppercase() } ?: "Disabled")
                    c.initError?.let { KeyValue("Init error", it.toString()) }
                    if (c.commandsVersion != null && !commands.paired) {
                        OutlinedButton(onClick = { navigate(Destination.Board) }) { Text("Pair this tablet") }
                    }
                }
            }
        }

        SectionCard("Activity", icon = Icons.Outlined.History) {
            if (events.isEmpty()) {
                Text("Nothing yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                events.take(12).forEach { event ->
                    Row(verticalAlignment = Alignment.Top, modifier = Modifier.padding(vertical = 2.dp)) {
                        Box(
                            Modifier.padding(top = 6.dp).size(8.dp).clip(CircleShape)
                                .background(if (event.warning) signals.warn else MaterialTheme.colorScheme.primary),
                        )
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f)) {
                            Text(event.title, style = MaterialTheme.typography.bodyMedium)
                            if (event.detail.isNotBlank()) {
                                Text(event.detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                        Text(timeOf(event.atMs), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}

private fun linkDetail(link: LinkState): String = when (link) {
    is LinkState.Connected -> link.label
    is LinkState.Connecting -> "Opening ${link.label}"
    is LinkState.Ready -> "${link.label} is plugged in"
    is LinkState.NeedsPermission -> "Allow Wearables to use ${link.label}"
    is LinkState.PermissionDenied -> "Android blocked access to ${link.label}"
    is LinkState.Failed -> link.message
    LinkState.NoDevice -> "Plug the board in through a USB OTG adapter"
    LinkState.NoUsbHost -> "This device can't host USB accessories"
}
