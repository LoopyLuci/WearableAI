package com.luci.wearables.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import com.luci.wearables.router.Availability
import com.luci.wearables.service.LinkState
import com.luci.wearables.ui.theme.LocalSignals
import java.text.DateFormat
import java.util.Date

@Composable
fun ScreenScaffold(title: String, subtitle: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column {
            Text(title, style = MaterialTheme.typography.headlineSmall)
            if (subtitle != null) {
                Text(subtitle, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        content()
    }
}

@Composable
fun linkColor(link: LinkState): Color {
    val s = LocalSignals.current
    return when (link) {
        is LinkState.Connected -> s.good
        is LinkState.Connecting, is LinkState.Ready, is LinkState.NeedsPermission -> s.warn
        is LinkState.Failed, is LinkState.PermissionDenied, LinkState.NoUsbHost -> s.bad
        LinkState.NoDevice -> s.idle
    }
}

fun linkTitle(link: LinkState): String = when (link) {
    is LinkState.Connected -> "Connected"
    is LinkState.Connecting -> "Connecting…"
    is LinkState.Ready -> "Ready to connect"
    is LinkState.NeedsPermission -> "USB access needed"
    is LinkState.PermissionDenied -> "USB access denied"
    is LinkState.Failed -> "Couldn't connect"
    LinkState.NoDevice -> "No board plugged in"
    LinkState.NoUsbHost -> "USB host not supported"
}

@Composable
fun availabilityColor(availability: Availability?): Color {
    val s = LocalSignals.current
    return when (availability) {
        Availability.Ready -> s.good
        Availability.NeedsPairing, Availability.Unreachable -> s.warn
        Availability.SignerMismatch -> s.bad
        Availability.NotInstalled, Availability.NoApi, null -> s.idle
    }
}

fun availabilityLabel(availability: Availability?): String = when (availability) {
    Availability.Ready -> "Ready"
    Availability.NeedsPairing -> "Needs pairing"
    Availability.Unreachable -> "Not running"
    Availability.SignerMismatch -> "Blocked"
    Availability.NotInstalled -> "Not installed"
    Availability.NoApi -> "No API yet"
    null -> "Checking…"
}

fun timeOf(ms: Long): String = DateFormat.getTimeInstance(DateFormat.MEDIUM).format(Date(ms))
