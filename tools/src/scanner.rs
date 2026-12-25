use super::*;
use anyhow::Result;
#[derive(Subcommand)]
pub enum Action {
    CheckVersion {
        version: String,
    },
    Publish {
        abi: String,
        digest: String,
    },
    #[command(about = "Sign the index that offers a released scanner to installed apps")]
    Sign {
        version: String,
        dist: PathBuf,
    },
    #[command(about = "Post a signed scanner index to Telegram")]
    Announce {
        index: PathBuf,
    },
    Build {
        #[arg(long, default_value_t = 26)]
        api: u32,
        #[arg(long)]
        refresh_lock: bool,
        #[arg(
            long,
            value_delimiter = ',',
            default_value = "arm64-v8a,armeabi-v7a,x86_64"
        )]
        abis: Vec<String>,
    },
}
pub fn dispatch(a: Action) -> Result<()> {
    match a {
        Action::CheckVersion { version } => {
            ensure!(
                pattern(r"^[0-9]+\.[0-9]+\.[0-9]+$", &version),
                "invalid scanner version"
            );
            for file in ["scanner/Cargo.toml", "scanner/android/jni/Cargo.toml"] {
                let t: toml::Table = toml::from_str(&fs::read_to_string(root().join(file))?)?;
                ensure!(
                    t["package"]["version"].as_str() == Some(&version),
                    "scanner version mismatch {file}"
                );
            }
            Ok(())
        }
        Action::Sign { version, dist } => {
            release::workflow()?;
            dispatch(Action::CheckVersion {
                version: version.clone(),
            })?;
            let mut modules = BTreeMap::new();
            for abi in [ARM, V7, "x86_64"] {
                let module = read(dist.join(format!("scanner-{version}-{abi}.so")), 8 << 20)?;
                ensure!(!module.is_empty(), "empty scanner {abi}");
                modules.insert(abi, sha(&module));
            }
            let index = json!({"kind":"scanner","hostApi":1,"version":version,"modules":modules});
            let text = catalog::sign_text(
                &serde_json::to_vec(&index)?,
                &catalog::private(&env::var("ENGINE_SIGNING_KEY")?)?,
                &catalog::pin()?,
            )?;
            create(dist.join("index.txt"), text.as_bytes())
        }
        Action::Announce { index } => mirror::scanner_index(&index),
        Action::Publish { abi, digest } => mirror::scanner(&abi, &digest),
        Action::Build {
            api,
            refresh_lock,
            abis,
        } => {
            let ndk = if let Some(n) = env::var_os("ANDROID_NDK_HOME") {
                PathBuf::from(n)
            } else {
                let dir = PathBuf::from(env::var("LOCALAPPDATA")?).join("Android/Sdk/ndk");
                fs::read_dir(dir)?
                    .filter_map(|e| e.ok().map(|f| f.path()))
                    .filter(|p| p.is_dir())
                    .max()
                    .context("set ANDROID_NDK_HOME")?
            };
            ensure!(ndk.is_dir(), "invalid NDK");
            let jni = root().join("scanner/android/jni");
            let out = root().join("out/scanner");
            if refresh_lock {
                run(Command::new("cargo")
                    .current_dir(&jni)
                    .arg("generate-lockfile"))?;
            }
            ensure!(jni.join("Cargo.lock").is_file(), "missing JNI Cargo.lock");
            for abi in abis {
                let target = match abi.as_str() {
                    ARM => "aarch64-linux-android",
                    V7 => "armv7-linux-androideabi",
                    "x86_64" => "x86_64-linux-android",
                    "x86" => "i686-linux-android",
                    _ => anyhow::bail!("unknown ABI"),
                };
                run(Command::new("rustup")
                    .current_dir(&jni)
                    .args(["target", "add", target]))?;
                run(Command::new("cargo")
                    .current_dir(&jni)
                    .env("ANDROID_NDK_HOME", &ndk)
                    .env("CARGO_TARGET_DIR", root().join("out/scanner-target"))
                    .args(["ndk", "-t", &abi, "-P", &api.to_string(), "-o"])
                    .arg(&out)
                    .args(["build", "--locked", "--release"]))?;
                let lib = out.join(&abi).join("libplugin_analyzer_android.so");
                let b = read(&lib, 8 << 20)?;
                ensure!(!b.is_empty(), "empty scanner");
                let tool = walkdir::WalkDir::new(ndk.join("toolchains/llvm/prebuilt"))
                    .into_iter()
                    .filter_map(|e| e.ok())
                    .find(|e| {
                        matches!(
                            e.file_name().to_str(),
                            Some("llvm-readelf" | "llvm-readelf.exe")
                        )
                    })
                    .context("missing llvm-readelf")?;
                let headers = Command::new(tool.path()).arg("-lW").arg(&lib).output()?;
                let text = String::from_utf8(headers.stdout)?;
                let loads: Vec<_> = text
                    .lines()
                    .filter(|l| l.trim_start().starts_with("LOAD"))
                    .collect();
                ensure!(
                    headers.status.success()
                        && !loads.is_empty()
                        && loads.iter().all(|l| l.trim_end().ends_with("0x4000")),
                    "invalid 16 KiB alignment"
                );
                let digest = sha(&b);
                let dir = root().join("scanner/modules").join(&abi);
                fs::create_dir_all(&dir)?;
                fs::write(dir.join(format!("{digest}.so")), b)?;
                println!("{abi}={digest}");
            }
            Ok(())
        }
    }
}
