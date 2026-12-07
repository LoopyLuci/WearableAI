package com.luci.wearables

import org.json.JSONObject
import java.io.File

/** The shared cross-language vectors in arp-2040/tests/vectors/command_protocol_v1.json (path set by app/build.gradle.kts). */
object Vectors {
    val json: JSONObject by lazy {
        val path = System.getProperty("arp2040.vectors") ?: error("arp2040.vectors system property is not set")
        JSONObject(File(path).readText())
    }
}
