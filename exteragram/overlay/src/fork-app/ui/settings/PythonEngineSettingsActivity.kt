package desu.inugram.ui.settings

import android.view.View
import app.exteraless.plugins.PluginsController
import org.telegram.messenger.LocaleController.getString
import org.telegram.messenger.R
import org.telegram.ui.Components.UItem
import org.telegram.ui.Components.UniversalAdapter

class PythonEngineSettingsActivity : SettingsPageActivity() {
    override fun getTitle(): CharSequence = getString(R.string.InuPluginEngineSettings)

    override fun fillItems(items: ArrayList<UItem>, adapter: UniversalAdapter) {
        items.add(mkSubPageButton(PERMISSIONS, R.drawable.msg_permissions, getString(R.string.PluginPermissions)))
        items.add(mkSubPageButton(WARNINGS, R.drawable.entiny_warning, getString(R.string.PluginWatchdogWarnings)))
        items.add(UItem.asShadow(getString(R.string.PluginWatchdogWarningsInfo)))
    }

    override fun onClick(item: UItem, view: View, position: Int, x: Float, y: Float) {
        when (item.id) {
            PERMISSIONS -> presentFragment(PythonEnginePluginList(false))
            WARNINGS -> presentFragment(PythonEnginePluginList(true))
        }
    }

    private companion object {
        const val PERMISSIONS = 1
        const val WARNINGS = 2
    }
}

private class PythonEnginePluginList(private val warnings: Boolean) : SettingsPageActivity() {
    private val controller get() = PluginsController.getInstance()
    private var pluginIds = emptyList<String>()

    override fun getTitle(): CharSequence =
        getString(if (warnings) R.string.PluginWatchdogWarnings else R.string.PluginPermissions)

    override fun fillItems(items: ArrayList<UItem>, adapter: UniversalAdapter) {
        val plugins = controller.pluginsSnapshot.sortedBy { it.displayName.lowercase() }
        pluginIds = plugins.map { it.id }
        if (plugins.isEmpty()) {
            items.add(UItem.asShadow(getString(R.string.InuPluginsEmpty)))
            return
        }
        plugins.forEachIndexed { index, plugin ->
            val row = if (warnings) {
                UItem.asCheck(index, plugin.displayName).also {
                    it.checked = !controller.watchdog.isWarningMuted(plugin.id)
                }
            } else {
                mkSubPageButton(index, R.drawable.msg_permissions, plugin.displayName)
            }
            items.add(row)
        }
        items.add(UItem.asShadow(null))
    }

    override fun onResume() {
        super.onResume()
        listView?.adapter?.update(true)
    }

    override fun onClick(item: UItem, view: View, position: Int, x: Float, y: Float) {
        val id = pluginIds.getOrNull(item.id) ?: return
        if (controller.getPlugin(id) == null) return
        if (warnings) {
            val watchdog = controller.watchdog
            watchdog.setWarningMuted(id, !watchdog.isWarningMuted(id))
            listView?.adapter?.update(true)
        } else {
            presentFragment(PythonPluginPermissionsActivity(id))
        }
    }
}
