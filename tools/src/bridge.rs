use super::*;
use anyhow::Result;
use p256::pkcs8::EncodePublicKey;
pub const RUNTIMES: &[&str] = &[
    "Lapp/exteraless/",
    "Lcom/exteragram/",
    "Lcom/chaquo/python/",
    "Ltw/nekomimi/nekogram/",
    "Lorg/mvel2/",
    "Lcom/android/dx/",
    "Lcom/android/dex/",
    "Ldesu/inugram/helpers/plugins/PythonPluginUi",
    "Ldesu/inugram/helpers/plugins/PythonMenuBridge",
    "Ldesu/inugram/helpers/plugins/PythonPluginTitles",
    "Ldesu/inugram/ui/settings/PythonEngineSettingsActivity",
    "Ldesu/inugram/ui/settings/PythonEnginePluginList",
    "Ldesu/inugram/ui/settings/PythonPluginPermissionsActivity",
    "Ldesu/inugram/ui/settings/PythonPluginSettingsActivity",
];
pub const BRIDGE: &[&str] = &[
    "Ldesu/inugram/helpers/plugins/PluginManager;",
    "Ldesu/inugram/helpers/plugins/QuickJs;",
    "Ldesu/inugram/helpers/plugins/platform/PluginXposed;",
    "Ldesu/inugram/helpers/plugins/ExternalEngines;",
    "Ldesu/inugram/helpers/plugins/ExternalPythonHost;",
    "Ldesu/inugram/helpers/plugins/PythonEngineBridge;",
    "Ldesu/inugram/ui/settings/PluginsActivity;",
    "Ldesu/inugram/helpers/update/EnginePackRepository;",
    "Ldesu/inugram/helpers/update/InuExternalRuntime;",
    "Ldesu/inugram/core/engines/EngineArchive;",
    "Ldesu/inugram/core/engines/EnginePackIntegrity;",
    "Lde/robv/android/xposed/XposedBridge;",
    "Lorg/telegram/ui/Wallet/WalletPluginFreeze;",
    "Lcom/bytedance/shadowhook/ShadowHook;",
];
pub const SUBTITLE_BRIDGE: &[&str] = &[
    "Lcom/exteragram/messenger/components/ChooseSubtitlesLayout;",
    "Lcom/exteragram/messenger/utils/VideoSubtitlesHelper;",
    "Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$LoadError;",
    "Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$SubtitleState;",
    "Lcom/exteragram/messenger/utils/VideoSubtitlesHelper$SubtitleLoadResult;",
];
const PROBES: [(&str, u64, &str); 2] = [
    (
        ARM,
        1112,
        "f2cc6a6f94d7361be915daafff1d25b7b3af34972e7308ac540982cfd608bd32",
    ),
    (
        V7,
        704,
        "6975ae37551113e93937b5f5d924378ed91b6f7d97d8f2dd8fd0851e65a1168f",
    ),
];

#[derive(Subcommand)]
pub enum Action {
    Trust {
        #[arg(long,default_value_os_t=android())]
        repo: PathBuf,
    },
    CheckBoundary {
        #[arg(long,default_value_os_t=android())]
        repo: PathBuf,
    },
    CheckPluginSyntax {
        #[arg(long,default_value_os_t=android())]
        repo: PathBuf,
    },
    PrepareHost {
        #[arg(long, default_value_os_t = android())]
        repo: PathBuf,
        #[command(flatten)]
        options: prepare_host::Options,
    },
    CheckHostApk {
        apk: PathBuf,
        #[arg(long)]
        extera: Option<PathBuf>,
        #[arg(long, requires = "extera")]
        sdk: Option<PathBuf>,
    },
}
pub fn dispatch(a: Action) -> Result<()> {
    match a {
        Action::Trust { repo } => {
            let key = catalog::trust(&repo.join("src/engine/public-key.spki"))?;
            println!(
                "Engine key SHA-256 {}",
                sha(key.to_public_key_der()?.as_bytes())
            );
        }
        Action::CheckBoundary { repo } => println!(
            "{}",
            serde_json::to_string_pretty(&boundary::check(&repo)?)?
        ),
        Action::CheckPluginSyntax { repo } => {
            let scripts = paths(&repo.join("src/native/src"), "js")?;
            ensure!(!scripts.is_empty(), "no runtime scripts found");
            for js in &scripts {
                run(Command::new("node").arg("--check").arg(js))?
            }
            println!("Checked {} JavaScript runtime files", scripts.len());
        }
        Action::PrepareHost { repo, options } => {
            prepare_host::run(&repo, options).map_err(|e| anyhow::anyhow!("{e}"))?
        }
        Action::CheckHostApk { apk, extera, sdk } => {
            let host = classes(&apk, true)?;
            if let Some(pack) = extera {
                let provider = classes(&pack, false)?;
                dependencies(&host, &provider)?;
                if let Some(sdk) = sdk {
                    let platform = sdk.join("platforms/android-36/android.jar");
                    ensure!(platform.is_file(), "Android platform 36 required");
                    run(Command::new("java")
                        .args(["-Xmx1g", "-cp"])
                        .arg(env::join_paths(
                            std::iter::once(platform).chain(jars(&sdk)?),
                        )?)
                        .arg(root().join("bridge/CheckEngineLinks.java"))
                        .arg(apk)
                        .arg(pack))?;
                }
            }
            println!(
                "Bridge present, no bundled engine, {} host classes",
                host.defs.len()
            );
        }
    }
    Ok(())
}
pub fn jars(sdk: &Path) -> Result<Vec<PathBuf>> {
    let jars = paths(&sdk.join("cmdline-tools/latest/lib"), "jar")?;
    let mut out = Vec::new();
    for p in [
        r"^smali-dexlib2-.*\.jar$",
        r"^guava-.*-jre\.jar$",
        r"^failureaccess-.*\.jar$",
    ] {
        let re = Regex::new(p)?;
        let matches: Vec<_> = jars
            .iter()
            .filter(|f| re.is_match(&f.file_name().unwrap().to_string_lossy()))
            .collect();
        ensure!(matches.len() == 1, "expected one {p}");
        out.push(matches[0].clone());
    }
    Ok(out)
}
pub fn classes(path: &Path, host: bool) -> Result<dex::Classes> {
    let mut z = zip::ZipArchive::new(fs::File::open(path)?)?;
    let mut names = BTreeSet::new();
    let mut classes = dex::Classes::default();
    for i in 0..z.len() {
        let entry = z.by_index(i)?;
        let name = entry.name().to_owned();
        ensure!(names.insert(name.clone()), "duplicate APK path");
        let mut limit = if (host && dex::is_dex(&name))
            || (!host && name.strip_prefix("dex/").is_some_and(dex::is_dex))
        {
            Some(64 * 1024 * 1024)
        } else {
            None
        };
        let mut digest = None;
        if host {
            for (abi, size, hash) in PROBES {
                if name == format!("lib/{abi}/libshadowhook_nothing.so") {
                    limit = Some(size);
                    digest = Some(hash);
                }
            }
            if digest.is_none() {
                let file = name.rsplit('/').next().unwrap();
                ensure!(
                    !name.starts_with("assets/chaquopy/")
                        && !name.ends_with(".imy")
                        && !name.ends_with(".egengine")
                        && !elf::INU.contains(&file)
                        && (!packs::PYTHON.contains(&file) || file == "libc++_shared.so"),
                    "engine bundled in APK: {name}"
                );
            }
        }
        if let Some(limit) = limit {
            let size = entry.size();
            ensure!(size <= limit, "oversized APK member");
            let mut b = Vec::new();
            entry.take(size + 1).read_to_end(&mut b)?;
            ensure!(b.len() as u64 == size, "size mismatch");
            if let Some(hash) = digest {
                ensure!(
                    size == limit && sha(&b) == hash,
                    "unexpected ShadowHook probe"
                );
            } else {
                classes.add(&b, false)?;
            }
        }
    }
    ensure!(!classes.defs.is_empty(), "no DEX classes");
    if host {
        for (abi, _, _) in PROBES {
            let prefix = format!("lib/{abi}/");
            ensure!(
                !names.iter().any(|n| n.starts_with(&prefix))
                    || names.contains(&format!("{prefix}libshadowhook_nothing.so")),
                "missing {abi} ShadowHook probe"
            );
        }
        check_host(&classes.defs)?;
    }
    Ok(classes)
}
pub fn check_host(defs: &BTreeSet<String>) -> Result<()> {
    let count = SUBTITLE_BRIDGE
        .iter()
        .filter(|s| defs.contains(**s))
        .count();
    ensure!(
        count == 0 || count == SUBTITLE_BRIDGE.len(),
        "incomplete subtitle bridge"
    );
    for name in defs {
        ensure!(
            name == "Lcom/exteragram/messenger/speech/VoiceRecognitionController;"
                || SUBTITLE_BRIDGE.contains(&name.as_str())
                || !RUNTIMES.iter().any(|s| name.starts_with(s)),
            "engine class {name}"
        );
    }
    for name in BRIDGE {
        ensure!(defs.contains(*name), "missing bridge {name}");
    }
    Ok(())
}
pub fn dependencies(host: &dex::Classes, provider: &dex::Classes) -> Result<()> {
    ensure!(
        host.defs.is_disjoint(&provider.defs),
        "duplicate engine classes"
    );
    for name in provider
        .refs
        .difference(&provider.defs)
        .filter(|s| !host.defs.contains(*s))
    {
        ensure!(
            !name.contains("$$ExternalSynthetic")
                && !RUNTIMES
                    .iter()
                    .chain(
                        [
                            "Ldesu/inugram/",
                            "Lorg/telegram/",
                            "Lde/robv/android/xposed/",
                            "Lua/lezneve/",
                            "Lorg/lsposed/",
                            "Lcom/google/gson/",
                            "Lkotlin/",
                            "Landroidx/",
                            "Lj$/"
                        ]
                        .iter()
                    )
                    .any(|p| name.starts_with(p)),
            "missing provider dependency {name}"
        );
    }
    Ok(())
}
