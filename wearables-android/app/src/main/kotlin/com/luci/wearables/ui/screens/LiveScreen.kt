package com.luci.wearables.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.IosShare
import androidx.compose.material.icons.outlined.ShowChart
import androidx.compose.material.icons.outlined.Speed
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.service.LinkState
import com.luci.wearables.ui.UiActions
import com.luci.wearables.ui.components.EmptyState
import com.luci.wearables.ui.components.Legend
import com.luci.wearables.ui.components.LineChart
import com.luci.wearables.ui.components.SectionCard
import com.luci.wearables.ui.components.Series
import com.luci.wearables.ui.components.StatTile
import com.luci.wearables.ui.theme.LocalSignals
import com.luci.wearables.ui.theme.Mono
import kotlin.math.sqrt

@Composable
fun LiveScreen(container: AppContainer, actions: UiActions) {
    val link by container.session.link.collectAsStateWithLifecycle()
    val telemetry by container.session.telemetry.collectAsStateWithLifecycle()
    val signals = LocalSignals.current
    ScreenScaffold("Live data", "Accelerometer and gyroscope, newest on the right") {
        if (link !is LinkState.Connected || telemetry.samples.isEmpty()) {
            SectionCard("No data yet") {
                EmptyState(
                    Icons.Outlined.ShowChart,
                    if (link is LinkState.Connected) "Waiting for samples" else "Connect the board",
                    if (link is LinkState.Connected) "The board is connected but hasn't sent IMU samples yet. If streaming is paused, resume it on the Board tab."
                    else "Plug the board in on this tablet to see live motion.",
                )
            }
            return@ScreenScaffold
        }
        val samples = telemetry.samples
        val accel = remember(samples) {
            listOf(
                Series("x", signals.x, FloatArray(samples.size) { samples[it].ax }),
                Series("y", signals.y, FloatArray(samples.size) { samples[it].ay }),
                Series("z", signals.z, FloatArray(samples.size) { samples[it].az }),
            )
        }
        val gyro = remember(samples) {
            listOf(
                Series("x", signals.x, FloatArray(samples.size) { samples[it].gx }),
                Series("y", signals.y, FloatArray(samples.size) { samples[it].gy }),
                Series("z", signals.z, FloatArray(samples.size) { samples[it].gz }),
            )
        }
        val primary = MaterialTheme.colorScheme.primary
        val magnitude = remember(samples, primary) {
            listOf(Series("|a|", primary, FloatArray(samples.size) { i ->
                val s = samples[i]; sqrt(s.ax * s.ax + s.ay * s.ay + s.az * s.az)
            }))
        }
        val latest = telemetry.latest
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
            StatTile("Rate", "%.1f Hz".format(telemetry.rateHz), Modifier.weight(1f))
            StatTile("Sequence", latest?.sequence?.toString() ?: "—", Modifier.weight(1f))
            StatTile("Missed", telemetry.missed.toString(), Modifier.weight(1f), accent = if (telemetry.missed > 0) signals.warn else signals.good)
        }
        SectionCard("Acceleration", icon = Icons.Outlined.Speed, subtitle = "g, ±4 g full scale") {
            Legend(accel.map { it.label to it.color })
            LineChart(accel)
            latest?.let { Text("x %+.3f   y %+.3f   z %+.3f g".format(it.ax, it.ay, it.az), style = Mono) }
        }
        SectionCard("Rotation", icon = Icons.Outlined.Sync, subtitle = "°/s, ±2000 °/s full scale") {
            Legend(gyro.map { it.label to it.color })
            LineChart(gyro)
            latest?.let { Text("x %+.1f   y %+.1f   z %+.1f °/s".format(it.gx, it.gy, it.gz), style = Mono) }
        }
        SectionCard("Total acceleration", icon = Icons.Outlined.ShowChart, subtitle = "1 g at rest") {
            LineChart(magnitude, height = 100.dp, range = 0f..3f)
        }
        FilledTonalButton(onClick = actions.shareCsv) {
            Icon(Icons.Outlined.IosShare, null, Modifier.size(18.dp)); Spacer(Modifier.width(8.dp)); Text("Export recent samples (CSV)")
        }
    }
}

