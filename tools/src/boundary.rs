use super::*;
use anyhow::Result;
pub const OWNERS: [(&str, &str); 4] = [
    ("Java_desu_inugram_helpers_plugins_QuickJs_", "QuickJs.kt"),
    (
        "Java_desu_inugram_helpers_plugins_platform_PluginJvm_00024Native_",
        "platform/PluginJvm.kt",
    ),
    (
        "Java_desu_inugram_helpers_plugins_platform_PluginXposed_00024Native_",
        "platform/PluginXposed.kt",
    ),
    (
        "Java_desu_inugram_helpers_plugins_ui_NativePixels_",
        "ui/NativePixels.kt",
    ),
];
fn strip(s: &str) -> Result<String> {
    let mut b = s.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0;
    while !b.is_empty() {
        if b.starts_with(b"/*") {
            depth += 1;
            b = &b[2..];
        } else if depth > 0 {
            if b.starts_with(b"*/") {
                depth -= 1;
                b = &b[2..];
                out.push(b' ')
            } else {
                if b[0] == b'\n' {
                    out.push(b'\n')
                }
                b = &b[1..]
            }
        } else if b.starts_with(b"//") {
            b = &b[b.iter().position(|&c| c == b'\n').unwrap_or(b.len())..];
        } else if matches!(b[0], b'"' | b'\'') {
            let n = if b.starts_with(&[b[0]; 3]) { 3 } else { 1 };
            let mut pos = n;
            while pos < b.len() {
                if b[pos] == b'\\' {
                    pos = (pos + 2).min(b.len())
                } else if b[pos..].starts_with(&b[..n]) {
                    pos += n;
                    break;
                } else {
                    pos += 1
                }
            }
            out.extend(&b[..pos]);
            b = &b[pos..];
        } else {
            out.push(b[0]);
            b = &b[1..];
        }
    }
    ensure!(depth == 0, "unterminated comment");
    Ok(String::from_utf8(out)?)
}
type Sources = BTreeMap<&'static str, String>;
fn load(root: &Path) -> Result<Sources> {
    let mut src = Sources::new();
    for (k, p) in [
        ("app", "worktree/TMessagesProj_App/build.gradle"),
        ("library", "worktree/TMessagesProj/build.gradle"),
        ("manager", "src/fork/helpers/plugins/PluginManager.kt"),
        ("runtime", "src/fork/helpers/update/InuExternalRuntime.kt"),
        (
            "repository",
            "src/fork/helpers/update/EnginePackRepository.kt",
        ),
        ("cargo", "src/native/Cargo.toml"),
    ] {
        src.insert(k, fs::read_to_string(root.join(p)).context(p)?);
    }
    for (_, p) in OWNERS {
        src.insert(
            p,
            fs::read_to_string(root.join("src/fork/helpers/plugins").join(p))?,
        );
    }
    src.insert("quickjs", src["QuickJs.kt"].clone());
    src.insert(
        "rust",
        paths(&root.join("src/native/src"), "rs")?
            .into_iter()
            .map(fs::read_to_string)
            .collect::<std::io::Result<Vec<_>>>()?
            .join("\n"),
    );
    Ok(src)
}
pub fn check(root: &Path) -> Result<Value> {
    verify(&load(root)?)
}
fn verify(src: &Sources) -> Result<Value> {
    let app = &strip(&src["app"])?;
    let library = &strip(&src["library"])?;
    let manager = &strip(&src["manager"])?;
    let quickjs = &strip(&src["quickjs"])?;
    let runtime = strip(&src["runtime"])?;
    let repo = strip(&src["repository"])?;
    let hooks = strip(&src["platform/PluginXposed.kt"])?;
    for f in [app, library] {
        ensure!(
            pattern(
                r"def\s+externalEngines\s*=\s*providers\.gradleProperty\('inu\.external\.engines'\)\.map\s*\{\s*it\.toBoolean\(\)\s*\}\.getOrElse\(false\)",
                f
            ),
            "external engines must be opt-in"
        );
    }
    ensure!(
        pattern(
            r#"def\s+embedInuEngine\s*=\s*!rootProject\.ext\.inuPluginless\s*&&\s*!externalEngines"#,
            app
        ),
        "Embedded engine gate must exclude pluginless and external modes"
    );
    ensure!(
        pattern(
            r#"if\s*\(embedInuEngine\s*\|\|\s*externalEngines\)\s*\{\s*shadowhookAar\s+'com\.bytedance\.android:shadowhook:[^']+'\s*\}"#,
            app
        ),
        "ShadowHook must be scoped to plugin hosts"
    );
    ensure!(
        pattern(
            r#"if\s*\(externalEngines\)\s*\{\s*implementation files\(\{\s*zipTree\(configurations\.shadowhookAar\.singleFile\)\.matching \{ include 'classes\.jar' \}\.singleFile"#,
            app
        ),
        "External engines need the ShadowHook Java registration class"
    );
    ensure!(
        pattern(
            r#"if\s*\(rootProject\.ext\.inuPluginless\)\s*\{\s*exclude\s+'\*\*/helpers/plugins/\*\*'"#,
            library
        ),
        "Host plugin scaffold must only be excluded for pluginless, not external mode"
    );
    let builds = Regex::new(r"\bexternalNativeBuild\s*\{")?
        .find_iter(app)
        .collect::<Vec<_>>();
    ensure!(
        builds.len() == 2
            && builds
                .iter()
                .all(|m| pattern(r"if\s*\(embedInuEngine\)\s*$", &app[..m.start()])),
        "unscoped native build"
    );
    let plugins = Regex::new(r"if\s*\(!embedInuEngine\s*&&\s*!externalEngines\)\s*return\b")?
        .find(app)
        .context("missing plugin guard")?;
    let guard = Regex::new(r"if\s*\(!embedInuEngine\)\s*return\b")?
        .find(app)
        .context("missing embedded guard")?;
    let unpack = app
        .get(plugins.end()..guard.start())
        .context("out of order guards")?;
    for m in [
        "tasks.register('unpackShadowhook', Sync)",
        "android.sourceSets.main.jniLibs.srcDirs += shadowhookJniLibsDir",
        "dependsOn 'unpackShadowhook'",
    ] {
        ensure!(unpack.contains(m), "missing {m}");
    }
    ensure!(
        pattern(
            r"if\s*\(embedInuEngine\)\s*\{\s*include 'jni/\*\*/libshadowhook\.so'\s*include 'jni/\*\*/libshadowhook_nothing\.so'\s*\}\s*else\s*\{\s*include 'jni/arm64-v8a/libshadowhook_nothing\.so'\s*\}",
            unpack
        ),
        "unexpected probe filter"
    );
    for m in ["rustModuleDir", "rustJniLibsDir"] {
        ensure!(
            app.find(m).is_some_and(|n| n > guard.end()),
            "{m} escapes guard"
        );
    }
    ensure!(pattern(r#"buildConfigField\s+"boolean",\s*"INU_EXTERNAL_ENGINES",\s*externalEngines\.toString\(\)"#,library)&&library.contains("externalEngines && (rootProject.ext.inuPluginless || !inuEngineHostBuild || !inuEnginePublicKey)"),"missing external profile configuration");
    ensure!(
        pattern(
            r#"supportsAndroid\s*&&\s*\(!BuildConfig\.INU_EXTERNAL_ENGINES\s*\|\|\s*InuExternalRuntime\.hasCandidate\(\)\)"#,
            manager
        ),
        "External mode requires a candidate"
    );
    ensure!(
        pattern(
            r#"fun\s+isEngineEnabled\(\):\s*Boolean\s*=\s*isSupported\s*&&\s*InuConfig\.PLUGINS_ENABLED\.value"#,
            manager
        ),
        "Engine start must use capability gate"
    );
    ensure!(
        pattern(
            r#"fun\s+toggleEngine\(\):\s*Boolean\s*\{\s*if\s*\(!isSupported\)\s*return\s+false\s+val\s+enabled\s*=\s*InuConfig\.PLUGINS_ENABLED\.toggle\(\)"#,
            manager
        ),
        "Unsupported toggle must return before changing preference"
    );
    ensure!(
        pattern(
            r#"fun\s+init\(context:\s*Context\)\s*\{\s*if\s*\(!supportsAndroid\s*&&\s*InuConfig\.PLUGINS_ENABLED\.value\)\s*InuConfig\.PLUGINS_ENABLED\.toggle\(\)\s*if\s*\(!isEngineEnabled\(\)\)\s*return"#,
            manager
        ),
        "External mode must not clear stored plugin preference"
    );
    ensure!(
        pattern(
            r#"fun\s+ensureLoaded\(\)\s*\{\s*if\s*\(loaded\s*\|\|\s*!isSupported\)\s*return"#,
            manager
        ),
        "Plugin store load must respect capability gate"
    );
    ensure!(
        pattern(
            r#"private\s+val\s+nativeLibrary\s+by\s+lazy\s*\{\s*if\s*\(BuildConfig\.INU_EXTERNAL_ENGINES\)\s*\{\s*InuExternalRuntime\.load\s*\{\s*System\.load\(it\)\s*\}"#,
            quickjs
        ),
        "QuickJS load must be lazy and routed through trusted external runtime"
    );
    ensure!(
        pattern(r#"fun\s+ensureLoaded\(\)\s*=\s*nativeLibrary"#, quickjs),
        "Native readiness entry point missing"
    );
    ensure!(
        quickjs
            .matches("System.loadLibrary(\"inu_native\")")
            .count()
            == 1,
        "uncontrolled library load"
    );
    let start = quickjs
        .split_once("open fun start(")
        .context("missing start")?
        .1;
    ensure!(
        start
            .split_once("ptr = nativeCreate(")
            .is_some_and(|(s, _)| s.contains("ensureLoaded()")),
        "missing readiness check"
    );
    for method in ["matchMessageFilters", "matchTextEntities"] {
        ensure!(
            pattern(
                &format!(
                    r"fun\s+{method}\([^\n]*\n\s*if\s*\(engines\.isEmpty\(\)\s*\|\|\s*\(BuildConfig\.INU_EXTERNAL_ENGINES\s*&&\s*!InuExternalRuntime\.hasCandidate\(\)\)\)\s*return\s+null\s+ensureLoaded\(\)"
                ),
                quickjs
            ),
            "missing {method} guard"
        );
    }
    ensure!(
        !runtime.contains("libshadowhook_nothing")
            && !hooks.contains("shadowhook_nothing")
            && hooks.contains("InuExternalRuntime.activeHookLibraries()"),
        "unexpected probe loading"
    );
    for m in [
        r#"listOf("libshadowhook.so", "liblsplant.so")"#,
        r#"abi != (if (Process.is64Bit()) "arm64-v8a" else "armeabi-v7a")"#,
        "Build.SUPPORTED_32_BIT_ABIS",
        "Build.SUPPORTED_64_BIT_ABIS",
        "marker.createNewFile()",
        "FileOutputStream(marker).use { it.fd.sync() }",
        "BuildConfig.INU_ENGINE_PUBLIC_KEY",
        "BuildConfig.INU_ENGINE_HOST_BUILD",
    ] {
        ensure!(runtime.contains(m), "missing {m}");
    }
    let mut rest = runtime.as_str();
    for m in [
        "begin(failedBoot)",
        "repository.installedInuStage()",
        "loadLibrary(File(stage",
    ] {
        rest = rest.split_once(m).context("unsafe boot order")?.1;
    }
    for m in [
        "parseCatalog(catalog, signature, false)",
        "EnginePackIntegrity.verifyCatalog(catalog, Base64.decode(signature, Base64.DEFAULT), key)",
        "EnginePackIntegrity.copyVerified(input, output, entry.size, entry.sha256)",
    ] {
        ensure!(repo.contains(m), "missing {m}");
    }
    let cargo: toml::Table = toml::from_str(&src["cargo"])?;
    ensure!(
        cargo
            .get("package")
            .and_then(|v| v.get("name"))
            .and_then(|v| v.as_str())
            == Some("inu_native")
            && cargo
                .get("dependencies")
                .and_then(|v| v.get("rquickjs"))
                .is_some(),
        "invalid native package"
    );
    let rust = strip(&src["rust"])?;
    let mut exports = BTreeSet::new();
    for cap in Regex::new(r"\bfn\s+(Java_[A-Za-z0-9_]+)\s*(?:<|\()")?.captures_iter(&rust) {
        ensure!(
            OWNERS.iter().any(|(p, _)| cap[1].starts_with(p)) && exports.insert(cap[1].to_owned()),
            "unexpected JNI export {}",
            &cap[1]
        );
    }
    let mut counts = BTreeMap::new();
    let re = Regex::new(r"\bexternal\s+fun\s+([A-Za-z0-9_]+)\s*\(")?;
    for (p, file) in OWNERS {
        let expected = re
            .captures_iter(&strip(&src[file])?)
            .map(|c| c[1].to_owned())
            .collect::<BTreeSet<_>>();
        let actual = exports
            .iter()
            .filter_map(|n| n.strip_prefix(p).map(str::to_owned))
            .collect::<BTreeSet<_>>();
        ensure!(actual == expected, "JNI mismatch {file}");
        counts.insert(file, actual.len());
    }
    ensure!(exports.len() == 71, "expected 71 JNI exports");
    Ok(
        json!({"sourceGuardsPass":true,"jniMethodNames":counts,"jniExportCount":exports.len(),"artifactAbsenceVerified":false,"runtimeBootVerified":false,"externalBackendWired":true}),
    )
}
#[test]
fn comments() {
    assert_eq!(
        strip("\"http://url\" //comment\n/* /* nested */ */\"/**/\"")
            .unwrap()
            .trim_end(),
        "\"http://url\" \n  \"/**/\""
    );
    assert!(strip("/*").is_err());
}
#[test]
fn android_guards() -> Result<()> {
    if !android()
        .join("worktree/TMessagesProj_App/build.gradle")
        .exists()
    {
        return Ok(());
    }
    let original = load(&android())?;
    verify(&original)?;
    for (k, from, to) in [
        ("app", ".getOrElse(false)", ".getOrElse(true)"),
        ("app", " && !externalEngines", ""),
        (
            "app",
            "!rootProject.ext.inuPluginless && !externalEngines",
            "!externalEngines",
        ),
        (
            "app",
            "if (embedInuEngine) externalNativeBuild {",
            "externalNativeBuild {",
        ),
        (
            "app",
            "if (embedInuEngine || externalEngines) {",
            "if (true) {",
        ),
        ("app", "include 'classes.jar'", "include 'other.jar'"),
        ("app", "if (!embedInuEngine && !externalEngines) return", ""),
        (
            "app",
            "jni/arm64-v8a/libshadowhook_nothing.so",
            "jni/arm64-v8a/libshadowhook.so",
        ),
        (
            "app",
            "tasks.register('unpackShadowhook', Sync)",
            "tasks.register('unpackShadowhook', Copy)",
        ),
        (
            "runtime",
            "listOf(\"libshadowhook.so\"",
            "listOf(\"libshadowhook_nothing.so\", \"libshadowhook.so\"",
        ),
        ("app", "if (!embedInuEngine) return", ""),
        (
            "app",
            "if (!embedInuEngine) return",
            "// if (!embedInuEngine) return",
        ),
        ("library", "\"INU_EXTERNAL_ENGINES\"", "\"UNUSED_FLAG\""),
        (
            "library",
            "if (rootProject.ext.inuPluginless) {",
            "if (rootProject.ext.inuPluginless || externalEngines) {",
        ),
        ("manager", " || InuExternalRuntime.hasCandidate()", ""),
        (
            "manager",
            "isSupported && InuConfig.PLUGINS_ENABLED.value",
            "InuConfig.PLUGINS_ENABLED.value",
        ),
        ("manager", "if (!isSupported) return false", ""),
        (
            "manager",
            "if (!supportsAndroid && InuConfig.PLUGINS_ENABLED.value)",
            "if (!isSupported && InuConfig.PLUGINS_ENABLED.value)",
        ),
        (
            "manager",
            "if (loaded || !isSupported) return",
            "if (loaded) return",
        ),
        (
            "quickjs",
            "private val nativeLibrary by lazy {",
            "private val nativeLibrary = run {",
        ),
        (
            "runtime",
            "repository.installedInuStage()",
            "File(\"/tmp\")",
        ),
        ("runtime", "else \"armeabi-v7a\"", "else \"x86\""),
        ("runtime", "marker.createNewFile()", "true"),
        (
            "repository",
            "parseCatalog(catalog, signature, false)",
            "emptyList<Entry>()",
        ),
        (
            "quickjs",
            "if (engines.isEmpty() || (BuildConfig.INU_EXTERNAL_ENGINES && !InuExternalRuntime.hasCandidate())) return null",
            "if (engines.isEmpty()) return null",
        ),
        (
            "quickjs",
            "ensureLoaded()\n        this.listener = listener",
            "this.listener = listener",
        ),
        (
            "rust",
            "fn Java_desu_inugram_helpers_plugins_QuickJs_nativeCreate",
            "fn Java_desu_inugram_helpers_plugins_QuickJs_nativeCreateMissing",
        ),
        ("platform/PluginXposed.kt", "", "shadowhook_nothing\n"),
        ("app", "", "def rustModuleDir = file('native')\n"),
        ("rust", "", "fn Java_org_telegram_Other() {}\n"),
    ] {
        let mut s = original.clone();
        ensure!(s[k].contains(from), "missing {from}");
        s.insert(k, s[k].replacen(from, to, 1));
        ensure!(verify(&s).is_err(), "accepted {from}");
    }
    Ok(())
}
