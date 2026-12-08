package com.luci.wearables.ui.screens

import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Speed
import androidx.compose.material.icons.outlined.Straighten
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.luci.wearables.AppContainer
import com.luci.wearables.calibration.BoardCalibration
import com.luci.wearables.calibration.Calibration
import com.luci.wearables.calibration.CalibrationMath
import com.luci.wearables.calibration.CalibrationProfile
import com.luci.wearables.calibration.CalibrationStore
import com.luci.wearables.calibration.Face
import com.luci.wearables.calibration.LiveAnalysis
import com.luci.wearables.calibration.Mount
import com.luci.wearables.calibration.SixPositionResult
import com.luci.wearables.service.LinkState
import com.luci.wearables.ui.components.Banner
import com.luci.wearables.ui.components.ConfirmDialog
import com.luci.wearables.ui.components.EmptyState
import com.luci.wearables.ui.components.KeyValue
import com.luci.wearables.ui.components.SectionCard
import com.luci.wearables.ui.components.StatusPill
import com.luci.wearables.ui.theme.LocalSignals
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.Locale

private enum class Wizard(val label: String) { Gyro("1 Gyro"), Accel("2 Accel"), Mount("3 Mounting"), Zero("4 Angle zero"), Stride("5 Stride") }

private const val GYRO_SECONDS = 3.0
private const val CAPTURE_SECONDS = 1.5
private const val LIVE_SECONDS = 10.0

// Values that round to zero print as 0, never -0.
private fun f(v: Double?, d: Int = 3) = if (v == null || !v.isFinite()) "—" else String.format(Locale.ROOT, "%.${d}f", v).replace(Regex("^-(?=0(\\.0*)?$)"), "")
private fun f3(v: List<Double>, d: Int = 3) = v.joinToString("  ") { f(it, d) }
private fun f3(v: DoubleArray, d: Int = 3) = f3(v.toList(), d)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CalibrationScreen(container: AppContainer, openBoard: () -> Unit) {
    val session = container.session
    val context = LocalContext.current
    val link by session.link.collectAsStateWithLifecycle()
    val caps by session.capabilities.collectAsStateWithLifecycle()
    val commands by session.commands.collectAsStateWithLifecycle()
    val board by session.calibration.collectAsStateWithLifecycle()
    val signals = LocalSignals.current
    val scope = rememberCoroutineScope()
    val store = remember { CalibrationStore(File(context.filesDir, "calibration")) }

    var unsupported by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var live by remember { mutableStateOf<LiveAnalysis?>(null) }
    var wizard by remember { mutableStateOf(Wizard.Gyro) }
    var draft by remember { mutableStateOf<Calibration?>(null) }
    var profiles by remember { mutableStateOf(store.list()) }
    var profileName by remember { mutableStateOf("") }
    var confirmReset by remember { mutableStateOf(false) }
    var pendingLoad by remember { mutableStateOf<CalibrationProfile?>(null) }
    var exportName by remember { mutableStateOf<String?>(null) }

    // Wizard state
    var gyroStart by remember { mutableStateOf<Long?>(null) }
    var gyroResult by remember { mutableStateOf<DoubleArray?>(null) }
    var gyroError by remember { mutableStateOf<String?>(null) }
    val captures = remember { mutableStateMapOf<Face, DoubleArray>() }
    var holding by remember { mutableStateOf<Pair<Face, Long>?>(null) }
    var sixResult by remember { mutableStateOf<SixPositionResult?>(null) }
    var upFace by remember { mutableStateOf<Face?>(null) }
    var forward by remember { mutableStateOf<Face?>(null) }
    var walkStart by remember { mutableStateOf<Long?>(null) }
    var walkFromSeq by remember { mutableStateOf(0L) }
    var walkSteps by remember { mutableStateOf<Int?>(null) }
    var walkSeconds by remember { mutableStateOf(0.0) }
    var distance by remember { mutableStateOf("") }
    var treadmill by remember { mutableStateOf("") }
    var strideResult by remember { mutableStateOf<Double?>(null) }

    val connected = link is LinkState.Connected
    val paired = commands.paired
    val rate = (caps?.sampleRateHz?.takeIf { it > 0 } ?: board?.calibration?.rateHz ?: 20).toDouble()

    fun refresh() = scope.launch {
        failure = null
        try {
            val result = session.refreshCalibration()
            unsupported = result == null && commands.info != null
            if (result != null) {
                draft = result.calibration
                commands.info?.devicePub?.let { store.rememberBoard(it, result.calibration) }
            }
        } catch (e: Exception) {
            failure = e.message
        }
    }

    fun send(next: Calibration, persist: Boolean, label: String, after: () -> Unit = {}) = scope.launch {
        busy = true
        failure = null
        message = null
        try {
            val result: BoardCalibration = session.saveCalibration(next, persist, label)
            draft = result.calibration
            commands.info?.devicePub?.let { store.rememberBoard(it, result.calibration) }
            message = "$label " + when {
                result.persisted -> "saved on the board (kept after restarts)."
                persist -> "applied, but the board could not store it; it lasts until the board restarts."
                else -> "applied for this session only."
            }
            after()
        } catch (e: Exception) {
            failure = e.message
        } finally {
            busy = false
        }
    }

    fun patch(block: Calibration.() -> Calibration): Calibration? = board?.calibration?.block()

    val exportLauncher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        val name = exportName ?: return@rememberLauncherForActivityResult
        exportName = null
        if (uri == null) return@rememberLauncherForActivityResult
        runCatching {
            context.contentResolver.openOutputStream(uri)?.use { it.write(store.export(name).toByteArray()) } ?: error("Could not open the file.")
        }.onSuccess { message = "Exported “$name”." }.onFailure { failure = it.message }
    }
    val importLauncher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        runCatching {
            val text = context.contentResolver.openInputStream(uri)?.use { it.readBytes().decodeToString() } ?: error("Could not open the file.")
            store.import(text)
        }.onSuccess {
            profiles = store.list()
            message = "Imported “${it.name}”. Use Load to put it on the board."
        }.onFailure { failure = it.message }
    }

    LaunchedEffect(connected, caps?.commandsVersion, commands.info?.devicePub) {
        if (connected && caps?.commandsVersion != null && commands.info != null) refresh()
    }
    LaunchedEffect(board?.rev) { board?.let { draft = it.calibration } }

    // Live analysis and wizard steps, four times a second.
    LaunchedEffect(connected, board?.rev, wizard) {
        while (isActive && connected) {
            val cal = board?.calibration
            if (cal != null) {
                val all = session.recentSamples()
                val window = (rate * LIVE_SECONDS).toInt()
                fun take(seconds: Double) = all.takeLast((rate * seconds).toInt().coerceAtLeast(5)).map {
                    doubleArrayOf(it.ax.toDouble(), it.ay.toDouble(), it.az.toDouble(), it.gx.toDouble(), it.gy.toDouble(), it.gz.toDouble())
                }
                val (full, short) = withContext(Dispatchers.Default) {
                    CalibrationMath.analyze(take(LIVE_SECONDS).takeLast(window), rate, cal) to CalibrationMath.analyze(take(1.0), rate, cal)
                }
                live = short.copy(steps = full.steps, cadenceSpm = full.cadenceSpm, speedMps = full.speedMps, durationS = full.durationS, strideM = full.strideM, strideSource = full.strideSource)
                val now = System.currentTimeMillis()
                val gs = gyroStart
                if (gs != null && gyroResult == null && gyroError == null && now - gs >= GYRO_SECONDS * 1000) {
                    val w = withContext(Dispatchers.Default) { CalibrationMath.analyze(take(GYRO_SECONDS), rate, cal) }
                    if (w.still) gyroResult = w.rawGyroMean else gyroError = "The board moved. Leave it untouched on a firm surface and try again."
                }
                if (wizard == Wizard.Accel && sixResult == null) {
                    val face = short.faceUp
                    val h = holding
                    if (short.still && face != null && face !in captures) {
                        if (h == null || h.first != face) holding = face to now
                        else if (now - h.second >= CAPTURE_SECONDS * 1000) {
                            val w = withContext(Dispatchers.Default) { CalibrationMath.analyze(take(CAPTURE_SECONDS), rate, cal) }
                            if (w.still && w.faceUp == face) captures[face] = w.rawAccelMean
                            holding = null
                        }
                    } else if (h != null && (!short.still || face != h.first)) {
                        holding = null
                    }
                }
                if (wizard == Wizard.Mount && short.still && short.faceUp != null) upFace = short.faceUp
            }
            delay(250)
        }
    }

    ScreenScaffold("Calibration", "Accelerometer, gyro, mounting, angle zero and stride: stored on the board") {
        SectionCard("What this board can measure", icon = Icons.Outlined.Info) {
            Text(
                "The board's LSM6DSOX has a 3-axis accelerometer (±4 g) and a 3-axis gyroscope (±2000 °/s). There is no barometer and no " +
                    "magnetometer, so altitude/elevation and compass heading can't be measured. Speed is estimated from steps × stride. " +
                    "Calibration is applied and stored on the board, so WearableAI Studio and this app share it.",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        if (!connected) {
            SectionCard("Not connected") { EmptyState(Icons.Outlined.Tune, "Connect the board first", "Plug the board into the tablet's USB OTG adapter.") }
            return@ScreenScaffold
        }
        if (caps?.commandsVersion == null || unsupported) {
            SectionCard("Firmware update needed") {
                Banner(
                    if (caps == null) "Waiting for the board to describe itself…" else "This firmware has no calibration commands. Install 0.4.0 or newer from WearableAI Studio's Firmware tab.",
                    signals.warn, Icons.Outlined.WarningAmber,
                )
            }
            return@ScreenScaffold
        }
        message?.let { Banner(it, signals.good, Icons.Outlined.CheckCircle) }
        failure?.let { Banner(it, signals.bad, Icons.Outlined.ErrorOutline) }
        if (!paired) {
            SectionCard("Pair to make changes", icon = Icons.Outlined.Key) {
                Text("Reading works without pairing; saving to the board needs this tablet to be paired.", style = MaterialTheme.typography.bodyMedium)
                Button(onClick = openBoard, modifier = Modifier.testTag("cal-open-board")) { Text("Pair on the Board screen") }
            }
        }
        val b = board
        if (b == null) {
            SectionCard("On the board") {
                Text("Reading the calibration…")
                OutlinedButton(onClick = { refresh() }) { Text("Read from board") }
            }
            return@ScreenScaffold
        }
        val cal = b.calibration

        SectionCard("On the board", icon = Icons.Outlined.Tune, trailing = { TextButton(onClick = { message = null; refresh() }) { Text("Refresh") } }) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusPill(if (b.isDefault) "Not calibrated" else "Calibrated", if (b.isDefault) signals.idle else signals.good)
                StatusPill(if (b.persisted) "Stored on board" else "Not stored", if (b.persisted) signals.good else signals.warn)
                StatusPill("Revision ${b.rev}", signals.idle)
            }
            KeyValue("Accel offset (g)", f3(cal.accelBias, 4), mono = true)
            KeyValue("Accel scale", f3(cal.accelScale, 4), mono = true)
            KeyValue("Gyro bias (°/s)", f3(cal.gyroBias, 3), mono = true)
            KeyValue("Mounting", "${cal.mount} (x forward, y left, z up)")
            KeyValue("Angle zero", "roll ${f(cal.roll0, 1)}°, pitch ${f(cal.pitch0, 1)}°")
            KeyValue("Rate / filter", "${cal.rateHz} Hz, low-pass ${if (cal.lpfHz > 0) f(cal.lpfHz, 1) + " Hz" else "off"}")
            KeyValue("Stride / height", "${if (cal.strideM > 0) f(cal.strideM, 2) + " m walked" else "not walked"} · ${if (cal.heightCm > 0) "${cal.heightCm} cm" else "height not set"}")
            OutlinedButton(onClick = { confirmReset = true }, enabled = paired && !busy) { Text("Reset to defaults") }
        }

        SectionCard("Live", icon = Icons.Outlined.Speed, subtitle = "Calibrated telemetry, ${rate.toInt()} Hz") {
            val l = live
            if (l == null) Text("Waiting for telemetry…") else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    StatusPill(if (l.still) "Still" else "Moving", if (l.still) signals.good else signals.warn)
                    l.faceUp?.let { StatusPill("Up: ${it.label}", signals.z) }
                }
                KeyValue("Acceleration (g)", f3(l.accelMean), mono = true)
                KeyValue("Rotation (°/s)", f3(l.gyroMean, 2), mono = true)
                KeyValue("|a| / motion", "${f(l.accelMagnitudeG)} g · ${f(l.linearAccelG)} g (${f(l.linearAccelMs2, 2)} m/s²)")
                KeyValue("Angle vs zero", "roll ${f(l.rollDeg, 1)}° · pitch ${f(l.pitchDeg, 1)}° (no heading: no magnetometer)")
                KeyValue("Steps (10 s)", "${l.steps} · ${f(l.cadenceSpm, 0)} /min")
                KeyValue("Speed (estimated)", l.speedMps?.let { "${f(it, 2)} m/s (${f(it * 3.6, 1)} km/h), stride ${f(l.strideM, 2)} m ${l.strideSource}" } ?: "Set your height or walk the stride calibration")
                KeyValue("Elevation", "Not measurable: no barometer")
            }
        }

        SectionCard("Wizards", icon = Icons.Outlined.Straighten) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Wizard.entries.forEach { w -> FilterChip(selected = wizard == w, onClick = { wizard = w }, label = { Text(w.label) }, modifier = Modifier.testTag("cal-wizard-${w.name}")) }
            }
            when (wizard) {
                Wizard.Gyro -> {
                    Text("Put the board on a firm surface and don't touch it. The gyroscope is measured for 3 seconds; any rotation it reports while still is bias.")
                    when {
                        gyroStart == null -> Button(onClick = { gyroStart = System.currentTimeMillis(); gyroResult = null; gyroError = null }) { Text("Start (3 s)") }
                        gyroError != null -> {
                            Banner(gyroError!!, signals.warn, Icons.Outlined.WarningAmber)
                            OutlinedButton(onClick = { gyroStart = System.currentTimeMillis(); gyroError = null }) { Text("Try again") }
                        }
                        gyroResult == null -> {
                            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                            Text(if (live?.still == true) "Measuring… the board is still" else "Measuring… keep the board still")
                        }
                        else -> {
                            KeyValue("Measured bias (°/s)", f3(gyroResult!!), mono = true)
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Button(enabled = paired && !busy, onClick = { patch { copy(gyroBias = gyroResult!!.toList()) }?.let { send(it, true, "Gyro bias") { gyroStart = null; gyroResult = null } } }) { Text("Save to board") }
                                OutlinedButton(onClick = { gyroStart = null; gyroResult = null }) { Text("Discard") }
                            }
                        }
                    }
                }
                Wizard.Accel -> {
                    Text("Rest the board still in each position, in any order. It's recognised and captured after 1.5 s of stillness: no taps needed.")
                    LinearProgressIndicator(progress = { captures.size / 6f }, modifier = Modifier.fillMaxWidth())
                    Face.entries.forEach { face ->
                        val state = when {
                            face in captures -> "Captured" to signals.good
                            holding?.first == face -> "Hold…" to signals.z
                            else -> "Waiting" to signals.idle
                        }
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Column(Modifier.weight(1f)) {
                                Text("${face.label} up", style = MaterialTheme.typography.bodyMedium)
                                Text(face.hint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            StatusPill(state.first, state.second)
                        }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(enabled = captures.size == 6, onClick = {
                            runCatching { CalibrationMath.solveSixPosition(captures.toMap()) }.onSuccess { sixResult = it }.onFailure { failure = it.message }
                        }) { Text("Calculate") }
                        OutlinedButton(onClick = { captures.clear(); sixResult = null }) { Text("Start over") }
                    }
                    sixResult?.let { r ->
                        KeyValue("Offset (g)", f3(r.accelBias, 4), mono = true)
                        KeyValue("Scale", f3(r.accelScale, 4), mono = true)
                        KeyValue("Gravity error", "${f(r.maxErrorBeforeG * 1000, 1)} mg → ${f(r.maxErrorAfterG * 1000, 1)} mg")
                        Button(enabled = paired && !busy, onClick = { patch { copy(accelBias = r.accelBias, accelScale = r.accelScale) }?.let { send(it, true, "Accelerometer calibration") { captures.clear(); sixResult = null } } }) { Text("Save to board") }
                    }
                }
                Wizard.Mount -> {
                    Text("Hold the wearable still the way it's normally worn, standing upright, so forward and up mean the wearer's directions.")
                    KeyValue("Face pointing up", upFace?.label ?: "hold still…")
                    Text("Face pointing forward", style = MaterialTheme.typography.bodyMedium)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Face.entries.filter { upFace == null || it.axis != upFace!!.axis }.forEach { face ->
                            FilterChip(selected = forward == face, onClick = { forward = face }, label = { Text(face.label) })
                        }
                    }
                    val computed = upFace?.let { u -> forward?.let { fw -> Mount.fromUpForward(u, fw) } }
                    KeyValue("Result", "${computed ?: "—"} (current ${cal.mount})")
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(enabled = paired && !busy && computed != null, onClick = { patch { copy(mount = computed.toString(), roll0 = 0.0, pitch0 = 0.0) }?.let { send(it, true, "Mounting $computed") } }) { Text("Save to board") }
                        OutlinedButton(enabled = paired && !busy && cal.mount != "+x+y+z", onClick = { patch { copy(mount = "+x+y+z", roll0 = 0.0, pitch0 = 0.0) }?.let { send(it, true, "Mounting reset") } }) { Text("Board axes") }
                    }
                    Text("Changing the mounting clears the angle zero.", style = MaterialTheme.typography.bodySmall)
                }
                Wizard.Zero -> {
                    Text("Hold the wearable still in the position that should read 0° and tap Set zero. Heading can't be zeroed: there is no magnetometer.")
                    KeyValue("Now", "roll ${f(live?.rollDeg, 1)}° · pitch ${f(live?.pitchDeg, 1)}°")
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(enabled = paired && !busy && live?.still == true, onClick = {
                            val l = live ?: return@Button
                            val roll = (cal.roll0 + l.rollDeg).coerceIn(-180.0, 180.0)
                            val pitch = (cal.pitch0 + l.pitchDeg).coerceIn(-90.0, 90.0)
                            patch { copy(roll0 = Math.round(roll * 100) / 100.0, pitch0 = Math.round(pitch * 100) / 100.0) }?.let { send(it, true, "Angle zero") }
                        }) { Text("Set zero here") }
                        OutlinedButton(enabled = paired && !busy, onClick = { patch { copy(roll0 = 0.0, pitch0 = 0.0) }?.let { send(it, true, "Angle zero cleared:") } }) { Text("Clear") }
                    }
                }
                Wizard.Stride -> {
                    Text("Speed = steps × stride. Without a walk, stride is estimated from your height (≈ 0.414 × height). For a better value, walk a measured distance or a treadmill at a known speed.")
                    val d = draft ?: cal
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(value = if (d.heightCm > 0) d.heightCm.toString() else "", onValueChange = { v -> draft = d.copy(heightCm = v.filter(Char::isDigit).take(3).toIntOrNull() ?: 0) }, label = { Text("Height (cm)") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), modifier = Modifier.width(160.dp))
                        Button(enabled = paired && !busy, onClick = { send(cal.copy(heightCm = d.heightCm), true, "Height") }) { Text("Save") }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(value = distance, onValueChange = { distance = it }, label = { Text("Distance (m)") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.width(160.dp))
                        OutlinedTextField(value = treadmill, onValueChange = { treadmill = it }, label = { Text("or treadmill km/h") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.width(180.dp))
                    }
                    if (walkStart == null || walkSteps != null) {
                        Button(enabled = distance.isNotBlank() || treadmill.isNotBlank(), onClick = {
                            walkStart = System.currentTimeMillis(); walkSteps = null; strideResult = null
                            walkFromSeq = session.recentSamples().lastOrNull()?.sequence ?: 0L
                        }) { Text("Start walk") }
                    } else {
                        Text("Walking… carry or wear the board normally, then tap Stop at the end.")
                        Button(onClick = {
                            val samples = session.recentSamples().filter { it.sequence > walkFromSeq }
                            walkSeconds = (System.currentTimeMillis() - walkStart!!) / 1000.0
                            val steps = CalibrationMath.countSteps(samples.map { doubleArrayOf(it.ax.toDouble(), it.ay.toDouble(), it.az.toDouble()) }, rate)
                            walkSteps = steps
                            runCatching { CalibrationMath.strideFromWalk(steps, distance.toDoubleOrNull(), walkSeconds, treadmill.toDoubleOrNull()?.div(3.6)) }
                                .onSuccess { strideResult = it }.onFailure { failure = it.message }
                        }) { Text("Stop: I've arrived") }
                    }
                    walkSteps?.let { KeyValue("Walk", "$it steps in ${f(walkSeconds, 1)} s") }
                    strideResult?.let { s ->
                        KeyValue("Stride", "${f(s, 3)} m per step")
                        Button(enabled = paired && !busy, onClick = { patch { copy(strideM = Math.round(s * 1000) / 1000.0) }?.let { send(it, true, "Stride") } }) { Text("Save to board") }
                    }
                    Text("The tablet keeps about ${container.settings.value.effectiveProfile.retainedSamples / rate.toInt().coerceAtLeast(1)} s of samples, so keep calibration walks shorter than that.", style = MaterialTheme.typography.bodySmall)
                    var speedText by remember(cal.speedScale) { mutableStateOf(f(cal.speedScale, 2)) }
                    val speedValue = speedText.toDoubleOrNull()
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(value = speedText, onValueChange = { speedText = it }, label = { Text("Speed correction ×") }, singleLine = true, isError = speedValue == null || speedValue !in 0.5..2.0, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.width(180.dp))
                        Button(enabled = paired && !busy && speedValue != null && speedValue in 0.5..2.0, onClick = { send(cal.copy(speedScale = speedValue!!), true, "Speed correction") }) { Text("Save") }
                    }
                }
            }
        }

        SectionCard("Sample rate and filter", icon = Icons.Outlined.Tune) {
            val d = draft ?: cal
            Text("Sample rate (stored on the board, used after every restart)", style = MaterialTheme.typography.bodyMedium)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Calibration.RATES.forEach { r -> FilterChip(selected = d.rateHz == r, onClick = { draft = d.copy(rateHz = r) }, label = { Text("$r Hz") }) }
            }
            var lpfText by remember(cal.lpfHz) { mutableStateOf(if (cal.lpfHz == 0.0) "0" else f(cal.lpfHz, 1)) }
            OutlinedTextField(value = lpfText, onValueChange = { v -> lpfText = v; draft = d.copy(lpfHz = v.toDoubleOrNull() ?: Double.NaN) }, label = { Text("Low-pass filter (Hz, 0 = off)") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.width(240.dp))
            d.problem()?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(enabled = paired && !busy && d.isValid, onClick = { send(d, true, "Settings") }) { Text("Save to board") }
                OutlinedButton(enabled = paired && !busy && d.isValid, onClick = { send(d, false, "Settings") }) { Text("Try without storing") }
            }
        }

        SectionCard("Profiles", subtitle = "Shared format with WearableAI Studio", trailing = { TextButton(onClick = { importLauncher.launch(arrayOf("application/json", "text/plain", "application/octet-stream")) }) { Text("Import") } }) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(value = profileName, onValueChange = { profileName = it }, label = { Text("Profile name") }, singleLine = true, modifier = Modifier.width(220.dp))
                Button(enabled = profileName.isNotBlank(), onClick = {
                    runCatching { store.save(CalibrationProfile(profileName.trim(), cal, notes = "Board revision ${b.rev}")) }
                        .onSuccess { message = "Saved “${it.name}”."; profileName = ""; profiles = store.list() }
                        .onFailure { failure = it.message }
                }) { Text("Save current") }
            }
            if (profiles.isEmpty()) Text("No profiles yet.", style = MaterialTheme.typography.bodySmall)
            profiles.forEach { p ->
                Column {
                    Text(p.name, style = MaterialTheme.typography.titleSmall)
                    Text(p.source, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(enabled = paired && !busy, onClick = { pendingLoad = p }) { Text("Load to board") }
                        OutlinedButton(onClick = { exportName = p.name; exportLauncher.launch("${CalibrationProfile.safeFileName(p.name)}.arpcal.json") }) { Text("Export") }
                        TextButton(onClick = { store.delete(p.name); profiles = store.list(); Toast.makeText(context, "Deleted ${p.name}", Toast.LENGTH_SHORT).show() }) { Text("Delete") }
                    }
                }
            }
        }
    }

    if (confirmReset) {
        ConfirmDialog(
            "Reset calibration?",
            "The board goes back to uncalibrated values (no offsets, board axes, 20 Hz, filter off, no stride or height). Save a profile first if you may want it back.",
            "Reset",
            onConfirm = {
                scope.launch {
                    busy = true
                    runCatching { session.resetCalibration() }.onSuccess { message = "Calibration reset to defaults." ; captures.clear(); sixResult = null }.onFailure { failure = it.message }
                    busy = false
                }
            },
            onDismiss = { confirmReset = false },
            destructive = true,
        )
    }
    pendingLoad?.let { p ->
        ConfirmDialog(
            "Load “${p.name}”?",
            "This replaces the board's calibration with the profile's values and stores it on the board.",
            "Load to board",
            onConfirm = { send(p.calibration, true, "Profile “${p.name}”") },
            onDismiss = { pendingLoad = null },
        )
    }
}
