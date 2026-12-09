package com.luci.wearables.protocol

import com.luci.wearables.calibration.BoardCalibration
import com.luci.wearables.calibration.Calibration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/** A failed command: the device's error name and code (command-protocol.md, "Replies and events"), or a host-side problem. */
class CommandException(val error: String, val code: Int?, message: String) : Exception(message)

/** What the client needs from the link: write one line. The reader side calls [CommandClient.onRecord]. */
fun interface LineWriter {
    fun writeLine(line: String)
}

/** The host identity and the stored per-device pairing keys. */
interface PairingKeys {
    fun hostPrivateKey(): ByteArray
    fun keyFor(devicePub: String): ByteArray?
    fun save(devicePub: String, key: ByteArray)
    fun forget(devicePub: String)
}

data class DeviceInfo(
    val device: String,
    val firmware: String,
    val commandsVersion: Int,
    val ops: List<String>,
    val devicePub: String,
    val pairedHosts: Int,
    val pairingPersistence: String,
    val confirmMode: ConfirmMode?,
    val radios: String,
    val rng: String,
    /** The board's id (16 hex digits, the same as its USB serial number); empty before firmware 0.5.0. */
    val board: String = "",
) {
    companion object {
        fun from(result: JSONObject) = DeviceInfo(
            device = result.optString("device"),
            firmware = result.optString("firmware"),
            commandsVersion = result.optInt("commands", 1),
            ops = result.optJSONArray("ops")?.let { array -> List(array.length()) { array.optString(it) } }.orEmpty(),
            devicePub = result.optString("device_pub"),
            pairedHosts = result.optInt("paired_hosts"),
            pairingPersistence = result.optString("pairing_persistence", "ram"),
            confirmMode = ConfirmMode.fromWire(result.optString("confirm_mode", "host")),
            radios = result.optString("radios", "disabled"),
            rng = result.optString("rng", "ok"),
            board = result.optString("board", ""),
        )
    }
}

data class DeviceStatus(
    val imu: Boolean,
    val streaming: Boolean,
    val rateHz: Int,
    val samples: Long,
    val commandsReceived: Long,
    val commandsRejected: Long,
    val pairingPending: Boolean,
    val resetPending: Boolean,
    val confirmMode: ConfirmMode?,
) {
    companion object {
        fun from(result: JSONObject) = DeviceStatus(
            imu = result.optBoolean("imu"),
            streaming = result.optBoolean("stream"),
            rateHz = result.optInt("rate_hz"),
            samples = result.optLong("samples"),
            commandsReceived = result.optLong("commands_received"),
            commandsRejected = result.optLong("commands_rejected"),
            pairingPending = result.optBoolean("pairing_pending"),
            resetPending = result.optBoolean("reset_pending"),
            confirmMode = ConfirmMode.fromWire(result.optString("confirm_mode", "host")),
        )
    }
}

/** A pairing the device started. The 6-digit [code] has already been recomputed on this side and matched the device's. */
class PendingPairing(
    val devicePub: String,
    val code: String,
    val confirm: ConfirmMode,
    val holdMs: Long,
    val timeoutMs: Long,
    internal val key: ByteArray,
    internal val nonce: ByteArray,
)

class PendingReset(val confirm: ConfirmMode, val holdMs: Long, val timeoutMs: Long, internal val nonce: ByteArray)

/**
 * Host side of the v1 command channel. It matches `resp` records to commands by id, signs authenticated commands with the
 * stored pairing key and a fresh device challenge, and never lets key material reach the UI. One instance per link.
 *
 * Over a radio session ([secureSession]) the link has already proven the pairing key and every frame is authenticated and encrypted,
 * so authenticated commands carry no challenge, host or MAC of their own.
 */
class CommandClient(
    private val writer: LineWriter,
    private val keys: PairingKeys,
    private val timeoutMs: Long = DEFAULT_TIMEOUT_MS,
    private val secureSession: Boolean = false,
) {
    private val nextId = AtomicInteger(0)
    private val pending = ConcurrentHashMap<Int, CompletableDeferred<DeviceRecord.Response>>()

    /** Feed every `resp` record here. Returns true when it answered a command this client sent. */
    fun onRecord(record: DeviceRecord.Response): Boolean {
        val id = record.id.toInt()
        return pending.remove(id)?.complete(record) ?: false
    }

    /** Fails every outstanding command, e.g. when the USB link drops. */
    fun close(reason: String = "The board was disconnected.") {
        pending.values.forEach { it.completeExceptionally(CommandException("disconnected", null, reason)) }
        pending.clear()
    }

    val hostPublicKey: ByteArray get() = PairingCrypto.publicKey(keys.hostPrivateKey())

    suspend fun ping(): Long = call("ping").optLong("uptime_ms")
    suspend fun info(): DeviceInfo = DeviceInfo.from(call("info"))
    suspend fun status(): DeviceStatus = DeviceStatus.from(call("status"))

    fun isPaired(devicePub: String): Boolean = keys.keyFor(devicePub) != null

    suspend fun beginPairing(): PendingPairing {
        val hostPriv = keys.hostPrivateKey()
        val hostPub = PairingCrypto.publicKey(hostPriv)
        val result = call("pair_begin", CommandLines.Args.pairBegin(hostPub))
        val devicePubHex = result.getString("device_pub")
        val devicePub = Hex.decode(devicePubHex, 32)
        val nonce = Hex.decode(result.getString("pair_nonce"), 16)
        val expected = PairingCrypto.comparisonCode(hostPub, devicePub)
        if (!PairingCrypto.constantTimeEquals(expected, result.optString("code"))) {
            runCatching { call("pair_cancel") }
            throw CommandException("code_mismatch", null, "The board's comparison code does not match. Pairing was cancelled.")
        }
        val shared = try {
            PairingCrypto.sharedSecret(hostPriv, devicePub)
        } catch (error: IllegalArgumentException) {
            runCatching { call("pair_cancel") }
            throw CommandException("bad_key", null, "The board offered an invalid key. Pairing was cancelled.")
        }
        return PendingPairing(
            devicePub = devicePubHex,
            code = expected,
            confirm = ConfirmMode.fromWire(result.optString("confirm")) ?: ConfirmMode.Host,
            holdMs = result.optLong("hold_ms"),
            timeoutMs = result.optLong("timeout_ms"),
            key = PairingCrypto.deriveKey(shared, hostPub, devicePub),
            nonce = nonce,
        )
    }

    /** Sends `pair_confirm`; on success stores the key. In strict mode the board also needs the face-down hold first. */
    suspend fun confirmPairing(pairing: PendingPairing) {
        val auth = CommandLines.Auth(pairing.key, hostPublicKey, pairing.nonce)
        call("pair_confirm", null, auth)
        keys.save(pairing.devicePub, pairing.key)
    }

    suspend fun cancelPairing() {
        call("pair_cancel")
    }

    suspend fun setStream(devicePub: String, enabled: Boolean, rateHz: Int): JSONObject =
        authenticated(devicePub, "set_stream", CommandLines.Args.setStream(enabled, rateHz))

    suspend fun setConfirmMode(devicePub: String, mode: ConfirmMode): JSONObject =
        authenticated(devicePub, "set_confirm_mode", CommandLines.Args.confirmMode(mode))

    suspend fun unpair(devicePub: String) {
        authenticated(devicePub, "unpair", null)
        keys.forget(devicePub)
    }

    suspend fun requestReset(): PendingReset {
        val result = call("reset_pairings")
        return PendingReset(
            confirm = ConfirmMode.fromWire(result.optString("confirm")) ?: ConfirmMode.Host,
            holdMs = result.optLong("hold_ms"),
            timeoutMs = result.optLong("timeout_ms"),
            nonce = Hex.decode(result.getString("reset_nonce"), 16),
        )
    }

    /** Clears every pairing on the board and rotates its identity; the old key for [devicePub] is forgotten here too. */
    suspend fun confirmReset(reset: PendingReset, devicePub: String?) {
        call("reset_confirm", CommandLines.Args.resetConfirm(reset.nonce))
        devicePub?.let(keys::forget)
    }

    fun forgetLocal(devicePub: String) = keys.forget(devicePub)

    /** The board's calibration (firmware 0.4.0+). Read-only, so no pairing is needed. */
    suspend fun calibration(): BoardCalibration = BoardCalibration.from(call("cal_get"))

    /** Replaces the board's calibration; [persist] stores it in the board's flash. Needs a pairing. */
    suspend fun setCalibration(devicePub: String, calibration: Calibration, persist: Boolean): BoardCalibration {
        calibration.problem()?.let { throw CommandException("bad_args", -3, it) }
        return BoardCalibration.from(authenticated(devicePub, "cal_set", calibration.toArgsJson(persist)))
    }

    suspend fun resetCalibration(devicePub: String): BoardCalibration =
        BoardCalibration.from(authenticated(devicePub, "cal_reset", null))

    private suspend fun authenticated(devicePub: String, op: String, args: String?): JSONObject {
        val key = keys.keyFor(devicePub)
            ?: throw CommandException("not_paired", -1, "Pair with this board first.")
        if (secureSession) return call(op, args)
        val nonce = Hex.decode(call("challenge").getString("nonce"), 16)
        return call(op, args, CommandLines.Auth(key, hostPublicKey, nonce))
    }

    private suspend fun call(op: String, args: String? = null, auth: CommandLines.Auth? = null): JSONObject {
        val id = allocateId()
        val reply = CompletableDeferred<DeviceRecord.Response>()
        pending[id] = reply
        try {
            writer.writeLine(CommandLines.build(id, op, args, auth))
            val response = withTimeout(timeoutMs) { reply.await() }
            if (!response.ok) {
                throw CommandException(response.error.orEmpty(), response.code, describe(response.error, response.code))
            }
            return response.result ?: JSONObject()
        } finally {
            pending.remove(id)
        }
    }

    private fun allocateId(): Int {
        while (true) {
            val current = nextId.get()
            val next = if (current >= Int.MAX_VALUE - 1) 1 else current + 1
            if (nextId.compareAndSet(current, next)) return next
        }
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 3_000L

        fun describe(error: String?, code: Int?): String = when (error) {
            "not_paired" -> "This board isn't paired with this tablet yet."
            "confirm_required" -> "The board is in strict mode: hold it flat and face down, then confirm again."
            "unauthorized" -> "The board rejected the key. Forget the pairing and pair again."
            "stale_challenge" -> "The board's challenge expired. Try again."
            "busy" -> "Another pairing or reset is already waiting on the board."
            "too_many_pairings" -> "The board already remembers 4 hosts. Reset its pairings first."
            "usb_required" -> "This only works over USB."
            "usb_or_ble_required" -> "This only works over USB or Bluetooth, not Wi-Fi."
            "session_required" -> "The Bluetooth link isn't authenticated yet. Pair with the board first."
            "pair_window_closed" -> "Hold the board face down for about two seconds to open Bluetooth pairing, then try again within a minute."
            "no_pending_pairing", "no_pending_reset" -> "Nothing is waiting on the board. Start again."
            "rng_unavailable" -> "The board's random number generator failed its health check, so pairing is unavailable."
            "bad_version" -> "The board speaks a different command protocol version."
            "unknown_op" -> "The board's firmware doesn't support this command."
            "bad_args", "bad_frame", "line_too_long" -> "The board rejected a malformed command."
            "not_ready" -> "The board isn't ready for that yet."
            else -> "The board answered ${error ?: "an error"}${code?.let { " ($it)" } ?: ""}."
        }
    }
}
