import argparse
import json
import re
import sys
import tomllib
from pathlib import Path


class BoundaryError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise BoundaryError(message)


def strip_comments(source):
    result, i = [], 0
    while i < len(source):
        if source.startswith('//', i):
            end = source.find('\n', i)
            i = len(source) if end < 0 else end
        elif source.startswith('/*', i):
            depth = 1
            i += 2
            while i < len(source) and depth:
                if source.startswith('/*', i):
                    depth += 1
                    i += 2
                elif source.startswith('*/', i):
                    depth -= 1
                    i += 2
                else:
                    if source[i] == '\n':
                        result.append('\n')
                    i += 1
            require(depth == 0, 'Unterminated source comment')
            result.append(' ')
        elif source[i] in ('"', "'"):
            quote = source[i]
            delim = quote * 3 if source.startswith(quote * 3, i) else quote
            start = i
            i += len(delim)
            while i < len(source):
                if source[i] == '\\':
                    i += 2
                elif source.startswith(delim, i):
                    i += len(delim)
                    break
                else:
                    i += 1
            result.append(source[start:i])
        else:
            result.append(source[i])
            i += 1
    return ''.join(result)


def check_gradle(app_source, library_source):
    app, library = strip_comments(app_source), strip_comments(library_source)
    property_pattern = r"providers\.gradleProperty\('inu\.external\.engines'\)\.map\s*\{\s*it\.toBoolean\(\)\s*\}\.getOrElse\(false\)"
    require(re.search(r'def\s+externalEngines\s*=\s*' + property_pattern, app), 'External-engine profile must default to false')
    require(re.search(r'def\s+embedInuEngine\s*=\s*!rootProject\.ext\.inuPluginless\s*&&\s*!externalEngines', app), 'Embedded engine gate must exclude pluginless and external modes')
    require(re.search(r"if\s*\(embedInuEngine\s*\|\|\s*externalEngines\)\s*\{\s*shadowhookAar\s+'com\.bytedance\.android:shadowhook:[^']+'\s*\}", app), 'ShadowHook must be scoped to plugin hosts')
    require(re.search(r"if\s*\(externalEngines\)\s*\{\s*implementation files\(\{\s*zipTree\(configurations\.shadowhookAar\.singleFile\)\.matching \{ include 'classes\.jar' \}\.singleFile", app), 'External engines need the ShadowHook Java registration class')
    builds = list(re.finditer(r'\bexternalNativeBuild\s*\{', app))
    require(len(builds) == 2, 'Review changed native CMake block count')
    for block in builds:
        require(re.search(r'if\s*\(embedInuEngine\)\s*$', app[:block.start()]), 'LSPlant CMake block is not embedded-only')
    plugins = re.search(r'if\s*\(!embedInuEngine\s*&&\s*!externalEngines\)\s*return\b', app)
    guard = re.search(r'if\s*\(!embedInuEngine\)\s*return\b', app)
    require(plugins and guard and plugins.end() < guard.start(), 'Missing plugin or embedded engine gate')
    unpack = app[plugins.end():guard.start()]
    require("tasks.register('unpackShadowhook', Sync)" in unpack and
            'android.sourceSets.main.jniLibs.srcDirs += shadowhookJniLibsDir' in unpack and
            "dependsOn 'unpackShadowhook'" in unpack, 'Sync ShadowHook files only for plugin-capable builds')
    require(re.search(r"if\s*\(embedInuEngine\)\s*\{\s*include 'jni/\*\*/libshadowhook\.so'\s*"
                      r"include 'jni/\*\*/libshadowhook_nothing\.so'\s*\}\s*else\s*\{\s*"
                      r"include 'jni/arm64-v8a/libshadowhook_nothing\.so'\s*\}", unpack),
            'Only the ARM64 ShadowHook initialization probe belongs in the external host')
    for marker in ('rustModuleDir', 'rustJniLibsDir'):
        positions = [match.start() for match in re.finditer(re.escape(marker), app)]
        require(positions and min(positions) > guard.end(), f'{marker} escapes native registration guard')
    require(re.search(r'def\s+externalEngines\s*=\s*' + property_pattern, library) and
            re.search(r'buildConfigField\s+"boolean",\s*"INU_EXTERNAL_ENGINES",\s*externalEngines\.toString\(\)', library),
            'Library must expose the external profile flag')
    require('externalEngines && (rootProject.ext.inuPluginless || !inuEngineHostBuild || !inuEnginePublicKey)' in library,
            'External profile must reject unconfigured or pluginless builds')
    require(re.search(r"if\s*\(rootProject\.ext\.inuPluginless\)\s*\{\s*exclude\s+'\*\*/helpers/plugins/\*\*'", library), 'Host plugin scaffold must only be excluded for pluginless, not external mode')


def check_manager(manager_source):
    source = strip_comments(manager_source)
    require(re.search(r'supportsAndroid\s*&&\s*\(!BuildConfig\.INU_EXTERNAL_ENGINES\s*\|\|\s*InuExternalRuntime\.hasCandidate\(\)\)', source), 'External mode requires a candidate')
    require(re.search(r'fun\s+isEngineEnabled\(\):\s*Boolean\s*=\s*isSupported\s*&&\s*InuConfig\.PLUGINS_ENABLED\.value', source), 'Engine start must use capability gate')
    require(re.search(r'fun\s+toggleEngine\(\):\s*Boolean\s*\{\s*if\s*\(!isSupported\)\s*return\s+false\s+val\s+enabled\s*=\s*InuConfig\.PLUGINS_ENABLED\.toggle\(\)', source), 'Unsupported toggle must return before changing preference')
    require(re.search(r'fun\s+init\(context:\s*Context\)\s*\{\s*if\s*\(!supportsAndroid\s*&&\s*InuConfig\.PLUGINS_ENABLED\.value\)\s*InuConfig\.PLUGINS_ENABLED\.toggle\(\)\s*if\s*\(!isEngineEnabled\(\)\)\s*return', source), 'External mode must not clear stored plugin preference')
    require(re.search(r'fun\s+ensureLoaded\(\)\s*\{\s*if\s*\(loaded\s*\|\|\s*!isSupported\)\s*return', source), 'Plugin store load must respect capability gate')


def check_quickjs(quickjs_source):
    source = strip_comments(quickjs_source)
    require(source.count('System.loadLibrary("inu_native")') == 1, 'Expected one controlled native engine load')
    require(re.search(r'private\s+val\s+nativeLibrary\s+by\s+lazy\s*\{\s*if\s*\(BuildConfig\.INU_EXTERNAL_ENGINES\)\s*\{\s*InuExternalRuntime\.load\s*\{\s*System\.load\(it\)\s*\}', source), 'QuickJS load must be lazy and routed through trusted external runtime')
    require(re.search(r'fun\s+ensureLoaded\(\)\s*=\s*nativeLibrary', source), 'Native readiness entry point missing')
    start = source.find('open fun start(')
    create = source.find('ptr = nativeCreate(', start)
    require(start >= 0 and create > start and 'ensureLoaded()' in source[start:create], 'Native create must follow readiness check')
    for method in ('matchMessageFilters', 'matchTextEntities'):
        match = re.search(r'fun\s+' + method + r'\([^\n]*\n\s*if\s*\(engines\.isEmpty\(\)\s*\|\|\s*\(BuildConfig\.INU_EXTERNAL_ENGINES\s*&&\s*!InuExternalRuntime\.hasCandidate\(\)\)\)\s*return\s+null\s+ensureLoaded\(\)', source)
        require(match, f'{method} must skip absent external runtime before native call')


OWNERS = {
    'Java_desu_inugram_helpers_plugins_QuickJs_': 'QuickJs.kt',
    'Java_desu_inugram_helpers_plugins_platform_PluginJvm_00024Native_': 'platform/PluginJvm.kt',
    'Java_desu_inugram_helpers_plugins_platform_PluginXposed_00024Native_': 'platform/PluginXposed.kt',
    'Java_desu_inugram_helpers_plugins_ui_NativePixels_': 'ui/NativePixels.kt',
}


def check_jni(rust_source, kotlin_sources):
    exports = re.findall(r'\bfn\s+(Java_[A-Za-z0-9_]+)\s*(?:<|\()', strip_comments(rust_source))
    require(exports and len(exports) == len(set(exports)), 'Missing or duplicate native JNI exports')
    unexpected = [name for name in exports if not any(name.startswith(prefix) for prefix in OWNERS)]
    require(not unexpected, 'Non-plugin JNI exports in Inu runtime: ' + ', '.join(unexpected))
    counts = {}
    for prefix, path in OWNERS.items():
        methods = re.findall(r'\bexternal\s+fun\s+([A-Za-z0-9_]+)\s*\(', strip_comments(kotlin_sources[path]))
        actual = {name[len(prefix):] for name in exports if name.startswith(prefix)}
        require(actual == set(methods), f'Kotlin/JNI method names disagree for {path}')
        counts[path] = len(actual)
    return counts


def load_snapshot(repo):
    root = Path(repo).resolve()
    plugin_root = root / 'src/fork/helpers/plugins'
    read = lambda path: path.read_text(encoding='utf-8')
    kotlin = {path: read(plugin_root / path) for path in OWNERS.values()}
    return {
        'app': read(root / 'worktree/TMessagesProj_App/build.gradle'),
        'library': read(root / 'worktree/TMessagesProj/build.gradle'),
        'manager': read(plugin_root / 'PluginManager.kt'),
        'quickjs': kotlin['QuickJs.kt'],
        'runtime': read(root / 'src/fork/helpers/update/InuExternalRuntime.kt'),
        'repository': read(root / 'src/fork/helpers/update/EnginePackRepository.kt'),
        'kotlin': kotlin,
        'rust': '\n'.join(read(path) for path in sorted((root / 'src/native/src').rglob('*.rs'))),
        'cargo': tomllib.loads(read(root / 'src/native/Cargo.toml')),
    }


def check_snapshot(snapshot):
    check_gradle(snapshot['app'], snapshot['library'])
    check_manager(snapshot['manager'])
    check_quickjs(snapshot['quickjs'])
    runtime = strip_comments(snapshot['runtime'])
    repo = strip_comments(snapshot['repository'])
    hooks = strip_comments(snapshot['kotlin']['platform/PluginXposed.kt'])
    require('libshadowhook_nothing' not in runtime and 'shadowhook_nothing' not in hooks and
            'listOf("libshadowhook.so", "liblsplant.so")' in runtime and
            'InuExternalRuntime.activeHookLibraries()' in hooks,
            'Let ShadowHook open its initialization probe on first use')
    require('abi != (if (Process.is64Bit()) "arm64-v8a" else "armeabi-v7a")' in runtime and
            "Build.SUPPORTED_32_BIT_ABIS" in runtime and "Build.SUPPORTED_64_BIT_ABIS" in runtime,
            'Only enable ARM engines matching the process bitness')
    require('marker.createNewFile()' in runtime and 'FileOutputStream(marker).use { it.fd.sync() }' in runtime,
            'The startup marker must be written durably')
    start = runtime.find('begin(failedBoot)')
    verify = runtime.find('repository.installedInuStage()', start)
    load = runtime.find('loadLibrary(File(stage', verify)
    require(0 <= start < verify < load, 'Persist boot marker and verify package before native loading')
    require('parseCatalog(catalog, signature, false)' in repo and
            'EnginePackIntegrity.verifyCatalog(catalog, Base64.decode(signature, Base64.DEFAULT), key)' in repo and
            'EnginePackIntegrity.copyVerified(input, output, entry.size, entry.sha256)' in repo,
            'Re-check catalog signature and native artifact at startup')
    require('BuildConfig.INU_ENGINE_PUBLIC_KEY' in runtime and 'BuildConfig.INU_ENGINE_HOST_BUILD' in runtime,
            'External mode must use build-pinned trust')
    require(snapshot['cargo']['package']['name'] == 'inu_native', 'Unexpected runtime library name')
    require('rquickjs' in snapshot['cargo']['dependencies'], 'QuickJS runtime dependency no longer matches package')
    counts = check_jni(snapshot['rust'], snapshot['kotlin'])
    return {
        'sourceGuardsPass': True,
        'jniMethodNames': counts,
        'jniExportCount': sum(counts.values()),
        'artifactAbsenceVerified': False,
        'runtimeBootVerified': False,
        'externalBackendWired': True,
    }


def main():
    parser = argparse.ArgumentParser(description='Source-only guard for the opt-in external InuGram build profile')
    parser.add_argument('--repo', type=Path, default=Path(__file__).resolve().parents[2])
    args = parser.parse_args()
    try:
        print(json.dumps(check_snapshot(load_snapshot(args.repo)), indent=2))
    except (OSError, ValueError, KeyError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
