package com.luci.wearables.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.outlined.AutoAwesome
import androidx.compose.material.icons.outlined.Hub
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.router.Availability
import com.luci.wearables.router.ModelMistressContract
import com.luci.wearables.router.MobileAgentsGatewayContract
import com.luci.wearables.router.RouterCapability
import com.luci.wearables.router.RouterId
import com.luci.wearables.router.RouterResult
import com.luci.wearables.ui.UiActions
import com.luci.wearables.ui.components.SectionCard
import com.luci.wearables.ui.components.StatusPill

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AssistScreen(container: AppContainer, actions: UiActions) {
    val assist = container.assist
    val statuses by assist.statuses.collectAsStateWithLifecycle()
    val log by assist.log.collectAsStateWithLifecycle()
    val busy by assist.busy.collectAsStateWithLifecycle()
    val settings by container.settings.state.collectAsStateWithLifecycle()
    var question by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(Unit) { assist.refresh() }

    ScreenScaffold("Assist", "Send what the wearable senses to your models and agents") {
        SectionCard(
            "Routers",
            icon = Icons.Outlined.Hub,
            subtitle = "Tried in order; the built-in rules always answer last",
            trailing = { IconButton(onClick = { assist.refresh() }) { Icon(Icons.Outlined.Refresh, "Check again") } },
        ) {
            (settings.routerOrder + RouterId.OnDevice).forEachIndexed { index, id ->
                val status = statuses[id]
                if (index > 0) HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 4.dp)) {
                    Column(Modifier.weight(1f)) {
                        Text(id.label + if (!settings.routerEnabled(id)) " (off)" else "", style = MaterialTheme.typography.bodyLarge)
                        Text(status?.detail ?: "Checking…", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Spacer(Modifier.width(8.dp))
                    StatusPill(availabilityLabel(status?.availability), availabilityColor(status?.availability))
                }
                if (id == RouterId.ModelMistress && status != null) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        when (status.availability) {
                            Availability.NeedsPairing, Availability.SignerMismatch -> Button(onClick = actions.pairModelMistress) { Text("Pair with ModelMistress Router") }
                            Availability.Unreachable -> OutlinedButton(onClick = { actions.openApp(ModelMistressContract.ROUTER_PACKAGE) }) { Text("Open the router") }
                            Availability.Ready -> TextButton(onClick = { container.modelMistress.forget(); assist.refresh() }) { Text("Unpair") }
                            else -> Unit
                        }
                    }
                }
                if (id == RouterId.MobileAgents && status?.availability == Availability.NeedsPairing) {
                    OutlinedButton(onClick = { actions.openApp(MobileAgentsGatewayContract.PACKAGE) }) { Text("Open MobileAgents to allow") }
                }
            }
        }

        SectionCard("Ask", icon = Icons.Outlined.AutoAwesome, subtitle = if (settings.shareRawSamples) "Sends a motion summary and the last 100 samples" else "Sends a motion summary only, never raw samples") {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(
                    "What is the wearer doing?",
                    "Is the wearer resting?",
                    "Summarize the last few seconds",
                    "Did anything unusual happen?",
                ).forEach { prompt -> AssistChip(onClick = { assist.ask(prompt) }, enabled = !busy, label = { Text(prompt) }) }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = question,
                    onValueChange = { question = it.take(500) },
                    modifier = Modifier.weight(1f),
                    placeholder = { Text("Ask anything about the sensor data") },
                    singleLine = true,
                )
                IconButton(
                    onClick = { assist.ask(question); question = "" },
                    enabled = !busy && question.isNotBlank(),
                ) { Icon(Icons.AutoMirrored.Outlined.Send, "Send") }
            }
            OutlinedButton(onClick = { assist.ask("Plan a helpful next step for the wearer based on this.", RouterCapability.AgentTask) }, enabled = !busy) {
                Text("Hand to an agent")
            }
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        }

        if (log.isNotEmpty()) {
            SectionCard("Answers", trailing = { TextButton(onClick = assist::clear) { Text("Clear") } }) {
                log.forEach { entry ->
                    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = MaterialTheme.shapes.medium, modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(entry.question, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                            val answer = entry.answer
                            when (val result = answer?.result) {
                                null -> Text("Routing…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                                is RouterResult.Answer -> {
                                    Text(result.text, style = MaterialTheme.typography.bodyMedium)
                                    Text(
                                        "${result.router.label}${result.model?.let { " · $it" } ?: ""} · ${result.latencyMs} ms · ${timeOf(answer.atMs)}" +
                                            if (entry.trigger != "manual") " · ${entry.trigger}" else "",
                                        style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                is RouterResult.Failure -> Text(result.message, color = MaterialTheme.colorScheme.error)
                            }
                            answer?.attempts?.takeIf { it.isNotEmpty() }?.let { tried ->
                                Text(
                                    "Skipped: " + tried.joinToString("; ") { (id, why) -> "${id.label} – $why" },
                                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

