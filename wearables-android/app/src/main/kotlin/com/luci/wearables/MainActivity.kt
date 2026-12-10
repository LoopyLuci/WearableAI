package com.luci.wearables

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import com.luci.wearables.data.CsvExport
import com.luci.wearables.router.MobileAgentsGatewayContract
import com.luci.wearables.router.ModelMistressContract
import com.luci.wearables.service.LinkState
import com.luci.wearables.ui.DeepLink
import com.luci.wearables.ui.Destination
import com.luci.wearables.ui.UiActions
import com.luci.wearables.ui.WearablesRoot
import com.luci.wearables.ui.theme.WearablesTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

class MainActivity : ComponentActivity() {
    private val container by lazy { (application as WearablesApp).container }

    private val pairRouter = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val data = result.data
        val saved = result.resultCode == RESULT_OK && container.modelMistress.savePairing(
            data?.getStringExtra(ModelMistressContract.EXTRA_BASE_URL),
            data?.getStringExtra(ModelMistressContract.EXTRA_API_KEY),
        )
        Toast.makeText(this, if (saved) "Paired with ModelMistress Router" else "Pairing wasn't completed", Toast.LENGTH_SHORT).show()
        container.assist.refresh()
    }

    private val allowAgents = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val allowed = result.resultCode == RESULT_OK
        Toast.makeText(this, if (allowed) "MobileAgents allowed Wearables" else "MobileAgents wasn't allowed", Toast.LENGTH_SHORT).show()
        container.assist.refresh()
    }

    /** Screen requested by a wearableai:// link; consumed by the root once it has switched. */
    private var requested by mutableStateOf<Destination?>(null)

    private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val actions = UiActions(
            pairModelMistress = ::startRouterPairing,
            allowMobileAgents = ::requestAgentsAccess,
            openApp = ::openApp,
            shareCsv = ::shareCsv,
        )
        setContent {
            val settings by container.settings.state.collectAsStateWithLifecycle()
            WearablesTheme(settings.theme) { WearablesRoot(container, actions, requested) { requested = null } }
        }
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        lifecycleScope.launch {
            container.settings.state.combine(container.session.link) { s, link -> s.keepScreenOn && link is LinkState.Connected }
                .collect { on ->
                    if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                }
        }
        handleIntent(intent, launch = true, restored = savedInstanceState != null)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIntent(intent, launch = false, restored = false)
    }

    override fun onResume() {
        super.onResume()
        container.session.refreshDevices()
    }

    private fun handleIntent(intent: Intent?, launch: Boolean, restored: Boolean) {
        if (!restored && intent?.action == Intent.ACTION_VIEW) DeepLink.parse(intent.dataString)?.let { requested = it.destination }
        val attached = intent?.action == UsbManager.ACTION_USB_DEVICE_ATTACHED
        if (attached || (launch && container.settings.value.autoConnect)) container.session.connectBest()
    }

    private fun startRouterPairing() {
        val intent = Intent(ModelMistressContract.ACTION_PAIR).setPackage(ModelMistressContract.ROUTER_PACKAGE)
        try {
            pairRouter.launch(intent)
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(this, "ModelMistress Router isn't installed", Toast.LENGTH_SHORT).show()
        }
    }

    /** MobileAgents shows the owner which app asks (the platform's calling package) and returns RESULT_OK on Allow. */
    private fun requestAgentsAccess() {
        val intent = Intent(MobileAgentsGatewayContract.ACTION_REQUEST_ACCESS).setPackage(MobileAgentsGatewayContract.PACKAGE)
        try {
            allowAgents.launch(intent)
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(this, "This MobileAgents version can't allow other apps yet", Toast.LENGTH_SHORT).show()
        }
    }

    private fun openApp(packageName: String) {
        val launch = packageManager.getLaunchIntentForPackage(packageName)
        if (launch == null) {
            Toast.makeText(this, "That app isn't installed", Toast.LENGTH_SHORT).show()
        } else {
            startActivity(launch)
        }
    }

    private fun shareCsv() {
        lifecycleScope.launch {
            val samples = container.session.recentSamples()
            if (samples.isEmpty()) {
                Toast.makeText(this@MainActivity, "No samples to export yet", Toast.LENGTH_SHORT).show()
                return@launch
            }
            val file = withContext(Dispatchers.IO) {
                val dir = File(cacheDir, "exports").apply { mkdirs() }
                dir.listFiles()?.forEach { it.delete() }
                File(dir, "wearable-imu-${System.currentTimeMillis()}.csv").also { out ->
                    out.bufferedWriter().use { CsvExport.write(samples, it) }
                }
            }
            val uri = FileProvider.getUriForFile(this@MainActivity, "$packageName.exports", file)
            val send = Intent(Intent.ACTION_SEND)
                .setType("text/csv")
                .putExtra(Intent.EXTRA_STREAM, uri)
                .putExtra(Intent.EXTRA_SUBJECT, "Wearable IMU samples (${samples.size})")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            startActivity(Intent.createChooser(send, "Export samples"))
        }
    }
}
