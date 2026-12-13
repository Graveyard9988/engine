import copy
import unittest
from pathlib import Path

from check_inugram_boundary import BoundaryError, check_snapshot, load_snapshot, strip_comments


class InugramBoundaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.base = load_snapshot(Path(__file__).resolve().parents[2])

    def reject_change(self, field, old, new):
        snapshot = copy.deepcopy(self.base)
        self.assertIn(old, snapshot[field])
        snapshot[field] = snapshot[field].replace(old, new, 1)
        with self.assertRaises(BoundaryError):
            check_snapshot(snapshot)

    def test_current_source_guards(self):
        result = check_snapshot(self.base)
        self.assertTrue(result['sourceGuardsPass'])
        self.assertEqual(result['jniExportCount'], 71)
        self.assertFalse(result['artifactAbsenceVerified'])
        self.assertFalse(result['runtimeBootVerified'])
        self.assertTrue(result['externalBackendWired'])

    def test_external_flag_is_opt_in(self):
        self.reject_change('app', '.getOrElse(false)', '.getOrElse(true)')

    def test_external_flag_cannot_be_ignored(self):
        self.reject_change('app', ' && !externalEngines', '')

    def test_pluginless_flag_cannot_be_ignored(self):
        self.reject_change('app', '!rootProject.ext.inuPluginless && !externalEngines', '!externalEngines')

    def test_no_unconditional_cmake_configuration(self):
        self.reject_change('app', 'if (embedInuEngine) externalNativeBuild {', 'externalNativeBuild {')

    def test_shadowhook_dependency_is_gated(self):
        self.reject_change('app', 'if (embedInuEngine || externalEngines) {', 'if (true) {')

    def test_external_shadowhook_has_java_bindings(self):
        self.reject_change('app', "include 'classes.jar'", "include 'other.jar'")

    def test_pluginless_excludes_probe(self):
        self.reject_change('app', 'if (!embedInuEngine && !externalEngines) return', '')

    def test_external_profile_includes_only_arm64_probe(self):
        self.reject_change('app', 'jni/arm64-v8a/libshadowhook_nothing.so', 'jni/arm64-v8a/libshadowhook.so')

    def test_profile_switch_clears_stale_native_files(self):
        self.reject_change('app', "tasks.register('unpackShadowhook', Sync)", "tasks.register('unpackShadowhook', Copy)")

    def test_shadowhook_must_open_probe_itself(self):
        self.reject_change('runtime', 'listOf("libshadowhook.so"', 'listOf("libshadowhook_nothing.so", "libshadowhook.so"')

    def test_xposed_cannot_preload_probe(self):
        snapshot = copy.deepcopy(self.base)
        snapshot['kotlin']['platform/PluginXposed.kt'] += '\nSystem.loadLibrary("shadowhook_nothing")'
        with self.assertRaisesRegex(BoundaryError, "initialization probe"):
            check_snapshot(snapshot)

    def test_no_native_tasks_without_early_return(self):
        self.reject_change('app', 'if (!embedInuEngine) return', '')

    def test_comment_cannot_replace_early_return(self):
        self.reject_change('app', 'if (!embedInuEngine) return', '// if (!embedInuEngine) return')

    def test_rust_cannot_escape_registration_guard(self):
        snapshot = copy.deepcopy(self.base)
        snapshot['app'] = 'def rustModuleDir = file("native")\n' + snapshot['app']
        with self.assertRaises(BoundaryError):
            check_snapshot(snapshot)

    def test_buildconfig_flag_required(self):
        self.reject_change('library', '"INU_EXTERNAL_ENGINES"', '"UNUSED_FLAG"')

    def test_external_mode_keeps_host_scaffold(self):
        self.reject_change('library', 'if (rootProject.ext.inuPluginless) {', 'if (rootProject.ext.inuPluginless || externalEngines) {')

    def test_manager_fail_closed(self):
        self.reject_change('manager', ' || InuExternalRuntime.hasCandidate()', '')

    def test_engine_start_respects_capability(self):
        self.reject_change('manager', 'isSupported && InuConfig.PLUGINS_ENABLED.value', 'InuConfig.PLUGINS_ENABLED.value')

    def test_toggle_does_not_reset_unsupported_preference(self):
        self.reject_change('manager', 'if (!isSupported) return false', '')

    def test_external_mode_does_not_clear_existing_preference(self):
        self.reject_change('manager', 'if (!supportsAndroid && InuConfig.PLUGINS_ENABLED.value)', 'if (!isSupported && InuConfig.PLUGINS_ENABLED.value)')

    def test_store_loading_is_gated(self):
        self.reject_change('manager', 'if (loaded || !isSupported) return', 'if (loaded) return')

    def test_native_load_is_lazy(self):
        self.reject_change('quickjs', 'private val nativeLibrary by lazy {', 'private val nativeLibrary = run {')

    def test_native_load_requires_signed_stage(self):
        self.reject_change('runtime', 'repository.installedInuStage()', 'File("/tmp")')

    def test_no_x86_external_native_runtime(self):
        self.reject_change('runtime', 'abi != "arm64-v8a"', 'abi != "x86_64"')

    def test_crash_marker_precedes_load(self):
        self.reject_change('runtime', 'marker.createNewFile()', 'true')

    def test_boot_checks_catalog_signature_again(self):
        self.reject_change('repository', 'parseCatalog(catalog, signature, false)', 'emptyList<Entry>()')

    def test_static_native_call_skips_absent_engine(self):
        self.reject_change('quickjs', 'if (engines.isEmpty() || (BuildConfig.INU_EXTERNAL_ENGINES && !InuExternalRuntime.hasCandidate())) return null', 'if (engines.isEmpty()) return null')

    def test_native_create_requires_readiness(self):
        self.reject_change('quickjs', 'ensureLoaded()\n        this.listener = listener', 'this.listener = listener')

    def test_missing_native_export_rejected(self):
        self.reject_change('rust', 'fn Java_desu_inugram_helpers_plugins_QuickJs_nativeCreate', 'fn Java_desu_inugram_helpers_plugins_QuickJs_nativeCreateMissing')

    def test_non_plugin_native_export_rejected(self):
        snapshot = copy.deepcopy(self.base)
        snapshot['rust'] += '\npub extern "system" fn Java_org_telegram_Test_nativeUnexpected() {}\n'
        with self.assertRaises(BoundaryError):
            check_snapshot(snapshot)

    def test_comments_are_removed_but_string_contents_preserved(self):
        result = strip_comments('"https://example.invalid/a" // removed\n/* removed /* nested */ too */ val x = "/*keep*/"')
        self.assertIn('"https://example.invalid/a"', result)
        self.assertIn('"/*keep*/"', result)
        self.assertNotIn('removed', result)


if __name__ == '__main__':
    unittest.main()
