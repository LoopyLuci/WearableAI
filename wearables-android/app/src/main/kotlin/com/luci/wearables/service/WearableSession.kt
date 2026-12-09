package com.luci.wearables.service

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import com.luci.wearables.calibration.BoardCalibration
import com.luci.wearables.calibration.Calibration
import com.luci.wearables.data.MotionFeatures
import com.luci.wearables.data.MotionSummary
import com.luci.wearables.data.SampleRing
import com.luci.wearables.data.StreamStats
import com.luci.wearables.protocol.CommandClient
import com.luci.wearables.protocol.CommandException
import com.luci.wearables.protocol.ConfirmMode
import com.luci.wearables.protocol.DeviceInfo
import com.luci.wearables.protocol.DeviceRecord
import com.luci.wearables.protocol.DeviceStatus
import com.luci.wearables.protocol.JsonlDecoder
import com.luci.wearables.protocol.PendingPairing
import com.luci.wearables.protocol.Hex
import com.luci.wearables.protocol.PairingCrypto
import com.luci.wearables.protocol.PendingReset
import com.luci.wearables.radio.BleBoard
import com.luci.wearables.radio.BleBoardLink
import com.luci.wearables.radio.BleScanner
import com.luci.wearables.radio.CloseReason
import com.luci.wearables.radio.RadioChannel
import com.luci.wearables.radio.SessionCredentials
import com.luci.wearables.security.DevicePairingStore
import com.luci.wearables.settings.WearableSettings
import com.luci.wearables.usb.KnownDevices
import com.luci.wearables.usb.UsbCdcPort
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.IOException

sealed interface LinkState {
    data object NoUsbHost : LinkState
    data object NoDevice : LinkState
    data class NeedsPermission(val label: String) : LinkState
    data class Ready(val label: String) : LinkState
    data class PermissionDenied(val label: String) : LinkState
    data class Connecting(val label: String) : LinkState
    data class Connected(val label: String, val since: Long) : LinkState
    data class Failed(val label: String, val message: String) : LinkState
}

sealed interface PairingUi {
    data object Idle : PairingUi
    data object Working : PairingUi
    data class AwaitingConfirm(val code: String, val confirm: ConfirmMode, val holdMs: Long, val expiresAt: Long) : PairingUi
    data class AwaitingReset(val confirm: ConfirmMode, val holdMs: Long, val expiresAt: Long) : PairingUi
    data class Done(val message: String) : PairingUi
    data class Error(val message: String) : PairingUi
}

data class TelemetrySnapshot(
    val samples: List<DeviceRecord.Imu> = emptyList(),
    val latest: DeviceRecord.Imu? = null,
    val rateHz: Double = 0.0,
    val total: Long = 0,
    val gaps: Long = 0,
    val missed: Long = 0,
    val malformed: Long = 0,
    val deviceErrors: Long = 0,
    val summary: MotionSummary = MotionSummary.Empty,
)

data class SessionEvent(val atMs: Long, val title: String, val detail: String = "", val warning: Boolean = false)

data class CommandState(
    val info: DeviceInfo? = null,
    val status: DeviceStatus? = null,
    val paired: Boolean = false,
    val busy: Boolean = false,
    val message: String? = null,
)

/**
 * Owns the board link (USB, or Bluetooth LE with the same framed protocol, authenticated and encrypted once paired), the decoder,
 * the sample ring and the command client. Lives in the application container so the UI, the foreground service and the routers all
 * see one session. One reader (the USB thread, or the Bluetooth callbacks) does all decoding; the UI gets throttled
 * [TelemetrySnapshot]s at the performance profile's frame rate, never one state change per sample.
 */
class WearableSession(
    private val context: Context,
    private val settings: WearableSettings,
    private val pairings: DevicePairingStore,
) {
    private val usb: UsbManager? = context.getSystemService(Context.USB_SERVICE) as? UsbManager
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val ring = SampleRing(settings.value.effectiveProfile.retainedSamples)
    private val decoder = JsonlDecoder()
    private val statsLock = Any()
    private var stats = StreamStats()

    private val _link = MutableStateFlow<LinkState>(LinkState.NoDevice)
    val link: StateFlow<LinkState> = _link.asStateFlow()
    private val _capabilities = MutableStateFlow<DeviceRecord.Capabilities?>(null)
    val capabilities: StateFlow<DeviceRecord.Capabilities?> = _capabilities.asStateFlow()
    private val _telemetry = MutableStateFlow(TelemetrySnapshot())
    val telemetry: StateFlow<TelemetrySnapshot> = _telemetry.asStateFlow()
    private val _commands = MutableStateFlow(CommandState())
    val commands: StateFlow<CommandState> = _commands.asStateFlow()
    private val _pairing = MutableStateFlow<PairingUi>(PairingUi.Idle)
    val pairing: StateFlow<PairingUi> = _pairing.asStateFlow()
    private val _events = MutableStateFlow<List<SessionEvent>>(emptyList())
    val events: StateFlow<List<SessionEvent>> = _events.asStateFlow()
    private val _devices = MutableStateFlow<List<UsbDevice>>(emptyList())
    val devices: StateFlow<List<UsbDevice>> = _devices.asStateFlow()
    private val _calibration = MutableStateFlow<BoardCalibration?>(null)
    /** The board's calibration (firmware 0.4.0+), or null when unknown or unsupported. */
    val calibration: StateFlow<BoardCalibration?> = _calibration.asStateFlow()
    @Volatile private var calibrationRefreshing = false

    private val scanner = BleScanner(context)
    private val _bleBoards = MutableStateFlow<List<BleBoard>>(emptyList())
    /** Boards heard advertising the radio service in the last scan. */
    val bleBoards: StateFlow<List<BleBoard>> = _bleBoards.asStateFlow()
    private val _bleScanning = MutableStateFlow(false)
    val bleScanning: StateFlow<Boolean> = _bleScanning.asStateFlow()
    private val _viaBluetooth = MutableStateFlow(false)
    /** Whether the open link is Bluetooth (some commands, such as clearing every pairing, are USB only). */
    val viaBluetooth: StateFlow<Boolean> = _viaBluetooth.asStateFlow()
    private val _bleMessage = MutableStateFlow<String?>(null)
    val bleMessage: StateFlow<String?> = _bleMessage.asStateFlow()
    private var scanJob: Job? = null
    @Volatile private var channel: RadioChannel? = null
    @Volatile private var bleLink: BleBoardLink? = null
    @Volatile private var bleAddress: String? = null
    /** The open Bluetooth link is plain (not paired yet, or the board forgot this tablet): only `info` and pairing work on it. */
    @Volatile private var radioPlain = false
    private val ingestLock = Any()

    val hasBluetoothLe: Boolean = context.packageManager.hasSystemFeature(PackageManager.FEATURE_BLUETOOTH_LE)

    @Volatile private var port: UsbCdcPort? = null
    @Volatile private var client: CommandClient? = null
    private var reader: Thread? = null
    private var ticker: Job? = null
    private var pendingPairing: PendingPairing? = null
    private var pendingReset: PendingReset? = null
    private var currentDevice: UsbDevice? = null

    /** Fired on each shock event, for the optional auto-forward to routers. */
    var onShock: ((MotionSummary) -> Unit)? = null

    val hasUsbHost: Boolean = usb != null && context.packageManager.hasSystemFeature("android.hardware.usb.host")

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val device = IntentCompat.getParcelableExtra(intent, UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
            when (intent.action) {
                ACTION_PERMISSION -> {
                    val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
                    if (device != null && granted) {
                        log("USB access allowed", KnownDevices.label(device))
                        connect(device)
                    } else if (device != null) {
                        _link.value = LinkState.PermissionDenied(KnownDevices.label(device))
                        log("USB access denied", "Tap Allow USB access to ask again.", warning = true)
                    }
                }
                UsbManager.ACTION_USB_DEVICE_ATTACHED -> {
                    refreshDevices()
                    if (device != null) log("Plugged in", KnownDevices.label(device))
                    if (settings.value.autoConnect && port == null) connectBest()
                }
                UsbManager.ACTION_USB_DEVICE_DETACHED -> {
                    if (device != null && device.deviceName == currentDevice?.deviceName) {
                        disconnect("Unplugged")
                    }
                    refreshDevices()
                }
            }
        }
    }

    init {
        // System broadcasts (protected; cannot be sent by other apps).
        ContextCompat.registerReceiver(
            context,
            receiver,
            IntentFilter().apply {
                addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
                addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
            },
            ContextCompat.RECEIVER_EXPORTED,
        )
        // Our own permission result, delivered through an explicit PendingIntent.
        ContextCompat.registerReceiver(context, receiver, IntentFilter(ACTION_PERMISSION), ContextCompat.RECEIVER_NOT_EXPORTED)
        refreshDevices()
    }

    fun refreshDevices() {
        val manager = usb
        if (manager == null || !hasUsbHost) {
            _link.value = LinkState.NoUsbHost
            return
        }
        val list = manager.deviceList.values.filter(KnownDevices::isSerialCandidate)
            .sortedByDescending { KnownDevices.isNanoRp2040(it) }
        _devices.value = list
        if (port == null) {
            val best = list.firstOrNull()
            _link.value = when {
                best == null -> LinkState.NoDevice
                !manager.hasPermission(best) -> LinkState.NeedsPermission(KnownDevices.label(best))
                _link.value is LinkState.Failed -> _link.value
                else -> LinkState.Ready(KnownDevices.label(best))
            }
        }
    }

    /** Called by the activity (launch, or the board's USB_DEVICE_ATTACHED intent) and by the attach broadcast. */
    fun connectBest() {
        refreshDevices()
        devices.value.firstOrNull()?.let(::connect)
    }

    fun connect(device: UsbDevice) {
        val manager = usb ?: return
        if (port != null && currentDevice?.deviceName == device.deviceName) return
        val label = KnownDevices.label(device)
        if (!manager.hasPermission(device)) {
            _link.value = LinkState.NeedsPermission(label)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
            val intent = PendingIntent.getBroadcast(context, 0, Intent(ACTION_PERMISSION).setPackage(context.packageName), flags)
            manager.requestPermission(device, intent)
            return
        }
        disconnect(null)
        _link.value = LinkState.Connecting(label)
        scope.launch(Dispatchers.IO) {
            try {
                val opened = UsbCdcPort.open(manager, device)
                currentDevice = device
                port = opened
                synchronized(statsLock) { stats = StreamStats() }
                ring.resize(settings.value.effectiveProfile.retainedSamples)
                ring.clear()
                decoder.reset()
                val commandClient = CommandClient({ line -> opened.writeLine(line) }, pairings)
                client = commandClient
                _capabilities.value = null
                _commands.value = CommandState()
                _calibration.value = null
                _pairing.value = PairingUi.Idle
                startReader(opened, commandClient)
                startTicker()
                _link.value = LinkState.Connected(label, System.currentTimeMillis())
                log("Connected", "$label at ${UsbCdcPort.BAUD} baud")
                WearableSessionService.start(context)
            } catch (error: IOException) {
                _link.value = LinkState.Failed(label, error.message ?: "Couldn't open the board.")
                log("Couldn't connect", error.message.orEmpty(), warning = true)
            } catch (error: SecurityException) {
                _link.value = LinkState.NeedsPermission(label)
            }
        }
    }

    fun disconnect(reason: String? = "Disconnected") {
        val current = port
        val radio = channel
        if (current == null && radio == null) return
        port = null
        channel = null
        bleLink?.close()
        bleLink = null
        bleAddress = null
        radioPlain = false
        _viaBluetooth.value = false
        client?.close()
        client = null
        pendingPairing = null
        pendingReset = null
        current?.close()
        reader?.interrupt()
        reader = null
        ticker?.cancel()
        ticker = null
        currentDevice = null
        _capabilities.value = null
        _commands.value = CommandState()
        _calibration.value = null
        _pairing.value = PairingUi.Idle
        if (reason != null) {
            log(reason, if (radio != null) "The Bluetooth session ended." else "The USB session ended. Pending pairings on the board are cancelled.")
            refreshDevices()
        }
        WearableSessionService.stop(context)
    }

    fun requestPermission() {
        devices.value.firstOrNull()?.let(::connect) ?: refreshDevices()
    }

    private fun startReader(opened: UsbCdcPort, commandClient: CommandClient) {
        reader = Thread({
            val buffer = ByteArray(READ_BUFFER)
            while (!Thread.currentThread().isInterrupted && port === opened) {
                val count = try {
                    opened.read(buffer, READ_TIMEOUT_MS)
                } catch (_: IOException) {
                    break
                }
                if (count <= 0) continue
                ingest(buffer, count, commandClient)
            }
        }, "wearable-usb-reader").apply {
            isDaemon = true
            priority = Thread.NORM_PRIORITY + 1
            start()
        }
    }

    /** Decode bytes the link delivered and act on each record. Called by the USB reader thread or the Bluetooth callbacks, one at a time. */
    private fun ingest(bytes: ByteArray, count: Int, commandClient: CommandClient) = synchronized(ingestLock) {
        val batch = decoder.append(bytes, count)
        val now = SystemClock.elapsedRealtime()
        synchronized(statsLock) {
            if (batch.malformed > 0) stats.onMalformed(batch.malformed)
        }
        for (record in batch.records) handleRecord(record, commandClient, now)
    }

    private fun handleRecord(record: DeviceRecord, commandClient: CommandClient, now: Long) {
        when (record) {
            is DeviceRecord.Imu -> {
                ring.add(record)
                synchronized(statsLock) { stats.onSample(record.sequence, now) }
            }
            is DeviceRecord.Capabilities -> {
                val previous = _capabilities.value
                _capabilities.value = record
                if (previous == null) {
                    log("Board ready", "${record.device}, ${record.sampleRateHz} Hz" + if (record.commandsVersion != null) ", commands v${record.commandsVersion}" else ", telemetry only")
                    if (record.commandsVersion != null) scope.launch { refreshCommandState() }
                }
                // Another host (e.g. WearableAI Studio) changed the calibration: re-read it.
                val known = _calibration.value
                if (record.calRev != null && known != null && known.rev != record.calRev && !calibrationRefreshing) {
                    scope.launch { runCatching { refreshCalibration() } }
                }
            }
            is DeviceRecord.Response -> commandClient.onRecord(record)
            is DeviceRecord.Event -> onDeviceEvent(record.name)
            is DeviceRecord.DeviceError -> {
                synchronized(statsLock) { stats.onDeviceError() }
                log("Board error", "${record.operation} (code ${record.code})", warning = true)
            }
        }
    }

    private fun onDeviceEvent(name: String) {
        val text = when (name) {
            "pair_confirmed" -> "Pairing confirmed on the board"
            "pair_expired" -> "The pairing request expired"
            "pair_cancelled" -> "The pairing request was cancelled"
            "pairings_reset" -> "All pairings on the board were cleared"
            "reset_expired" -> "The reset request expired"
            else -> "Board event: $name"
        }
        log(text, warning = name.endsWith("expired"))
        if (name == "pair_expired" || name == "pair_cancelled") {
            pendingPairing = null
            _pairing.value = PairingUi.Error(text + ". Start again when you're ready.")
        }
        if (name == "reset_expired") {
            pendingReset = null
            _pairing.value = PairingUi.Error(text + ".")
        }
        if (name == "pairings_reset") scope.launch { refreshCommandState() }
    }

    private fun startTicker() {
        ticker?.cancel()
        ticker = scope.launch {
            var lastTotal = -1L
            var lastShockSeq = -1L
            while (isActive) {
                val profile = settings.value.effectiveProfile
                val windowSeconds = settings.value.summaryWindowSeconds
                val (rate, total, gaps, missed, malformed, errors) = synchronized(statsLock) {
                    Six(stats.rateHz(), stats.samples, stats.gaps, stats.missedSamples, stats.malformed, stats.deviceErrors)
                }
                if (total != lastTotal) {
                    lastTotal = total
                    val samples = ring.snapshot(profile.chartPoints)
                    val rateForWindow = (rate.takeIf { it > 0 } ?: 20.0)
                    val windowSamples = ring.snapshot((rateForWindow * windowSeconds).toInt().coerceIn(8, ring.capacity))
                    val summary = MotionFeatures.summarize(windowSamples)
                    _telemetry.value = TelemetrySnapshot(samples, samples.lastOrNull(), rate, total, gaps, missed, malformed, errors, summary)
                    val newest = samples.lastOrNull()
                    if (newest != null && newest.let { kotlin.math.sqrt((it.ax * it.ax + it.ay * it.ay + it.az * it.az).toDouble()) } >= MotionFeatures.SHOCK_G && newest.sequence != lastShockSeq) {
                        lastShockSeq = newest.sequence
                        log("Shock detected", "Peak %.1f g".format(summary.peakAccelG), warning = true)
                        onShock?.invoke(summary)
                    }
                }
                delay(1000L / profile.uiFps)
            }
        }
    }

    fun recentSamples(): List<DeviceRecord.Imu> = ring.snapshot()

    // ---- Bluetooth ------------------------------------------------------------------------------------------------

    /** Look for boards for a few seconds. The screen has asked for the Bluetooth permissions first. */
    fun scanBle() {
        if (!hasBluetoothLe) {
            _bleMessage.value = "This device doesn't have Bluetooth LE."
            return
        }
        scanJob?.cancel()
        _bleBoards.value = emptyList()
        _bleMessage.value = null
        val started = scanner.start(
            onFound = { found -> _bleBoards.update { list -> (list.filterNot { it.address == found.address } + found).sortedByDescending { it.rssi } } },
            onFailed = { message ->
                _bleMessage.value = message
                _bleScanning.value = false
            },
        )
        _bleScanning.value = started
        if (!started) return
        scanJob = scope.launch {
            delay(SCAN_MS)
            stopBleScan()
        }
    }

    /** The screen could not get the Bluetooth permissions. */
    fun reportBleMessage(message: String) {
        _bleMessage.value = message
    }

    fun stopBleScan() {
        scanJob?.cancel()
        scanner.stop()
        _bleScanning.value = false
    }

    /**
     * Connect to a board over Bluetooth. If this tablet holds a pairing for it, the link opens as the authenticated, encrypted session;
     * otherwise as the plain link, on which only `info` and pairing work (pairing needs the board held face down first).
     */
    fun connectBle(address: String, name: String = "") {
        val device = scanner.device(address)
        val shown = name.ifBlank { _bleBoards.value.firstOrNull { it.address == address }?.name.orEmpty() }.ifBlank { address }
        val label = "$shown (Bluetooth)"
        if (device == null) {
            _link.value = LinkState.Failed(label, "Bluetooth isn't available.")
            return
        }
        stopBleScan()
        disconnect(null)
        _link.value = LinkState.Connecting(label)
        openBle(address, device, label, secure = true)
    }

    private fun credentialsFor(address: String): SessionCredentials? {
        val devicePub = pairings.radioBoard(address) ?: return null
        val key = pairings.keyFor(devicePub) ?: return null
        return runCatching {
            SessionCredentials(PairingCrypto.publicKey(pairings.hostPrivateKey()), Hex.decode(devicePub, 32), key)
        }.getOrNull()
    }

    private fun openBle(address: String, device: android.bluetooth.BluetoothDevice, label: String, secure: Boolean) {
        val creds = if (secure) credentialsFor(address) else null
        synchronized(statsLock) { stats = StreamStats() }
        ring.resize(settings.value.effectiveProfile.retainedSamples)
        ring.clear()
        decoder.reset()
        _capabilities.value = null
        _commands.value = CommandState()
        _calibration.value = null
        _pairing.value = PairingUi.Idle
        lateinit var link: BleBoardLink
        lateinit var chan: RadioChannel
        val listener = object : RadioChannel.Listener {
            override fun onOpen(secure: Boolean) = onBleOpen(chan, label, secure)

            override fun onLine(line: String) {
                val commandClient = client ?: return
                val bytes = (line + "\n").toByteArray(Charsets.UTF_8)
                ingest(bytes, bytes.size, commandClient)
            }

            override fun onClosed(reason: CloseReason, message: String) =
                onBleClosed(chan, device, address, label, creds != null, reason, message)
        }
        chan = RadioChannel(creds, { bytes -> link.write(bytes) }, listener)
        link = BleBoardLink(context, device, object : BleBoardLink.Callbacks {
            override fun onReady() = chan.start()
            override fun onBytes(bytes: ByteArray) = chan.onBytes(bytes)
            override fun onDisconnected(message: String) = chan.close(CloseReason.Remote, message)
        })
        channel = chan
        bleLink = link
        bleAddress = address
        _viaBluetooth.value = true
        link.connect()
    }

    private fun onBleOpen(chan: RadioChannel, label: String, secure: Boolean) {
        if (channel !== chan) return
        radioPlain = !secure
        client = CommandClient({ line -> chan.writeLine(line) }, pairings, secureSession = secure)
        _link.value = LinkState.Connected(label, System.currentTimeMillis())
        log("Connected", if (secure) "$label, authenticated and encrypted" else "$label, not paired yet: only pairing works")
        startTicker()
        WearableSessionService.start(context)
        scope.launch { refreshCommandState() }
    }

    private fun onBleClosed(
        chan: RadioChannel,
        device: android.bluetooth.BluetoothDevice,
        address: String,
        label: String,
        wasSecureAttempt: Boolean,
        reason: CloseReason,
        message: String,
    ) {
        if (channel !== chan) return
        if (reason == CloseReason.NotPaired && wasSecureAttempt) {
            // The board restarted or was reset: the key kept for it is dead. Reopen plain so it can be paired again.
            pairings.radioBoard(address)?.let(pairings::forget)
            pairings.forgetRadioBoard(address)
            log("Board forgot this tablet", "It restarted or was reset. Pair again.", warning = true)
            bleLink?.close()
            openBle(address, device, label, secure = false)
            return
        }
        disconnect(null)
        _link.value = LinkState.Failed(label, message)
        log("Bluetooth link ended", message, warning = true)
        refreshDevices()
    }

    // ---- Commands -------------------------------------------------------------------------------------------------

    suspend fun refreshCommandState() {
        val commandClient = client ?: return
        try {
            val info = commandClient.info()
            // A plain Bluetooth link answers `info` and pairing only; `status` needs the authenticated session.
            val status = if (radioPlain) null else commandClient.status()
            bleAddress?.let { pairings.rememberRadioBoard(it, info.devicePub) }
            _commands.update { it.copy(info = info, status = status, paired = commandClient.isPaired(info.devicePub), message = null) }
        } catch (error: CommandException) {
            _commands.update { it.copy(message = error.message) }
        } catch (error: Exception) {
            _commands.update { it.copy(message = "The board didn't answer: ${error.message}") }
        }
    }

    private suspend fun command(label: String, block: suspend (CommandClient, DeviceInfo) -> String?) {
        val commandClient = client ?: return
        val info = _commands.value.info ?: run {
            refreshCommandState()
            _commands.value.info
        } ?: return
        _commands.update { it.copy(busy = true, message = null) }
        try {
            val message = block(commandClient, info)
            if (message != null) log(label, message)
            refreshCommandState()
            _commands.update { it.copy(message = message) }
        } catch (error: CommandException) {
            log("$label failed", error.message.orEmpty(), warning = true)
            _commands.update { it.copy(message = error.message) }
        } catch (error: Exception) {
            Log.w(TAG, "$label failed", error)
            _commands.update { it.copy(message = "$label failed: ${error.message}") }
        } finally {
            _commands.update { it.copy(busy = false) }
        }
    }

    fun ping() = scope.launch { command("Ping") { c, _ -> "Board up for ${c.ping() / 1000} s" } }

    fun setStream(enabled: Boolean, rateHz: Int) = scope.launch {
        command("Stream") { c, info ->
            c.setStream(info.devicePub, enabled, rateHz)
            synchronized(statsLock) { stats.resetSequence() }
            if (enabled) "Streaming at $rateHz Hz (until the board restarts)" else "Streaming paused"
        }
    }

    fun setConfirmMode(mode: ConfirmMode) = scope.launch {
        command("Pairing security") { c, info ->
            c.setConfirmMode(info.devicePub, mode)
            if (mode == ConfirmMode.FaceDown) "Strict mode on: pairing also needs the face-down hold" else "Strict mode off"
        }
    }

    fun unpair() = scope.launch {
        command("Unpair") { c, info ->
            c.unpair(info.devicePub)
            "This tablet is no longer paired with the board"
        }
    }

    fun forgetLocalPairing() = scope.launch {
        val info = _commands.value.info ?: return@launch
        client?.forgetLocal(info.devicePub) ?: pairings.forget(info.devicePub)
        log("Forgot pairing", "Removed this tablet's key for the board")
        refreshCommandState()
    }

    fun beginPairing() = scope.launch {
        val commandClient = client ?: return@launch
        _pairing.value = PairingUi.Working
        try {
            val started = commandClient.beginPairing()
            pendingPairing = started
            _pairing.value = PairingUi.AwaitingConfirm(started.code, started.confirm, started.holdMs, System.currentTimeMillis() + started.timeoutMs)
            log("Pairing started", "Code ${started.code} matches the board")
        } catch (error: CommandException) {
            _pairing.value = PairingUi.Error(error.message ?: "Pairing failed.")
        } catch (error: Exception) {
            _pairing.value = PairingUi.Error("The board didn't answer: ${error.message}")
        }
    }

    fun confirmPairing() = scope.launch {
        val commandClient = client ?: return@launch
        val started = pendingPairing ?: return@launch
        val previous = _pairing.value
        _pairing.value = PairingUi.Working
        try {
            commandClient.confirmPairing(started)
            pendingPairing = null
            log("Paired", "Board key ${started.devicePub.take(12)}…")
            val address = bleAddress
            if (radioPlain && address != null) {
                // The plain link cannot carry authenticated commands: reopen it as the encrypted session with the new key.
                pairings.rememberRadioBoard(address, started.devicePub)
                disconnect(null)
                delay(RECONNECT_DELAY_MS)
                connectBle(address)
                _pairing.value = PairingUi.Done("Paired over Bluetooth. Reconnecting with the new key…")
            } else {
                _pairing.value = PairingUi.Done("Paired. This tablet can now change the board's settings.")
                refreshCommandState()
            }
        } catch (error: CommandException) {
            if (error.error == "confirm_required") {
                _pairing.value = previous
                _commands.update { it.copy(message = error.message) }
            } else {
                pendingPairing = null
                _pairing.value = PairingUi.Error(error.message ?: "Pairing failed.")
            }
        } catch (error: Exception) {
            _pairing.value = PairingUi.Error("The board didn't answer: ${error.message}")
        }
    }

    fun cancelPairing() = scope.launch {
        pendingPairing = null
        pendingReset = null
        runCatching { client?.cancelPairing() }
        _pairing.value = PairingUi.Idle
    }

    fun requestReset() = scope.launch {
        val commandClient = client ?: return@launch
        _pairing.value = PairingUi.Working
        try {
            val reset = commandClient.requestReset()
            pendingReset = reset
            _pairing.value = PairingUi.AwaitingReset(reset.confirm, reset.holdMs, System.currentTimeMillis() + reset.timeoutMs)
        } catch (error: CommandException) {
            _pairing.value = PairingUi.Error(error.message ?: "Reset failed.")
        } catch (error: Exception) {
            _pairing.value = PairingUi.Error("The board didn't answer: ${error.message}")
        }
    }

    fun confirmReset() = scope.launch {
        val commandClient = client ?: return@launch
        val reset = pendingReset ?: return@launch
        _pairing.value = PairingUi.Working
        try {
            commandClient.confirmReset(reset, _commands.value.info?.devicePub)
            pendingReset = null
            _pairing.value = PairingUi.Done("All pairings on the board were cleared and its identity rotated.")
            refreshCommandState()
        } catch (error: CommandException) {
            pendingReset = null
            _pairing.value = PairingUi.Error(error.message ?: "Reset failed.")
        } catch (error: Exception) {
            _pairing.value = PairingUi.Error("The board didn't answer: ${error.message}")
        }
    }

    // ---- Calibration (firmware 0.4.0+) ---------------------------------------------------------------------------

    /** Reads the board's calibration. Returns null when the firmware has no calibration commands. */
    suspend fun refreshCalibration(): BoardCalibration? {
        val commandClient = client ?: return null
        calibrationRefreshing = true
        try {
            val info = _commands.value.info ?: commandClient.info()
            if ("cal_get" !in info.ops) {
                _calibration.value = null
                return null
            }
            return commandClient.calibration().also { _calibration.value = it }
        } finally {
            calibrationRefreshing = false
        }
    }

    /** Sends a calibration to the board (needs this tablet to be paired). [persist] stores it in the board's flash. */
    suspend fun saveCalibration(calibration: Calibration, persist: Boolean, label: String): BoardCalibration {
        val commandClient = client ?: throw CommandException("disconnected", null, "Connect the board first.")
        val info = _commands.value.info ?: commandClient.info()
        val result = commandClient.setCalibration(info.devicePub, calibration, persist)
        _calibration.value = result
        if (calibration.rateHz != _commands.value.status?.rateHz) synchronized(statsLock) { stats.resetSequence() }
        log("Calibration", "$label (revision ${result.rev}${if (result.persisted) ", stored on the board" else ", not stored"})")
        scope.launch { refreshCommandState() }
        return result
    }

    suspend fun resetCalibration(): BoardCalibration {
        val commandClient = client ?: throw CommandException("disconnected", null, "Connect the board first.")
        val info = _commands.value.info ?: commandClient.info()
        val result = commandClient.resetCalibration(info.devicePub)
        _calibration.value = result
        synchronized(statsLock) { stats.resetSequence() }
        log("Calibration", "Reset to defaults (revision ${result.rev})")
        scope.launch { refreshCommandState() }
        return result
    }

    fun dismissPairingMessage() {
        if (_pairing.value is PairingUi.Done || _pairing.value is PairingUi.Error) _pairing.value = PairingUi.Idle
    }

    fun log(title: String, detail: String = "", warning: Boolean = false) {
        _events.update { (listOf(SessionEvent(System.currentTimeMillis(), title, detail, warning)) + it).take(MAX_EVENTS) }
    }

    private data class Six(val a: Double, val b: Long, val c: Long, val d: Long, val e: Long, val f: Long)

    companion object {
        private const val TAG = "Wearables"
        private const val ACTION_PERMISSION = "com.luci.wearables.USB_PERMISSION"
        private const val READ_BUFFER = 16 * 1024
        private const val READ_TIMEOUT_MS = 250
        private const val MAX_EVENTS = 60
        private const val RECONNECT_DELAY_MS = 1_500L
        private const val SCAN_MS = 12_000L
    }
}
