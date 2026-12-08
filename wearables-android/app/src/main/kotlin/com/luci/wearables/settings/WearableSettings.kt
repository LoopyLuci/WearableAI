package com.luci.wearables.settings

import android.app.ActivityManager
import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import com.luci.wearables.router.RouterId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Scales the app down on weak hardware. "Auto" picks Lite on low-RAM devices or under 3 GB, which includes the Fire HD
 * reference tablet's budget comfortably.
 */
enum class PerformanceProfile(val label: String, val retainedSamples: Int, val chartPoints: Int, val uiFps: Int) {
    Lite("Lite", 600, 150, 5),
    Balanced("Balanced", 1_500, 300, 10),
    Smooth("Smooth", 3_000, 500, 20);

    companion object {
        fun auto(context: Context): PerformanceProfile {
            val manager = context.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager
            val info = ActivityManager.MemoryInfo().also(manager::getMemoryInfo)
            return when {
                manager.isLowRamDevice || info.totalMem < 3L * 1024 * 1024 * 1024 -> Lite
                info.totalMem < 6L * 1024 * 1024 * 1024 -> Balanced
                else -> Smooth
            }
        }
    }
}

enum class ThemeChoice(val label: String) { System("System"), Dark("Dark"), Light("Light") }

data class SettingsState(
    val autoConnect: Boolean = true,
    val keepScreenOn: Boolean = false,
    val profileChoice: PerformanceProfile? = null,
    val effectiveProfile: PerformanceProfile = PerformanceProfile.Balanced,
    val theme: ThemeChoice = ThemeChoice.System,
    val routerOrder: List<RouterId> = listOf(RouterId.ModelMistress, RouterId.MobileAgents),
    val modelMistressEnabled: Boolean = true,
    val mobileAgentsEnabled: Boolean = true,
    val shareRawSamples: Boolean = false,
    val autoForwardShocks: Boolean = false,
    val summaryWindowSeconds: Int = 10,
    /** Report summarised motion to a paired ComputeFabric node. Off until the owner turns it on. */
    val fabricLinkEnabled: Boolean = false,
) {
    fun routerEnabled(id: RouterId) = when (id) {
        RouterId.ModelMistress -> modelMistressEnabled
        RouterId.MobileAgents -> mobileAgentsEnabled
        RouterId.OnDevice -> true
    }
}

class WearableSettings(private val prefs: SharedPreferences, private val autoProfile: PerformanceProfile) {
    private val _state = MutableStateFlow(load())
    val state: StateFlow<SettingsState> = _state.asStateFlow()
    val value: SettingsState get() = _state.value

    fun update(change: (SettingsState) -> SettingsState) {
        val next = change(_state.value).let { it.copy(effectiveProfile = it.profileChoice ?: autoProfile) }
        _state.value = next
        prefs.edit {
            putBoolean("auto_connect", next.autoConnect)
            putBoolean("keep_screen_on", next.keepScreenOn)
            putString("profile", next.profileChoice?.name)
            putString("theme", next.theme.name)
            putString("router_order", next.routerOrder.joinToString(",") { it.name })
            putBoolean("router_mm", next.modelMistressEnabled)
            putBoolean("router_ma", next.mobileAgentsEnabled)
            putBoolean("share_raw", next.shareRawSamples)
            putBoolean("auto_forward_shocks", next.autoForwardShocks)
            putInt("summary_window_s", next.summaryWindowSeconds)
            putBoolean("fabric_link", next.fabricLinkEnabled)
        }
    }

    private fun load(): SettingsState {
        val choice = prefs.getString("profile", null)?.let { name -> PerformanceProfile.entries.firstOrNull { it.name == name } }
        val order = prefs.getString("router_order", null)?.split(',')
            ?.mapNotNull { name -> RouterId.entries.firstOrNull { it.name == name && it != RouterId.OnDevice } }
            ?.takeIf { it.isNotEmpty() }
        val defaults = SettingsState()
        return SettingsState(
            autoConnect = prefs.getBoolean("auto_connect", defaults.autoConnect),
            keepScreenOn = prefs.getBoolean("keep_screen_on", defaults.keepScreenOn),
            profileChoice = choice,
            effectiveProfile = choice ?: autoProfile,
            theme = prefs.getString("theme", null)?.let { n -> ThemeChoice.entries.firstOrNull { it.name == n } } ?: defaults.theme,
            routerOrder = order ?: defaults.routerOrder,
            modelMistressEnabled = prefs.getBoolean("router_mm", true),
            mobileAgentsEnabled = prefs.getBoolean("router_ma", true),
            shareRawSamples = prefs.getBoolean("share_raw", false),
            autoForwardShocks = prefs.getBoolean("auto_forward_shocks", false),
            summaryWindowSeconds = prefs.getInt("summary_window_s", 10).coerceIn(2, 60),
            fabricLinkEnabled = prefs.getBoolean("fabric_link", defaults.fabricLinkEnabled),
        )
    }
}
