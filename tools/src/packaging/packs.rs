use super::*;
use anyhow::Result;
use std::io::Cursor;
pub const PYTHON: [&str; 10] = [
    "libchaquopy_java.so",
    "libpython3.11.so",
    "libpython3.so",
    "libc++_shared.so",
    "libcrypto_python.so",
    "libcrypto_chaquopy.so",
    "libssl_python.so",
    "libssl_chaquopy.so",
    "libsqlite3_python.so",
    "libsqlite3_chaquopy.so",
];
pub const MODULES: [&str; 5] = [
    "_sdk_version",
    "base_plugin",
    "plugin_settings",
    "extera_utils/plugin_loader",
    "elyxcore/_plugin_engine",
];
pub const REQUIRED: [&str; 7] = [
    "Lapp/exteraless/plugins/PluginsController;",
    "Lapp/exteraless/plugins/PythonPluginsEngine;",
    "Lcom/chaquo/python/Python;",
    "Lapp/exteraless/plugins/runtime/PackAndroidPlatform;",
    "Lapp/exteraless/plugins/runtime/PackRuntimeFiles;",
    "Ldesu/inugram/helpers/plugins/PythonPluginUi;",
    "Ldesu/inugram/helpers/plugins/PythonMenuBridge;",
];
pub const PREFIX: &str = "assets/chaquopy/";
#[derive(clap::Args)]
pub struct Options {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    version: String,
    #[arg(long)]
    host_build: String,
    #[arg(long)]
    host_api: u32,
}
pub fn inventory(files: &Files) -> Result<Value> {
    let build = archive::json(
        files
            .get("assets/chaquopy/build.json")
            .context("missing build.json")?,
    )?;
    ensure!(build["python_version"] == "3.11", "expected Python 3.11");
    let assets = build["assets"].as_object().context("missing assets")?;
    ensure!(
        !assets.is_empty()
            && assets.len() <= 256
            && files.keys().filter(|s| s.starts_with(PREFIX)).count() == assets.len() + 1,
        "asset inventory mismatch"
    );
    for (name, h) in assets {
        archive::safe(name)?;
        let data = files
            .get(&format!("{PREFIX}{name}"))
            .context("missing asset")?;
        let expected = h.as_str().context("invalid asset digest")?;
        ensure!(
            expected
                == if expected.len() == 40 {
                    format!("{:x}", sha1::Sha1::digest(data))
                } else {
                    sha(data)
                },
            "bad digest {name}"
        );
    }
    Ok(build)
}
pub fn extera(files: &Files, abi: &str, verify: bool) -> Result<usize> {
    let mut classes = dex::Classes::default();
    let mut remaining = MAX;
    let ndex = files.keys().filter(|p| p.starts_with("dex/")).count();
    ensure!(ndex > 0, "missing DEX");
    for i in 1..=ndex {
        let name = if i == 1 {
            "dex/classes.dex".to_owned()
        } else {
            format!("dex/classes{i}.dex")
        };
        classes.add(files.get(&name).context("DEX sequence gap")?, true)?;
    }
    for name in REQUIRED {
        ensure!(classes.defs.contains(name), "missing {name}");
    }
    if verify {
        ensure!(
            !classes
                .refs
                .difference(&classes.defs)
                .any(|n| n.contains("$$ExternalSynthetic")),
            "synthetic host dependency"
        );
    }
    let jni = format!("jni/{abi}/");
    for (path, data) in files {
        ensure!(
            path.starts_with(PREFIX)
                || path.starts_with("dex/")
                || path
                    .strip_prefix(&jni)
                    .is_some_and(|s| pattern(r"^[A-Za-z0-9_.+-]+\.so$", s)),
            "unexpected payload {path}"
        );
        ensure!(
            !path
                .split('/')
                .any(|s| s != abi && [ARM, V7, "x86", "x86_64"].contains(&s)),
            "foreign ABI"
        );
        if path.ends_with(".so") {
            elf::check(data, abi)?;
        }
        if path.starts_with(PREFIX) && (path.ends_with(".imy") || path.ends_with(".zip")) {
            let inner = archive::nested(data, remaining)?;
            for (name, bytes) in &inner {
                remaining -= bytes.len() as u64;
                ensure!(
                    !pattern(r"(?i)\.(exe|dll|pyd|dylib)/?$", name),
                    "desktop binary {name}"
                );
                if name.ends_with(".so") {
                    elf::check(bytes, abi)?;
                }
            }
            if path == "assets/chaquopy/app.imy" {
                for m in MODULES {
                    ensure!(
                        [".py", ".pyc"].iter().any(|ext| inner
                            .get(&format!("{m}{ext}"))
                            .is_some_and(|b| !b.is_empty())),
                        "missing SDK module {m}"
                    );
                }
            }
            if verify && path == "assets/chaquopy/bootstrap.imy" {
                ensure!(
                    !inner.contains_key("java/android/importer.pyc")
                        && inner.get("java/android/importer.py")
                            == Some(&fs::read(root().join("extera-bootstrap/importer.py"))?),
                    "unexpected importer"
                );
            }
        }
    }
    for lib in PYTHON {
        ensure!(files.contains_key(&format!("{jni}{lib}")), "missing {lib}");
    }
    let build = inventory(files)?;
    for name in [
        "bootstrap.imy",
        "app.imy",
        "stdlib-common.imy",
        "requirements-common.imy",
        "cacert.pem",
        &format!("stdlib-{abi}.imy"),
        &format!("bootstrap-native/{abi}/java/chaquopy.so"),
    ] {
        ensure!(build["assets"].get(name).is_some(), "missing {name}");
    }
    Ok(classes.defs.len())
}
fn native(files: &Files, abi: &str) -> Result<Value> {
    let mut audit = json!({});
    for lib in elf::INU {
        let bytes = files
            .get(&format!("jni/{abi}/{lib}"))
            .context("missing native library")?;
        audit[lib] = elf::audit(bytes, lib, abi).context(lib)?;
    }
    Ok(audit)
}
fn rows(files: &Files) -> Value {
    Value::Array(
        files
            .iter()
            .map(|(path, b)| json!({"path":path,"sha256":sha(b),"size":b.len()}))
            .collect(),
    )
}
pub fn pack(
    files: &Files,
    out: &Path,
    id: &str,
    host: &str,
    version: &str,
    api: u32,
    abi: &str,
) -> Result<Value> {
    release::target(host, version)?;
    ensure!(api > 0, "invalid host API");
    ensure!(
        files.len() <= 256 && files.values().map(Vec::len).sum::<usize>() <= MAX as usize,
        "pack limits exceeded"
    );
    let mut summary = if id == "inugram" {
        ensure!(files.len() == 4, "expected four libraries");
        json!({"native":native(files,abi)?})
    } else {
        json!({"definedClasses":extera(files,abi,false)?})
    };
    let mut manifest = serde_json::to_vec(
        &json!({"abi":abi,"engineId":id,"files":rows(files),"hostApi":api,"hostBuild":host,"schema":1,"version":version}),
    )?;
    manifest.push(b'\n');
    ensure!(manifest.len() <= 65536, "oversized manifest");
    let data = archive::encode(files, Some(&manifest))?;
    ensure!(data.len() as u64 <= MAX, "oversized archive");
    let mut temp = tempfile::NamedTempFile::new_in(out.parent().context("invalid output")?)?;
    temp.write_all(&data)?;
    temp.persist_noclobber(out)?;
    summary["path"] = json!(out);
    summary["sha256"] = sha(&data).into();
    summary["size"] = data.len().into();
    summary["runtimeTested"] = false.into();
    Ok(summary)
}
pub fn export(o: Options, id: &str) -> Result<()> {
    let out = std::path::absolute(o.output)?;
    let parent = out.parent().context("missing output parent")?;
    fs::create_dir_all(parent)?;
    ensure!(
        !parent
            .canonicalize()?
            .starts_with(o.input_dir.canonicalize()?),
        "output inside input"
    );
    let files = archive::collect(&o.input_dir)?;
    println!(
        "{}",
        pack(
            &files,
            &out,
            id,
            &o.host_build,
            &o.version,
            o.host_api,
            &abi()?
        )?
    );
    Ok(())
}
pub fn host_api(path: &Path) -> Option<u16> {
    let data = read(path, MAX).ok()?;
    let mut files =
        archive::extract(Cursor::new(&data), 257, MAX + 65536, |n| n == "engine.json").ok()?;
    let manifest = archive::json(&files.remove("engine.json")?).ok()?;
    u16::try_from(manifest["hostApi"].as_u64()?).ok()
}
struct Verified {
    id: String,
    host: String,
    version: String,
    size: String,
    digest: String,
    shared: Files,
}
fn verify(path: &Path, abi: &str) -> Result<Verified> {
    let data = read(path, MAX)?;
    let mut files = archive::extract(Cursor::new(&data), 257, MAX + 65536, |_| true)?;
    let bytes = files.remove("engine.json").context("missing manifest")?;
    ensure!(bytes.len() <= 65536, "oversized manifest");
    let m = archive::json(&bytes)?;
    ensure!(
        m["abi"] == abi
            && m["schema"] == 1
            && m["hostApi"].as_u64().is_some_and(|api| api > 0)
            && m["files"] == rows(&files),
        "inventory or profile mismatch"
    );
    let id = m["engineId"].as_str().context("missing id")?;
    let host = m["hostBuild"].as_str().context("missing host")?;
    let version = m["version"].as_str().context("missing version")?;
    release::target(host, version)?;
    ensure!(IDS.contains(&id), "unknown engine");
    if id == "extera" {
        extera(&files, abi, true)?;
    } else {
        ensure!(files.len() == 4, "extra Inu files");
    }
    ensure!(
        native(&files, abi)?["libinu_native.so"]["jniExports"] == 71,
        "unexpected bridge exports"
    );
    let shared = elf::INU
        .into_iter()
        .map(|n| {
            let p = format!("jni/{abi}/{n}");
            let bytes = files.remove(&p).unwrap();
            (p, bytes)
        })
        .collect();
    Ok(Verified {
        id: id.into(),
        host: host.into(),
        version: version.into(),
        size: data.len().to_string(),
        digest: sha(&data),
        shared,
    })
}
pub fn pair(dir: &Path, host: &str, version: &str, android: Option<&Path>) -> Result<()> {
    release::target(host, version)?;
    let abi = abi()?;
    ensure!(
        fs::read_dir(dir)?
            .collect::<std::io::Result<Vec<_>>>()?
            .len()
            == 2,
        "unexpected release files"
    );
    let java = android.map(|path| prepare_java(path, None)).transpose()?;
    let mut common = None;
    for id in IDS.into_iter().rev() {
        let name = format!("{id}-{version}-{abi}.egengine");
        let path = dir.join(&name);
        let v = verify(&path, &abi)?;
        ensure!(
            v.id == id && v.host == host && v.version == version,
            "release target mismatch"
        );
        ensure!(
            common.as_ref().is_none_or(|f| f == &v.shared),
            "different shared libraries"
        );
        if let Some(java) = &java {
            v.verify_java(&path, java.path())?;
        }
        common = Some(v.shared);
        println!("{}  {name}", v.digest);
    }
    Ok(())
}
fn java(tmp: &Path, class: &str) -> Command {
    let mut cmd = Command::new("java");
    cmd.arg("-cp").arg(tmp).arg(class);
    cmd
}

impl Verified {
    fn verify_java(&self, package: &Path, tmp: &Path) -> Result<()> {
        run(java(tmp, "EngineSmoke").arg(package).arg(tmp).args([
            &self.id,
            &self.host,
            &self.version,
            &self.size,
            &self.digest,
        ]))
    }
}

fn prepare_java(android: &Path, signed: Option<&Path>) -> Result<tempfile::TempDir> {
    let core = android.join("src/core/src/main/java/desu/inugram/core/engines");
    let temp = tempfile::tempdir()?;
    let tmp = temp.path();
    run(Command::new("javac")
        .args(["-encoding", "UTF-8", "-d"])
        .arg(tmp)
        .arg(core.join("EnginePackIntegrity.java"))
        .arg(core.join("EngineArchive.java"))
        .arg(root().join("tools/java/EngineSmoke.java"))
        .arg(root().join("extera-bootstrap/PackRuntimeFiles.java"))
        .arg(root().join("extera-bootstrap/PackRuntimeFilesTest.java")))?;
    run(java(tmp, "EngineSmoke").arg(root().join("fixtures-catalog")))?;
    if let Some(s) = signed {
        run(java(tmp, "EngineSmoke").arg(s))?;
    }
    run(java(tmp, "PackRuntimeFilesTest").arg(tmp))?;
    Ok(temp)
}

pub fn verify_all(android: &Path, signed: Option<PathBuf>, packages: &[PathBuf]) -> Result<()> {
    let temp = prepare_java(android, signed.as_deref())?;
    let mut ids = BTreeSet::new();
    let mut previous: Option<Verified> = None;
    for p in packages {
        let v = verify(p, &abi()?)?;
        ensure!(
            ids.insert(v.id.clone())
                && previous
                    .as_ref()
                    .is_none_or(|a| a.shared == v.shared && a.host == v.host),
            "mismatched or duplicate engine"
        );
        v.verify_java(p, temp.path())?;
        println!("{} {} {} {}", v.id, v.version, v.size, v.digest);
        previous = Some(v);
    }
    Ok(())
}
