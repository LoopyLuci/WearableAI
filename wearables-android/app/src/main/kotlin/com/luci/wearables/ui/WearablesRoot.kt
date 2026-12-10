package com.luci.wearables.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AutoAwesome
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.MonitorHeart
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.ShowChart
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.outlined.Watch
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import com.luci.wearables.AppContainer
import com.luci.wearables.ui.screens.AssistScreen
import com.luci.wearables.ui.screens.BoardScreen
import com.luci.wearables.ui.screens.CalibrationScreen
import com.luci.wearables.ui.screens.DeviceScreen
import com.luci.wearables.ui.screens.LiveScreen
import com.luci.wearables.ui.screens.SettingsScreen

enum class Destination(val label: String, val icon: ImageVector) {
    Device("Device", Icons.Outlined.Watch),
    Live("Live", Icons.Outlined.ShowChart),
    Board("Board", Icons.Outlined.Key),
    Calibrate("Calibrate", Icons.Outlined.Tune),
    Assist("Assist", Icons.Outlined.AutoAwesome),
    Settings("Settings", Icons.Outlined.Settings),
}

class UiActions(
    val pairModelMistress: () -> Unit,
    val allowMobileAgents: () -> Unit,
    val openApp: (String) -> Unit,
    val shareCsv: () -> Unit,
)

@Composable
fun WearablesRoot(
    container: AppContainer,
    actions: UiActions,
    requested: Destination? = null,
    onRequestHandled: () -> Unit = {},
) {
    var current by rememberSaveable { mutableStateOf(Destination.Device) }
    LaunchedEffect(requested) {
        if (requested != null) {
            current = requested
            onRequestHandled()
        }
    }
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding()) {
            val wide = maxWidth >= 600.dp
            val content: @Composable () -> Unit = {
                AnimatedContent(current, transitionSpec = { fadeIn() togetherWith fadeOut() }, label = "screen") { screen ->
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
                        Box(Modifier.widthIn(max = 960.dp)) {
                            when (screen) {
                                Destination.Device -> DeviceScreen(container) { current = it }
                                Destination.Live -> LiveScreen(container, actions)
                                Destination.Board -> BoardScreen(container)
                                Destination.Calibrate -> CalibrationScreen(container) { current = Destination.Board }
                                Destination.Assist -> AssistScreen(container, actions)
                                Destination.Settings -> SettingsScreen(container, actions)
                            }
                        }
                    }
                }
            }
            if (wide) {
                Row(Modifier.fillMaxSize()) {
                    NavigationRail(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                        Spacer(Modifier.height(12.dp))
                        Icon(Icons.Outlined.MonitorHeart, contentDescription = "Wearables", tint = MaterialTheme.colorScheme.primary)
                        Spacer(Modifier.height(20.dp))
                        Destination.entries.forEach { destination ->
                            NavigationRailItem(
                                selected = current == destination,
                                onClick = { current = destination },
                                icon = { Icon(destination.icon, contentDescription = null) },
                                label = { Text(destination.label) },
                                modifier = Modifier.padding(vertical = 4.dp),
                            )
                        }
                    }
                    Box(Modifier.weight(1f)) { content() }
                }
            } else {
                Column(Modifier.fillMaxSize()) {
                    Box(Modifier.weight(1f)) { content() }
                    NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                        Destination.entries.forEach { destination ->
                            NavigationBarItem(
                                selected = current == destination,
                                onClick = { current = destination },
                                icon = { Icon(destination.icon, contentDescription = null) },
                                label = { Text(destination.label) },
                            )
                        }
                    }
                }
            }
        }
    }
}
