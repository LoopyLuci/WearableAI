package com.luci.wearables.calibration

import java.io.File

/**
 * Named calibration profiles and the host-side copy of the board's current calibration, as JSON files in the app's private
 * storage (`files/calibration`). The file format is shared with WearableAI Studio, so exported profiles import in both.
 */
class CalibrationStore(private val dir: File) {
    private val profilesDir get() = File(dir, "profiles").apply { mkdirs() }

    fun list(): List<CalibrationProfile> =
        profilesDir.listFiles { file -> file.extension == "json" }.orEmpty()
            .mapNotNull { runCatching { CalibrationProfile.parse(it.readText()) }.getOrNull() }
            .sortedBy { it.name.lowercase() }

    fun save(profile: CalibrationProfile): CalibrationProfile {
        profile.calibration.problem()?.let { throw IllegalArgumentException(it) }
        write(File(profilesDir, CalibrationProfile.safeFileName(profile.name) + ".json"), profile.toJson().toString(2))
        return profile
    }

    fun delete(name: String) {
        File(profilesDir, CalibrationProfile.safeFileName(name) + ".json").delete()
    }

    /** Parses and stores an imported profile file's text. */
    fun import(text: String): CalibrationProfile = save(CalibrationProfile.parse(text))

    fun export(name: String): String =
        File(profilesDir, CalibrationProfile.safeFileName(name) + ".json").readText()

    /** Keeps a copy of what the board reported (host-side backup). */
    fun rememberBoard(devicePub: String, calibration: Calibration) {
        if (!calibration.isValid) return
        // The board's identity key changes at every boot, so one rolling copy is kept rather than one file per key.
        val id = devicePub.filter { it.isLetterOrDigit() }.take(16)
        val notes = if (id.isEmpty()) "Last calibration read from the board" else "Last calibration read from the board (identity $id…)"
        dir.mkdirs()
        write(File(dir, "board-last.json"), CalibrationProfile("Last board calibration", calibration, notes = notes).toJson().toString(2))
    }

    private fun write(target: File, text: String) {
        val temp = File(target.parentFile, target.name + ".tmp")
        temp.writeText(text)
        if (!temp.renameTo(target)) {
            target.delete()
            check(temp.renameTo(target)) { "Could not save ${target.name}" }
        }
    }
}
