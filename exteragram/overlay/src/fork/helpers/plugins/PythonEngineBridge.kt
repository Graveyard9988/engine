package desu.inugram.helpers.plugins

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import desu.inugram.InuConfig
import org.telegram.messenger.FileLog
import org.telegram.messenger.MessageObject
import org.telegram.messenger.NotificationCenter
import org.telegram.ui.ActionBar.ActionBarMenuItem
import org.telegram.ui.ActionBar.BaseFragment
import org.telegram.ui.ChatActivity
import org.telegram.ui.Components.ItemOptions
import desu.inugram.ui.settings.SettingsPageActivity
import java.io.File
import java.util.concurrent.ConcurrentHashMap

object PythonEngineBridge {

    data class PluginEntry(
        val id: String,
        val name: String,
        val description: String?,
        val author: String?,
        val version: String?,
        val loadError: String?,
        val hasSettings: Boolean,
        val enabled: Boolean,
        val pinned: Boolean,
        val icon: String? = null,
    )

    @JvmStatic
    fun exteraIconSpec(raw: String?): String? {
        val s = raw?.trim().orEmpty()
        if (s.startsWith("inu://") || s.startsWith("tg://")) return s
        val slash = s.lastIndexOf('/')
        if (slash <= 0) return null
        val idx = s.substring(slash + 1).trim().toIntOrNull()?.takeIf { it >= 0 } ?: return null
        return "tg://addstickers?set=${Uri.encode(s.substring(0, slash))}&idx=$idx"
    }

    class HookResult(
        @JvmField val isCancel: Boolean,
        @JvmField val value: Any?
    ) {
        @Suppress("UNCHECKED_CAST")
        fun <T> replacement(type: Class<T>): T? =
            if (!isCancel && type.isInstance(value)) type.cast(value) else null

        companion object {
            @JvmField
            val DEFAULT = HookResult(false, null)
        }
    }

    private val hookNames = ConcurrentHashMap<Class<*>, String>()

    private val controllerType by lazy { resolvePythonClass("app.exteraless.plugins.PluginsController") }
    private val installHelper by lazy { resolvePythonClass("app.exteraless.plugins.PluginInstallHelper") }
    private val intentsDispatcher by lazy { resolvePythonClass("app.exteraless.plugins.intents.IntentsDispatcher") }
    private val filesController by lazy { resolvePythonClass("app.exteraless.plugins.files.FilesControllerJava") }
    private val databaseAccess by lazy {
        resolvePythonClass("app.exteraless.plugins.PluginSinkGate").getMethod("allowDatabaseAccess")
    }

    private class ResultAccess(val type: Class<*>) {
        val cancel = type.getMethod("isCancel")
        val strategy = type.getField("strategy")
        val value = type.getField("value")
    }

    @Volatile
    private var resultAccess: ResultAccess? = null

    @JvmStatic
    fun available(): Boolean = InuConfig.PYTHON_PLUGINS.value && controller() != null

    @JvmStatic
    fun createSettingsActivity(): SettingsPageActivity? = try {
        resolvePythonClass("desu.inugram.helpers.plugins.PythonPluginUi")
            .getMethod("createActivity").invoke(null) as? SettingsPageActivity
    } catch (t: Throwable) {
        FileLog.e(t)
        null
    }

    @JvmStatic
    fun init(context: Context) {
        try {
            controller()?.let { it.javaClass.getMethod("init", Context::class.java).invoke(it, context) }
        } catch (t: Throwable) {
            FileLog.e(t)
        }
        setDeveloperMode(InuConfig.PLUGINS_DEV_MODE.value)
        setCompactView(InuConfig.PLUGINS_COMPACT_LIST.value)
        observeUpdates()
    }

    @JvmStatic
    fun onAppEvent(event: String) {
        if (event == "app_start") return
        invokeController("executeOnAppEvent", arrayOf(String::class.java), arrayOf(event))
    }

    @JvmStatic
    fun setEngineEnabled(enabled: Boolean) {
        if (enabled) InuConfig.PYTHON_PLUGINS.value = true
        invokeController("setEngineEnabled", arrayOf(Boolean::class.javaPrimitiveType), arrayOf(enabled))
        if (!enabled) InuConfig.PYTHON_PLUGINS.value = false
    }

    @JvmStatic
    fun isEngineEnabled(): Boolean {
        if (!InuConfig.PYTHON_PLUGINS.value) return false
        val c = controller() ?: return false
        return try {
            c.javaClass.getMethod("isEngineEnabled").invoke(c) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun setDeveloperMode(enabled: Boolean) {
        invokeController("setDeveloperMode", arrayOf(Boolean::class.javaPrimitiveType), arrayOf(enabled))
    }

    @JvmStatic
    fun setCompactView(enabled: Boolean) {
        invokeController("setCompactView", arrayOf(Boolean::class.javaPrimitiveType), arrayOf(enabled))
    }

    @JvmStatic
    fun setSafeMode(enabled: Boolean) {
        invokeController("setSafeMode", arrayOf(Boolean::class.javaPrimitiveType), arrayOf(enabled))
    }

    @JvmStatic
    fun syncSafeMode(enabled: Boolean) {
        if (!InuConfig.PYTHON_PLUGINS.value) return
        val c = controller() ?: return
        try {
            val current = c.javaClass.getMethod("isSafeMode").invoke(c) as? Boolean ?: false
            if (current != enabled) {
                c.javaClass.getMethod("restart", Boolean::class.javaPrimitiveType).invoke(c, enabled)
            }
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }

    private class PluginFields(val type: Class<*>) {
        private val id = type.getField("id")
        private val name = type.getField("name")
        private val description = type.getField("description")
        private val author = type.getField("author")
        private val version = type.getField("version")
        private val loadError = type.getField("loadError")
        private val hasSettings = type.getField("hasSettings")
        private val enabled = type.getField("enabled")
        private val icon = runCatching { type.getField("icon") }.getOrNull()

        fun read(plugin: Any, controller: ControllerAccess): PluginEntry? {
            val key = id.get(plugin) as? String ?: return null
            return PluginEntry(
                id = key,
                name = name.get(plugin) as? String ?: key,
                description = description.get(plugin) as? String,
                author = author.get(plugin) as? String,
                version = version.get(plugin) as? String,
                loadError = loadError.get(plugin) as? String,
                hasSettings = hasSettings.getBoolean(plugin),
                enabled = enabled.getBoolean(plugin),
                pinned = controller.pinned.invoke(null, key) == true,
                icon = icon?.get(plugin) as? String,
            )
        }
    }

    @Volatile
    private var pluginFields: PluginFields? = null

    @JvmStatic
    fun plugins(): List<PluginEntry> {
        val controller = controllerApi() ?: return emptyList()
        return try {
            val values = controller.snapshot.invoke(controller.instance) as? Iterable<*> ?: return emptyList()
            values.mapNotNull { plugin ->
                if (plugin == null) return@mapNotNull null
                val fields = pluginFields?.takeIf { it.type === plugin.javaClass }
                    ?: PluginFields(plugin.javaClass).also { pluginFields = it }
                fields.read(plugin, controller)
            }.sortedWith(compareByDescending<PluginEntry> { it.pinned }.thenBy { it.name.lowercase() })
        } catch (t: Throwable) {
            FileLog.e(t)
            emptyList()
        }
    }

    private const val PY_PREFIX = "py:"
    private val mirrorCache = ConcurrentHashMap<String, Plugin>()
    private val settingsIds = ConcurrentHashMap.newKeySet<String>()
    private val pinnedIds = ConcurrentHashMap.newKeySet<String>()

    private val PY_GRANTS = mapOf(
        "messages.read" to listOf("account.read", "onUpdate"),
        "messages.send" to listOf("account.write", "interceptSendMessage"),
        "network" to listOf("fetch"),
        "files" to listOf("fs", "unsafe.fs"),
        "intents" to listOf("openUrl"),
        "hooks" to listOf("unsafe.xposed"),
        "native" to listOf("unsafe.jvm"),
    )

    private val updatesDelegate = object : NotificationCenter.NotificationCenterDelegate {
        override fun didReceivedNotification(id: Int, account: Int, vararg args: Any?) {
            if (id == NotificationCenter.pluginsUpdated) changed()
        }
    }

    @JvmStatic
    fun observeUpdates() {
        NotificationCenter.getGlobalInstance().removeObserver(updatesDelegate, NotificationCenter.pluginsUpdated)
        NotificationCenter.getGlobalInstance().addObserver(updatesDelegate, NotificationCenter.pluginsUpdated)
    }

    private fun changed() {
        mirrors()
        PluginManager.notifyChanged()
    }

    private val PY_DISPLAY = mapOf(
        "messages.read" to "account.read",
        "messages.send" to "account.write",
        "network" to "fetch",
        "files" to "unsafe.fs",
        "intents" to "openUrl",
        "hooks" to "unsafe.xposed",
        "native" to "unsafe.jvm",
    )

    @JvmStatic
    fun grantDisplayToken(key: String): String? = PY_DISPLAY[key]

    @JvmStatic
    fun isPython(plugin: Plugin): Boolean = plugin.id.startsWith(PY_PREFIX)

    private fun pyId(plugin: Plugin): String = plugin.id.removePrefix(PY_PREFIX)

    @JvmStatic
    fun hasSettings(plugin: Plugin): Boolean = isPython(plugin) && settingsIds.contains(pyId(plugin))

    @JvmStatic
    fun isPinned(plugin: Plugin): Boolean = pinnedIds.contains(pyId(plugin))

    private fun grantsFor(id: String): List<String> = try {
        val cls = resolvePythonClass("app.exteraless.plugins.PluginPermissions")
        val keys = cls.getMethod("getEffective", String::class.java).invoke(null, id) as? Collection<*>
        keys.orEmpty().filterIsInstance<String>().flatMap { PY_GRANTS[it].orEmpty() }.distinct()
    } catch (t: Throwable) {
        FileLog.e(t)
        emptyList()
    }

    @JvmStatic
    fun mirrors(): List<Plugin> {
        if (!available()) return emptyList()
        val order = InuConfig.PYTHON_PLUGIN_ORDER.value.lineSequence().withIndex().associate { it.value to it.index }
        val entries = plugins().sortedBy { order[it.id] ?: Int.MAX_VALUE }
        val live = HashSet<String>()
        val result = entries.map { entry ->
            val key = PY_PREFIX + entry.id
            live.add(key)
            val manifest = desu.inugram.core.plugins.PluginManifest(
                name = entry.name,
                author = entry.author?.takeIf { it.isNotBlank() },
                declaredId = entry.id.takeIf { id -> id.isNotEmpty() && id.none { it.isWhitespace() || it.isISOControl() } },
                version = entry.version?.takeIf { it.isNotBlank() },
                description = entry.description?.takeIf { it.isNotBlank() },
                localizedDescriptions = emptyMap(),
                icon = exteraIconSpec(entry.icon),
                grants = grantsFor(entry.id),
                pluginApi = null,
                platform = null,
                raw = emptyMap(),
            )
            val plugin = mirrorCache.getOrPut(key) { Plugin(key, File(entry.id), "", manifest) }
            plugin.manifest = manifest
            plugin.enabled = entry.enabled
            plugin.failure = entry.loadError?.takeIf { it.isNotBlank() }?.let { PluginFailure(PluginFailure.Site.LOAD, it) }
            if (entry.hasSettings) settingsIds.add(entry.id) else settingsIds.remove(entry.id)
            if (entry.pinned) pinnedIds.add(entry.id) else pinnedIds.remove(entry.id)
            plugin
        }
        mirrorCache.keys.retainAll(live)
        return result
    }

    fun setOrder(plugins: List<Plugin>) {
        if (plugins.isEmpty() || plugins.any { !isPython(it) }) return
        InuConfig.PYTHON_PLUGIN_ORDER.value = plugins.joinToString("\n") { pyId(it) }
    }

    fun openSource(plugin: Plugin, fragment: BaseFragment) {
        org.telegram.messenger.Utilities.globalQueue.postRunnable {
            val source = runCatching {
                val controller = controller() ?: return@runCatching null
                val actual = controller.javaClass.getMethod("getPlugin", String::class.java)
                    .invoke(controller, pyId(plugin)) ?: return@runCatching null
                val path = actual.javaClass.getField("path").get(actual) as? String ?: return@runCatching null
                val directory = controller.javaClass.getMethod("getPluginsDir").invoke(controller) as File
                val file = File(path).canonicalFile
                if (file.parentFile != directory.canonicalFile) return@runCatching null
                if (file.extension.lowercase() !in setOf("py", "plugin")) return@runCatching null
                EntinyScanner.readSource(file)
            }.getOrNull()
            org.telegram.messenger.AndroidUtilities.runOnUIThread {
                val context = fragment.context ?: return@runOnUIThread
                if (source == null) {
                    org.telegram.ui.Components.BulletinFactory.of(fragment)
                        .createErrorBulletin(org.telegram.messenger.LocaleController.getString(org.telegram.messenger.R.string.InuPluginsErrorRead)).show()
                } else {
                    fragment.showDialog(desu.inugram.ui.settings.PluginTextSheet.createForSource(context, plugin.manifest.name, source, "python"))
                }
            }
        }
    }

    @JvmStatic
    fun setEnabled(plugin: Plugin, enabled: Boolean) {
        setPluginEnabled(pyId(plugin), enabled) { changed() }
    }

    @JvmStatic
    fun reload(plugin: Plugin) {
        reloadPlugin(pyId(plugin)) { changed() }
    }

    @JvmStatic
    fun remove(plugin: Plugin) {
        deletePlugin(pyId(plugin)) { changed() }
    }

    @JvmStatic
    fun openSettings(plugin: Plugin, fragment: BaseFragment) = openPluginSettings(pyId(plugin), fragment)

    @JvmStatic
    fun openPermissions(plugin: Plugin, fragment: BaseFragment) = openPluginPermissions(pyId(plugin), fragment)

    @JvmStatic
    fun togglePinned(plugin: Plugin) {
        setPluginPinned(pyId(plugin), !isPinned(plugin))
        changed()
    }

    @JvmStatic
    fun setPluginEnabled(id: String, enabled: Boolean, onDone: (String?) -> Unit) {
        val c = controller() ?: return onDone(id)
        try {
            val callback = org.telegram.messenger.Utilities.Callback<String> { error -> onDone(error) }
            c.javaClass.getMethod(
                "setPluginEnabled", String::class.java, Boolean::class.javaPrimitiveType,
                org.telegram.messenger.Utilities.Callback::class.java,
            ).invoke(c, id, enabled, callback)
        } catch (t: Throwable) {
            FileLog.e(t)
            onDone(t.message ?: id)
        }
    }

    @JvmStatic
    fun reloadPlugin(id: String, onDone: () -> Unit) {
        val c = controller() ?: return onDone()
        try {
            c.javaClass.getMethod("reloadPlugin", String::class.java, Runnable::class.java)
                .invoke(c, id, Runnable { onDone() })
        } catch (t: Throwable) {
            FileLog.e(t)
            onDone()
        }
    }

    @JvmStatic
    fun deletePlugin(id: String, onDone: (String?) -> Unit) {
        val c = controller() ?: return onDone(id)
        try {
            val callback = org.telegram.messenger.Utilities.Callback<String> { error -> onDone(error) }
            c.javaClass.getMethod("deletePlugin", String::class.java, org.telegram.messenger.Utilities.Callback::class.java)
                .invoke(c, id, callback)
        } catch (t: Throwable) {
            FileLog.e(t)
            onDone(t.message ?: id)
        }
    }

    @JvmStatic
    fun setPluginPinned(id: String, pinned: Boolean) {
        try {
            getControllerClass()?.getMethod("setPluginPinned", String::class.java, Boolean::class.javaPrimitiveType)
                ?.invoke(null, id, pinned)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }

    fun openEngineSettings(fragment: BaseFragment) {
        try {
            resolvePythonClass("desu.inugram.helpers.plugins.PythonPluginUi")
                .getMethod("openEngineSettings", BaseFragment::class.java)
                .invoke(null, fragment)
        } catch (error: ReflectiveOperationException) {
            FileLog.e(error)
        }
    }

    @JvmStatic
    fun openPluginSettings(id: String, fragment: BaseFragment) {
        try {
            resolvePythonClass("desu.inugram.helpers.plugins.PythonPluginUi")
                .getMethod("openPluginSettingsById", String::class.java, BaseFragment::class.java)
                .invoke(null, id, fragment)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }

    @JvmStatic
    fun openPluginPermissions(id: String, fragment: BaseFragment) {
        try {
            resolvePythonClass("desu.inugram.helpers.plugins.PythonPluginUi")
                .getMethod("openPermissions", BaseFragment::class.java, String::class.java)
                .invoke(null, fragment, id)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }


    @JvmStatic
    fun handleFileTap(activity: Activity?, name: String, file: File): Boolean {
        if (activity == null || name.endsWith(".py", true) || !available()) return false
        return try {
            val cls = getInstallHelperClass() ?: return false
            val method = cls.getMethod("handleFileTap", Activity::class.java, String::class.java, File::class.java)
            method.invoke(null, activity, name, file) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun handleMessageTap(activity: Activity?, message: MessageObject?): Boolean {
        if (!available()) return false
        if (activity == null || message == null) return false
        return try {
            val cls = getInstallHelperClass() ?: return false
            val m = cls.getMethod("handleMessageTap", Activity::class.java, MessageObject::class.java)
            m.invoke(null, activity, message) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun handleViewIntent(activity: Activity?, uri: Uri?): Boolean {
        if (!available()) return false
        if (activity == null || uri == null) return false
        return try {
            val cls = getInstallHelperClass() ?: return false
            val m = cls.getMethod("handleViewIntent", Activity::class.java, Uri::class.java)
            m.invoke(null, activity, uri) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun isSettingsLink(path: String?, uri: Uri?): Boolean {
        if (!available() || path == null || uri == null) return false
        val isOurHost = "entinysettings".equals(path, ignoreCase = true) ||
                "entinygram".equals(path, ignoreCase = true) ||
                "inugram".equals(path, ignoreCase = true)
        val p = uri.getQueryParameter("p")
        if (isOurHost && !p.isNullOrEmpty()) return true
        return try {
            val cls = getControllerClass() ?: return false
            val m = cls.getMethod("isSettingsLink", String::class.java, Uri::class.java)
            m.invoke(null, path, uri) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun openSettingsLink(uri: Uri?) {
        if (!InuConfig.PYTHON_PLUGINS.value || uri == null) return
        try {
            val cls = getControllerClass() ?: return
            val m = cls.getMethod("openSettingsLink", Uri::class.java)
            m.invoke(null, uri)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }


    @JvmStatic
    fun hasIntentHandlers(): Boolean {
        if (!InuConfig.PYTHON_PLUGINS.value) return false
        return try {
            val cls = getIntentsDispatcherClass() ?: return false
            cls.getMethod("hasHandlers").invoke(null) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @Suppress("UNCHECKED_CAST")
    @JvmStatic
    fun buildIntentContext(intent: Intent?, account: Int, fromIntent: Boolean): Any? {
        if (!InuConfig.PYTHON_PLUGINS.value) return null
        return try {
            val cls = getIntentsDispatcherClass() ?: return null
            val m = cls.getMethod("buildIntentContext", Intent::class.java, Int::class.javaPrimitiveType, Boolean::class.javaPrimitiveType)
            m.invoke(null, intent, account, fromIntent)
        } catch (t: Throwable) {
            FileLog.e(t)
            null
        }
    }

    @Suppress("UNCHECKED_CAST")
    @JvmStatic
    fun buildUriContext(uri: Uri?, account: Int, fromIntent: Boolean): Any? {
        if (!InuConfig.PYTHON_PLUGINS.value) return null
        return try {
            val cls = getIntentsDispatcherClass() ?: return null
            val m = cls.getMethod("buildUriContext", Uri::class.java, Int::class.javaPrimitiveType, Boolean::class.javaPrimitiveType)
            m.invoke(null, uri, account, fromIntent)
        } catch (t: Throwable) {
            FileLog.e(t)
            null
        }
    }

    @Suppress("UNCHECKED_CAST")
    @JvmStatic
    fun dispatchIntentBefore(context: Any?): Boolean {
        if (!InuConfig.PYTHON_PLUGINS.value || context == null) return false
        return try {
            val cls = getIntentsDispatcherClass() ?: return false
            val m = cls.getMethod("dispatchBefore", Map::class.java)
            m.invoke(null, context) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @Suppress("UNCHECKED_CAST")
    @JvmStatic
    fun dispatchIntentAfter(context: Any?) {
        if (!InuConfig.PYTHON_PLUGINS.value || context == null) return
        try {
            val cls = getIntentsDispatcherClass() ?: return
            val m = cls.getMethod("dispatchAfter", Map::class.java)
            m.invoke(null, context)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }


    @JvmStatic
    fun allowDatabaseAccess(): Boolean {
        if (!InuConfig.PYTHON_PLUGINS.value) return true
        return try {
            if (!pythonProviderAvailable()) return true
            databaseAccess.invoke(null) as? Boolean ?: true
        } catch (t: Throwable) {
            FileLog.e(t)
            true
        }
    }

    @JvmStatic
    fun hookName(obj: Any?): String {
        if (obj == null) return ""
        val cls = obj.javaClass
        var name = hookNames[cls]
        if (name == null) {
            name = cls.simpleName
            hookNames[cls] = name
        }
        return name
    }

    private class ControllerAccess(val instance: Any) {
        private val type = instance.javaClass
        private val accountType = Integer.TYPE
        private val nameType = String::class.java
        private val valueType = Any::class.java

        val snapshot by lazy { type.getMethod("getPluginsSnapshot") }
        val pinned by lazy { type.getMethod("isPluginPinned", nameType) }
        val hasSend by lazy { type.getMethod("hasSendMessageHooks") }
        val hasRequest by lazy { type.getMethod("hasAnyRequestHooks") }
        val hasContainer by lazy { type.getMethod("hasAnyUpdatesContainerHooks") }
        val hasUpdate by lazy { type.getMethod("hasAnyUpdateHooks") }
        val send by lazy { type.getMethod("executeOnSendMessageHook", accountType, valueType) }
        val preRequest by lazy { type.getMethod("executePreRequestHook", accountType, nameType, valueType) }
        val postRequest by lazy { type.getMethod("executePostRequestHook", accountType, nameType, valueType, valueType) }
        val container by lazy { type.getMethod("executeOnUpdatesHook", accountType, nameType, valueType) }
        val update by lazy { type.getMethod("executeOnUpdateHook", accountType, nameType, valueType) }
    }

    @Volatile
    private var controllerAccess: ControllerAccess? = null

    private inline fun <T> withHooks(fallback: T, action: ControllerAccess.() -> T): T {
        if (!InuConfig.PYTHON_PLUGINS.value) return fallback
        val hooks = controllerApi() ?: return fallback
        return try {
            hooks.action()
        } catch (t: Throwable) {
            FileLog.e(t)
            fallback
        }
    }

    @JvmStatic
    fun hasSendMessageHooks() = withHooks(false) { hasSend.invoke(instance) == true }

    @JvmStatic
    fun hasAnyRequestHooks() = withHooks(false) { hasRequest.invoke(instance) == true }

    @JvmStatic
    fun hasAnyUpdatesContainerHooks() = withHooks(false) { hasContainer.invoke(instance) == true }

    @JvmStatic
    fun hasAnyUpdateHooks() = withHooks(false) { hasUpdate.invoke(instance) == true }

    @JvmStatic
    fun executeOnSendMessageHook(account: Int, params: Any?) = withHooks(HookResult.DEFAULT) {
        unwrapHookResult(send.invoke(instance, account, params))
    }

    @JvmStatic
    fun executePreRequestHook(account: Int, name: String, request: Any?) = withHooks(HookResult.DEFAULT) {
        unwrapHookResult(preRequest.invoke(instance, account, name, request))
    }

    @JvmStatic
    fun executePostRequestHook(account: Int, name: String, response: Any?, error: Any?) = withHooks(HookResult.DEFAULT) {
        unwrapHookResult(postRequest.invoke(instance, account, name, response, error))
    }

    @JvmStatic
    fun executeOnUpdatesHook(account: Int, name: String, updates: Any?) = withHooks(HookResult.DEFAULT) {
        unwrapHookResult(container.invoke(instance, account, name, updates))
    }

    @JvmStatic
    fun executeOnUpdateHook(account: Int, name: String, update: Any?) = withHooks(HookResult.DEFAULT) {
        unwrapHookResult(this.update.invoke(instance, account, name, update))
    }

    @JvmStatic
    fun dispatchOpenFile(
        file: File?, fileName: String?, mimeType: String?,
        message: MessageObject?, activity: Activity?, parentFragment: Any?, account: Int
    ): Boolean {
        if (!InuConfig.PYTHON_PLUGINS.value || file == null || fileName == null) return false
        return try {
            val cls = getFilesControllerClass() ?: return false
            val m = cls.getMethod(
                "dispatchOpenFile",
                File::class.java, String::class.java, String::class.java,
                MessageObject::class.java, Activity::class.java,
                org.telegram.ui.ActionBar.BaseFragment::class.java, Int::class.javaPrimitiveType
            )
            m.invoke(null, file, fileName, mimeType, message, activity, parentFragment, account) as? Boolean ?: false
        } catch (t: Throwable) {
            FileLog.e(t)
            false
        }
    }

    @JvmStatic
    fun fillMessageMenu(items: ArrayList<CharSequence>, options: ArrayList<Int>, icons: ArrayList<Int>, activity: ChatActivity, message: MessageObject) {
        invokeMenu("fillMessageMenu", arrayOf(ArrayList::class.java, ArrayList::class.java, ArrayList::class.java, ChatActivity::class.java, MessageObject::class.java), arrayOf(items, options, icons, activity, message))
    }

    @JvmStatic
    fun handleMessageMenuOption(option: Int, activity: ChatActivity, message: MessageObject): Boolean =
        invokeMenu("handleMessageMenuOption", arrayOf(Int::class.javaPrimitiveType, ChatActivity::class.java, MessageObject::class.java), arrayOf(option, activity, message)) as? Boolean ?: false

    @JvmStatic
    fun addActionMenu(fragment: BaseFragment, header: ActionBarMenuItem) {
        invokeMenu("addActionMenu", arrayOf(BaseFragment::class.java, ActionBarMenuItem::class.java), arrayOf(fragment, header))
    }

    @JvmStatic
    fun handleActionMenuOption(option: Int, fragment: BaseFragment?, account: Int, dialogId: Long): Boolean =
        invokeMenu("handleActionMenuOption", arrayOf(Int::class.javaPrimitiveType, BaseFragment::class.java, Int::class.javaPrimitiveType, Long::class.javaPrimitiveType), arrayOf(option, fragment, account, dialogId)) as? Boolean ?: false

    @JvmStatic
    fun addGlobalMenu(fragment: BaseFragment, menu: ItemOptions) {
        invokeMenu("addGlobalMenu", arrayOf(BaseFragment::class.java, ItemOptions::class.java), arrayOf(fragment, menu))
    }

    private fun invokeMenu(method: String, types: Array<Class<*>?>, args: Array<Any?>): Any? {
        if (!pythonProviderAvailable() || !InuConfig.PYTHON_PLUGINS.value) return null
        return try {
            resolvePythonClass("desu.inugram.helpers.plugins.PythonMenuBridge").getMethod(method, *types).invoke(null, *args)
        } catch (t: Throwable) {
            FileLog.e(t)
            null
        }
    }


    private fun invokeController(method: String, types: Array<Class<*>?>, args: Array<Any?>) {
        if (!InuConfig.PYTHON_PLUGINS.value && method !in setOf("init", "setEngineEnabled", "setDeveloperMode", "setCompactView", "setSafeMode")) return
        try {
            val c = controller() ?: return
            c.javaClass.getMethod(method, *types).invoke(c, *args)
        } catch (t: Throwable) {
            FileLog.e(t)
        }
    }

    private fun controller(): Any? = controllerApi()?.instance

    private fun controllerApi(): ControllerAccess? {
        controllerAccess?.let { return it }
        return try {
            val cls = getControllerClass() ?: return null
            val instance = cls.getMethod("getInstance").invoke(null) ?: return null
            ControllerAccess(instance).also { controllerAccess = it }
        } catch (t: Throwable) {
            null
        }
    }

    private inline fun providerClass(load: () -> Class<*>): Class<*>? {
        if (!pythonProviderAvailable()) return null
        return try {
            load()
        } catch (t: Throwable) {
            FileLog.e(t)
            null
        }
    }

    private fun getControllerClass() = providerClass { controllerType }
    private fun getInstallHelperClass() = providerClass { installHelper }
    private fun getIntentsDispatcherClass() = providerClass { intentsDispatcher }
    private fun getFilesControllerClass() = providerClass { filesController }

    private fun unwrapHookResult(result: Any?): HookResult {
        if (result == null) return HookResult.DEFAULT
        return try {
            val access = resultAccess?.takeIf { it.type === result.javaClass }
                ?: ResultAccess(result.javaClass).also { resultAccess = it }
            val isCancel = access.cancel.invoke(result) as? Boolean ?: false
            val strategy = access.strategy.get(result)?.toString()
            val value = if (strategy == "MODIFY" || strategy == "MODIFY_FINAL") access.value.get(result) else null
            HookResult(isCancel, value)
        } catch (t: Throwable) {
            FileLog.e(t)
            HookResult.DEFAULT
        }
    }
}
