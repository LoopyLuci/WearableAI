package com.luci.wearables

import android.app.Application
import android.content.Context
import com.luci.wearables.fabric.FabricReporter
import com.luci.wearables.fabric.FabricStore
import com.luci.wearables.fabric.ReportInput
import com.luci.wearables.router.AndroidGatewayConnector
import com.luci.wearables.router.AssistController
import com.luci.wearables.router.MobileAgentsRouter
import com.luci.wearables.router.ModelMistressRouter
import com.luci.wearables.router.OnDeviceRouter
import com.luci.wearables.router.RouterId
import com.luci.wearables.router.RouterRegistry
import com.luci.wearables.security.DevicePairingStore
import com.luci.wearables.security.KeystoreSecretBox
import com.luci.wearables.security.PackageVerifier
import com.luci.wearables.security.PrefsStore
import com.luci.wearables.service.LinkState
import com.luci.wearables.service.WearableSession
import com.luci.wearables.settings.PerformanceProfile
import com.luci.wearables.settings.WearableSettings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob

class WearablesApp : Application() {
    lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        container = AppContainer(this)
    }
}

/** Hand-wired dependencies: no DI framework, so cold start stays fast on the Fire tablet. */
class AppContainer(context: Context) {
    private val box = KeystoreSecretBox()
    val settings = WearableSettings(
        context.getSharedPreferences("settings", Context.MODE_PRIVATE),
        PerformanceProfile.auto(context),
    )
    val pairings = DevicePairingStore(PrefsStore(context.getSharedPreferences("pairings", Context.MODE_PRIVATE)), box)
    val verifier = PackageVerifier(context.packageManager)
    private val routerPrefs = PrefsStore(context.getSharedPreferences("routers", Context.MODE_PRIVATE))
    val modelMistress = ModelMistressRouter(verifier, routerPrefs, box)
    val mobileAgents = MobileAgentsRouter(verifier, AndroidGatewayConnector(context), routerPrefs, context.packageName)
    val registry = RouterRegistry(
        routers = listOf(modelMistress, mobileAgents, OnDeviceRouter()),
        order = { settings.value.routerOrder },
        enabled = { id: RouterId -> settings.value.routerEnabled(id) },
    )
    val session = WearableSession(context, settings, pairings)
    val assist = AssistController(registry, session, settings)

    /** Optional ComputeFabric link (off by default): pairing identity and the node this app reports to. */
    val fabric = FabricStore(PrefsStore(context.getSharedPreferences("fabric", Context.MODE_PRIVATE)), box)
    val fabricReporter = FabricReporter(
        store = fabric,
        enabled = { settings.value.fabricLinkEnabled },
        input = {
            val snapshot = session.telemetry.value
            if (session.link.value is LinkState.Connected) ReportInput(snapshot.summary, snapshot.rateHz, session.capabilities.value?.device) else null
        },
    ).also { it.start(CoroutineScope(SupervisorJob() + Dispatchers.IO)) }
}
