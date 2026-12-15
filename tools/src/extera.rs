use super::*;
use anyhow::Result;
use std::process::Stdio;
use wait_timeout::ChildExt;
#[derive(Subcommand)]
pub enum Action {
    BuildRuntime(Runtime),
    #[cfg(feature = "python")]
    CheckSdk {
        #[arg(long)]
        provider: Option<PathBuf>,
    },
    #[cfg(feature = "python")]
    CheckUpstream {
        source: PathBuf,
    },
    PackSdk {
        version: String,
        #[arg(long)]
        key: PathBuf,
    },
    Dev(Dev),
    Apply(prepare_host::Overlay),
    Build(prepare_host::Build),
    Verify(prepare_host::Verify),
}
pub fn dispatch(a: Action) -> Result<()> {
    match a {
        Action::BuildRuntime(o) => runtime(o),
        #[cfg(feature = "python")]
        Action::CheckSdk { provider } => sdk::check(provider, None),
        #[cfg(feature = "python")]
        Action::CheckUpstream { source } => sdk::check(None, Some(source)),
        Action::PackSdk { version, key } => pack_sdk(&version, &key),
        Action::Dev(o) => {
            let response = developer(&o, |args, b| shell(&o, args, b))?;
            println!("{response:#}");
            ensure!(response["ok"] == true, "developer command failed");
            Ok(())
        }
        Action::Apply(o) => o.execute().map_err(|e| anyhow::anyhow!("{e}")),
        Action::Build(o) => o.execute().map_err(|e| anyhow::anyhow!("{e}")),
        Action::Verify(o) => o.execute().map_err(|e| anyhow::anyhow!("{e}")),
    }
}
fn pack_sdk(version: &str, key: &Path) -> Result<()> {
    sdk_archive(
        version,
        key,
        &root().join("exteragram/sdk/src"),
        &root().join("exteragram/var/out/sdk"),
    )
}
fn sdk_archive(version: &str, key: &Path, source: &Path, out: &Path) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use rsa::{
        RsaPrivateKey,
        pkcs1::DecodeRsaPrivateKey,
        pkcs1v15::SigningKey,
        pkcs8::DecodePrivateKey,
        signature::{SignatureEncoding, Signer},
    };
    ensure!(
        pattern(r"^[0-9]{1,4}(\.[0-9]{1,4}){1,3}$", version),
        "invalid SDK version"
    );
    let mut files = archive::collect(source)?;
    files.retain(|name, _| {
        !name.split('/').any(|p| p == "__pycache__")
            && [".py", ".txt", ".json"].iter().any(|s| name.ends_with(s))
    });
    let data = archive::encode(&files, None)?;
    let hash = sha(&data);
    let pem = read(key, 16384)?;
    let pem = std::str::from_utf8(&pem)?;
    let payload = format!("entiny-pysdk|{version}|{hash}");
    let signature = if let Ok(k) = catalog::private(pem) {
        let sig: p256::ecdsa::Signature = k.sign(payload.as_bytes());
        B64.encode(sig.to_der().as_bytes())
    } else {
        let k =
            RsaPrivateKey::from_pkcs8_pem(pem).or_else(|_| RsaPrivateKey::from_pkcs1_pem(pem))?;
        B64.encode(
            SigningKey::<Sha256>::new(k)
                .try_sign(payload.as_bytes())?
                .to_bytes(),
        )
    };
    fs::create_dir_all(out)?;
    let manifest = json!({"stable":{"version":version,"url":format!("https://github.com/entinyGram/engine/releases/download/python-sdk/sdk-{version}.zip"),"sha256":hash,"signature":signature}});
    fs::write(out.join(format!("sdk-{version}.zip")), data)?;
    fs::write(out.join("sdk.json"), format!("{manifest:#}\n"))?;
    println!("{} files, sha256 {hash}", files.len());
    Ok(())
}
#[derive(clap::Args)]
pub struct Dev {
    #[arg(short, long)]
    serial: Option<String>,
    #[arg(long, default_value = "ua.entaytion.entinygram")]
    package: String,
    #[arg(long, default_value = "adb")]
    adb: String,
    #[arg(value_parser=["list","ping","install","review","enable","disable","reload","remove"])]
    command: String,
    target: Option<String>,
}
fn shell(o: &Dev, args: &[&str], input: Option<&[u8]>) -> Result<String> {
    let mut cmd = Command::new(&o.adb);
    if let Some(s) = &o.serial {
        cmd.args(["-s", s]);
    }
    let mut child = cmd
        .arg("shell")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    std::thread::scope(|scope| -> Result<String> {
        let writer = scope.spawn(move || stdin.write_all(input.unwrap_or_default()));
        let a = scope.spawn(move || std::io::read_to_string(&mut stdout));
        let b = scope.spawn(move || std::io::read_to_string(&mut stderr));
        let Some(status) = child.wait_timeout(std::time::Duration::from_secs(60))? else {
            child.kill()?;
            child.wait()?;
            anyhow::bail!("developer command timed out")
        };
        writer.join().unwrap()?;
        let text = a.join().unwrap()? + &b.join().unwrap()?;
        ensure!(status.success(), "{text}");
        Ok(text)
    })
}
fn developer(
    o: &Dev,
    mut call: impl FnMut(&[&str], Option<&[u8]>) -> Result<String>,
) -> Result<Value> {
    ensure!(
        pattern(r"^[A-Za-z][A-Za-z0-9_.]*$", &o.package),
        "invalid package"
    );
    let mut args = vec![
        "am",
        "broadcast",
        "-a",
        "desu.inugram.plugins.DEV",
        "-p",
        &o.package,
        "--es",
        "engine",
        "extera",
        "--es",
        "cmd",
        &o.command,
    ];
    let target = o.target.as_deref().unwrap_or_default();
    let name;
    match o.command.as_str() {
        "install" | "review" => {
            ensure!(
                target.to_ascii_lowercase().ends_with(".plugin"),
                "expected .plugin"
            );
            let data = read(target, MAX)?;
            name = format!("{}.plugin", sha(&data));
            let out = call(
                &[
                    "content",
                    "write",
                    "--uri",
                    &format!("content://{}.plugindev/{name}", o.package),
                ],
                Some(&data),
            )?;
            ensure!(
                !pattern("(?i)error|exception|unsupported|usage:|failed", &out),
                "{out}"
            );
            args.extend(["--es", "file", &name]);
        }
        "list" | "ping" => ensure!(o.target.is_none(), "unexpected argument"),
        _ => {
            ensure!(
                pattern(r"^[A-Za-z0-9_][A-Za-z0-9_.-]*$", target),
                "invalid plugin id"
            );
            args.extend(["--es", "id", target]);
        }
    }
    let response = call(&args, None)?;
    let cap = Regex::new(r#"(?s)data="(\{.*\})""#)?
        .captures(&response)
        .context("no reply, enable developer mode")?;
    Ok(serde_json::from_str(&cap[1])?)
}
#[derive(clap::Args)]
pub struct Runtime {
    #[arg(long)]
    source: PathBuf,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    target_zip: PathBuf,
    #[arg(long)]
    sdk: PathBuf,
    #[arg(long)]
    ndk: PathBuf,
    #[arg(long,value_parser=["arm64-v8a","armeabi-v7a","x86_64"])]
    abi: String,
    #[arg(long,default_value="3.11",value_parser=["3.11"])]
    python_version: String,
}
fn cython(text: &str) -> String {
    Regex::new(r"(?m)^__PYX_EXTERN_C (\w+)")
        .unwrap()
        .replace_all(text, "__PYX_EXTERN_C JNIEXPORT $1 JNICALL")
        .replace(
            "__pyx_insert_code_object(c_line",
            "// __pyx_insert_code_object(c_line",
        )
}
fn extract(zip: &Path, prefix: &Path, abi: &str) -> Result<()> {
    let lib = format!("jniLibs/{abi}/libpython3.11.so");
    let entries = archive::extract(fs::File::open(zip)?, 20000, MAX, |n| {
        n.starts_with("include/") || n == lib
    })?;
    ensure!(entries.contains_key(&lib), "missing {lib}");
    for (name, b) in entries {
        if name.ends_with('/') {
            continue;
        }
        let dst = prefix.join(if name == lib {
            "lib/libpython3.11.so"
        } else {
            &name
        });
        fs::create_dir_all(dst.parent().unwrap())?;
        fs::write(dst, b)?;
    }
    Ok(())
}
fn executable(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}
fn which(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|p| p.join(executable(name)))
        .find(|p| p.is_file())
}
pub fn python() -> Result<PathBuf> {
    for (cmd, extra) in [
        (env::var("CHAQUOPY_BUILD_PYTHON").unwrap_or_default(), None),
        ("py".into(), Some("-3.11")),
        ("python3.11".into(), None),
        ("python".into(), None),
    ] {
        if !cmd.is_empty()&&let Ok(o)=Command::new(cmd).args(extra).args(["-c","import sys; print(sys.executable) if sys.version_info[:2] == (3,11) else sys.exit(1)"]).output()&&o.status.success(){return Ok(String::from_utf8(o.stdout)?.trim().into())}
    }
    anyhow::bail!("set CHAQUOPY_BUILD_PYTHON to Python 3.11")
}
fn runtime(o: Runtime) -> Result<()> {
    let py = python()?;
    fs::create_dir_all(&o.workspace)?;
    fs::create_dir_all(&o.output)?;
    let work = std::path::absolute(&o.workspace)?;
    let source = std::path::absolute(&o.source)?;
    let venv = work.join("venv");
    let python = venv.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    });
    if !python.exists()
        || !Command::new(&python)
            .arg("--version")
            .output()
            .is_ok_and(|r| r.status.success() && r.stdout.starts_with(b"Python 3.11."))
    {
        run(Command::new(py).args(["-m", "venv"]).arg(&venv))?;
    }
    if !Command::new(&python)
        .args(["-c", "import Cython; assert Cython.__version__ == '3.0.11'"])
        .output()?
        .status
        .success()
    {
        run(Command::new(&python).args(["-m", "pip", "install", "Cython==3.0.11"]))?;
    }
    let generated = work.join("cython");
    fs::create_dir_all(&generated)?;
    for (sub, stem) in [("java", "chaquopy"), ("", "chaquopy_java")] {
        let file = generated.join(format!("{stem}.c"));
        run(Command::new(&python)
            .current_dir(source.join("src/main/python").join(sub))
            .args([
                "-m",
                "cython",
                "-Wextra",
                "-Werror",
                &format!("{stem}.pyx"),
                "-I",
            ])
            .arg(&generated)
            .arg("-o")
            .arg(&file))?;
        fs::write(&file, cython(&fs::read_to_string(&file)?))?;
    }
    let scratch = tempfile::tempdir_in(&work)?;
    let prefix = scratch.path().join("prefix");
    extract(&o.target_zip, &prefix, &o.abi)?;
    let cmake = env::var_os("CMAKE")
        .map(PathBuf::from)
        .or_else(|| which("cmake"))
        .or_else(|| {
            fs::read_dir(o.sdk.join("cmake"))
                .ok()?
                .flatten()
                .map(|e| e.path().join("bin").join(executable("cmake")))
                .filter(|p| p.is_file())
                .max_by_key(|p| {
                    p.parent()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .split('.')
                        .filter_map(|s| s.parse::<u32>().ok())
                        .collect::<Vec<_>>()
                })
        })
        .context("install Android SDK CMake")?;
    let ninja = cmake.with_file_name(executable("ninja"));
    let ninja = if ninja.exists() {
        ninja
    } else {
        which("ninja").context("install Ninja")?
    };
    let build = scratch.path().join("cmake");
    let path = |p: &Path| p.to_string_lossy().replace('\\', "/");
    run(Command::new(&cmake)
        .arg("-S")
        .arg(source)
        .arg("-B")
        .arg(&build)
        .args([
            "-G",
            "Ninja",
            "-DCMAKE_POLICY_VERSION_MINIMUM=3.5",
            "-DCMAKE_BUILD_TYPE=Release",
            "-DANDROID_NATIVE_API_LEVEL=26",
            "-DANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON",
            "-DCHAQUOPY_PY_SUFFIX=.so",
        ])
        .args([
            format!("-DCMAKE_MAKE_PROGRAM={}", path(&ninja)),
            format!("-DCHAQUOPY_SRC_DIR={}", path(&generated)),
            format!(
                "-DCMAKE_TOOLCHAIN_FILE={}/build/cmake/android.toolchain.cmake",
                path(&o.ndk)
            ),
            format!("-DANDROID_ABI={}", o.abi),
            format!("-DCHAQUOPY_PYTHON_VERSION={}", o.python_version),
            format!("-DCHAQUOPY_INCLUDE_PYTHON={}/include", path(&prefix)),
            format!("-DCHAQUOPY_LIB_DIRS={}/lib", path(&prefix)),
        ]))?;
    run(Command::new(cmake).arg("--build").arg(&build))?;
    for name in ["chaquopy.so", "libchaquopy_java.so"] {
        fs::copy(build.join(name), o.output.join(name))?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sdk_zip() -> Result<()> {
        use base64::{Engine, engine::general_purpose::STANDARD as B64};
        use p256::{
            ecdsa::{Signature, SigningKey, signature::Verifier},
            elliptic_curve::rand_core::OsRng,
            pkcs8::{EncodePrivateKey, LineEnding},
        };
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let src = dir.join("src");
        let out = dir.join("out");
        fs::create_dir_all(src.join("ui/__pycache__"))?;
        fs::write(src.join("ui/test.py"), "pass")?;
        fs::write(src.join("ui/__pycache__/bad.py"), "bad")?;
        fs::write(src.join("notes.md"), "skip")?;
        let k = SigningKey::random(&mut OsRng);
        let key = dir.join("key.pem");
        fs::write(&key, k.to_pkcs8_pem(LineEnding::LF)?.as_bytes())?;
        sdk_archive("1.2.3", &key, &src, &out)?;
        let bytes = fs::read(out.join("sdk-1.2.3.zip"))?;
        sdk_archive("1.2.3", &key, &src, &out)?;
        assert_eq!(bytes, fs::read(out.join("sdk-1.2.3.zip"))?);
        assert_eq!(
            archive::nested(&bytes, MAX)?,
            Files::from([("ui/test.py".into(), b"pass".to_vec())])
        );
        let manifest = archive::json(&fs::read(out.join("sdk.json"))?)?;
        let sig =
            Signature::from_der(&B64.decode(manifest["stable"]["signature"].as_str().unwrap())?)?;
        k.verifying_key().verify(
            format!("entiny-pysdk|1.2.3|{}", sha(&bytes)).as_bytes(),
            &sig,
        )?;
        Ok(())
    }
    #[test]
    fn runtime_inputs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let zip = tmp.path().join("target.zip");
        let prefix = tmp.path().join("prefix");
        let mut files = Files::from([
            ("include/python3.11/Python.h".into(), vec![1]),
            ("jniLibs/arm64-v8a/libpython3.11.so".into(), vec![2]),
            ("jniLibs/x86_64/libpython3.11.so".into(), vec![3]),
        ]);
        fs::write(&zip, archive::encode(&files, None)?)?;
        extract(&zip, &prefix, ARM)?;
        assert_eq!(fs::read(prefix.join("lib/libpython3.11.so"))?, vec![2]);
        assert!(
            prefix.join("include/python3.11/Python.h").is_file()
                && !prefix.join("jniLibs").exists()
        );
        files.insert("include/../../bad".into(), vec![4]);
        fs::write(&zip, archive::encode(&files, None)?)?;
        assert!(extract(&zip, &prefix, ARM).is_err());
        assert!(!tmp.path().join("bad").exists());
        assert_eq!(
            cython("__PYX_EXTERN_C void f();\n__pyx_insert_code_object(c_line,x);"),
            "__PYX_EXTERN_C JNIEXPORT void JNICALL f();\n// __pyx_insert_code_object(c_line,x);"
        );
        Ok(())
    }
    #[test]
    fn developer_transport() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("my plugin.plugin");
        fs::write(&file, b"example")?;
        let mut o = Dev {
            serial: None,
            package: "test.app".into(),
            adb: String::new(),
            command: "review".into(),
            target: Some(file.to_string_lossy().into_owned()),
        };
        let name = format!("{}.plugin", sha(b"example"));
        let response = developer(&o, |args, data| {
            if let Some(bytes) = data {
                assert_eq!(bytes, b"example");
                assert_eq!(
                    *args.last().unwrap(),
                    format!("content://test.app.plugindev/{name}")
                );
                Ok(String::new())
            } else {
                assert_eq!(*args.last().unwrap(), name);
                assert!(args.contains(&"review") && args.contains(&"extera"));
                Ok("data=\"{\"ok\":true}\"".into())
            }
        })?;
        assert_eq!(response["ok"], true);
        assert!(
            developer(&o, |_, data| {
                assert!(data.is_some());
                Ok("SecurityException: disabled".into())
            })
            .is_err()
        );
        o.command = "remove".into();
        for id in ["../foo", "bad;id", "bad id", ""] {
            o.target = Some(id.into());
            assert!(developer(&o, |_, _| panic!("unexpected transport")).is_err());
        }
        Ok(())
    }
}
