package com.luci.wearables.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Hub
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Palette
import androidx.compose.material.icons.outlined.PrivacyTip
import androidx.compose.material.icons.outlined.Security
import androidx.compose.material.icons.outlined.Speed
import androidx.compose.material.icons.outlined.Usb
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.BuildConfig
import android.os.Build
import com.luci.wearables.fabric.FabricException
import com.luci.wearables.fabric.FabricInvite
import com.luci.wearables.fabric.FabricPairing
import com.luci.wearables.protocol.Hex
import com.luci.wearables.router.RouterId
import com.luci.wearables.settings.PerformanceProfile
import com.luci.wearables.settings.ThemeChoice
import com.luci.wearables.ui.UiActions
import com.luci.wearables.ui.components.ConfirmDialog
import com.luci.wearables.ui.components.KeyValue
import com.luci.wearables.ui.components.SectionCard
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun SettingsScreen(container: AppContainer, @Suppress("UNUSED_PARAMETER") actions: UiActions) {
    val settings by container.settings.state.collectAsStateWithLifecycle()
    val update = container.settings::update
    var confirmRotate by remember { mutableStateOf(false) }
    val hostFingerprint = remember(confirmRotate) {
        runCatching { Hex.encode(com.luci.wearables.protocol.PairingCrypto.publicKey(container.pairings.hostPrivateKey())).take(16) }.getOrDefault("—")
    }

    ScreenScaffold("Settings") {
        SectionCard("Connection", icon = Icons.Outlined.Usb) {
            ToggleRow("Connect automatically", "Open the board as soon as it's plugged in and allowed.", settings.autoConnect) { v -> update { it.copy(autoConnect = v) } }
            ToggleRow("Keep the screen on", "While Wearables is open and a board is connected.", settings.keepScreenOn) { v -> update { it.copy(keepScreenOn = v) } }
        }

        SectionCard("Performance", icon = Icons.Outlined.Speed, subtitle = "In use: ${settings.effectiveProfile.label} · ${settings.effectiveProfile.uiFps} fps · ${settings.effectiveProfile.retainedSamples} samples kept") {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = settings.profileChoice == null, onClick = { update { it.copy(profileChoice = null) } }, label = { Text("Auto") })
                PerformanceProfile.entries.forEach { profile ->
                    FilterChip(selected = settings.profileChoice == profile, onClick = { update { it.copy(profileChoice = profile) } }, label = { Text(profile.label) })
                }
            }
            Text("Auto picks Lite on low-memory devices such as Fire tablets. Lite redraws charts 5 times a second and keeps 30 s of samples.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text("Summary window: ${settings.summaryWindowSeconds} s", style = MaterialTheme.typography.bodyMedium)
            Slider(
                value = settings.summaryWindowSeconds.toFloat(),
                onValueChange = { v -> update { it.copy(summaryWindowSeconds = v.toInt()) } },
                valueRange = 2f..30f,
                steps = 13,
            )
        }

        SectionCard("Routers", icon = Icons.Outlined.Hub, subtitle = "Order and which apps Wearables may use") {
            settings.routerOrder.forEachIndexed { index, id ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${index + 1}.", modifier = Modifier.padding(end = 8.dp), style = MaterialTheme.typography.titleMedium)
                    Column(Modifier.weight(1f)) { Text(id.label, style = MaterialTheme.typography.bodyLarge) }
                    IconButton(onClick = { update { it.copy(routerOrder = it.routerOrder.move(index, -1)) } }, enabled = index > 0) {
                        Icon(Icons.Outlined.ArrowUpward, "Move up")
                    }
                    IconButton(onClick = { update { it.copy(routerOrder = it.routerOrder.move(index, 1)) } }, enabled = index < settings.routerOrder.lastIndex) {
                        Icon(Icons.Outlined.ArrowDownward, "Move down")
                    }
                    Switch(checked = settings.routerEnabled(id), onCheckedChange = { v ->
                        update { if (id == RouterId.ModelMistress) it.copy(modelMistressEnabled = v) else it.copy(mobileAgentsEnabled = v) }
                    })
                }
            }
            Text("The built-in rules on this tablet always answer if no app can.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }

        SectionCard("Privacy", icon = Icons.Outlined.PrivacyTip) {
            ToggleRow("Share raw samples", "Include the last 100 IMU samples with each request. Off: only a motion summary leaves Wearables.", settings.shareRawSamples) { v -> update { it.copy(shareRawSamples = v) } }
            ToggleRow("Forward impacts automatically", "When a sharp impact is detected, ask the first available router (at most every 30 s).", settings.autoForwardShocks) { v -> update { it.copy(autoForwardShocks = v) } }
        }

        FabricLinkCard(container, settings.fabricLinkEnabled) { v -> update { it.copy(fabricLinkEnabled = v) } }

        SectionCard("Appearance", icon = Icons.Outlined.Palette) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ThemeChoice.entries.forEach { choice ->
                    FilterChip(selected = settings.theme == choice, onClick = { update { it.copy(theme = choice) } }, label = { Text(choice.label) })
                }
            }
        }

        SectionCard("This tablet's identity", icon = Icons.Outlined.Security) {
            KeyValue("Host key", "$hostFingerprint…", mono = true)
            KeyValue("Stored pairings", container.pairings.pairings().size.toString())
            KeyValue("Key storage", "Android Keystore (AES-GCM)")
            OutlinedButton(onClick = { confirmRotate = true }) { Text("Create a new identity…") }
        }

        SectionCard("About", icon = Icons.Outlined.Info) {
            KeyValue("Wearables", "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
            KeyValue("Telemetry", "arp2040-jsonl v1")
            KeyValue("Commands", "v1 (X25519 + BLAKE2b)")
            KeyValue("Routers", "ModelMistress mm/1 · MobileAgents ma-gateway/1 (proposed)")
        }
    }

    if (confirmRotate) {
        ConfirmDialog(
            "Create a new identity?",
            "Every board must be paired with this tablet again. Pairings stored on boards stay until they restart or are reset.",
            "Create", { container.pairings.rotateIdentity(); container.session.forgetLocalPairing() }, { confirmRotate = false }, destructive = true,
        )
    }
}

@Composable
private fun FabricLinkCard(container: AppContainer, enabled: Boolean, onEnabled: (Boolean) -> Unit) {
    val scope = rememberCoroutineScope()
    val reportStatus by container.fabricReporter.status.collectAsStateWithLifecycle()
    var link by remember { mutableStateOf(container.fabric.link()) }
    var pasted by remember { mutableStateOf("") }
    var message by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    SectionCard("ComputeFabric link", icon = Icons.Outlined.Hub, subtitle = "Optional. Off by default. Only a motion summary is sent, never raw samples.") {
        ToggleRow("Report to ComputeFabric", "Every 5 s while a board is connected, send summarised motion to the paired node as the home's wearable device.", enabled, onEnabled)
        val current = link
        if (current == null) {
            OutlinedTextField(
                value = pasted, onValueChange = { pasted = it.take(2000) }, label = { Text("Pairing link (cfpair://�)") },
                singleLine = true, modifier = Modifier.fillMaxWidth(),
            )
            OutlinedButton(enabled = !busy && pasted.isNotBlank(), onClick = {
                busy = true
                message = null
                scope.launch {
                    message = try {
                        val invite = FabricInvite.fromPasted(pasted)
                        val paired = withContext(Dispatchers.IO) { FabricPairing(container.fabric, Build.MODEL.orEmpty().ifBlank { "Android" }).pair(invite) }
                        link = paired
                        pasted = ""
                        "Paired with ${paired.nodeName}."
                    } catch (e: FabricException) {
                        e.message
                    } catch (e: Exception) {
                        "Pairing failed: ${e.message}"
                    }
                    busy = false
                }
            }) { Text(if (busy) "Pairing�" else "Pair") }
        } else {
            KeyValue("Node", current.nodeName)
            KeyValue("Role", current.role)
            if (enabled) KeyValue("Reporting", reportStatus)
            OutlinedButton(onClick = { container.fabric.forgetLink(); link = null; onEnabled(false) }) { Text("Forget this node") }
        }
        message?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

@Composable
private fun ToggleRow(title: String, detail: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

private fun <T> List<T>.move(index: Int, by: Int): List<T> {
    val target = (index + by).coerceIn(0, lastIndex)
    if (target == index) return this
    return toMutableList().apply { add(target, removeAt(index)) }
}
