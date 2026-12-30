use super::*;
use anyhow::Result;
#[derive(clap::Args)]
pub struct Options {
    #[arg(long)]
    apk: PathBuf,
    #[arg(long)]
    android: PathBuf,
    #[arg(long)]
    host_build: String,
    #[arg(long)]
    version: String,
    #[arg(long,default_value="both",value_parser=["both","inugram","extera"])]
    engine: String,
    #[arg(long)]
    out: PathBuf,
    #[arg(long, env = "ANDROID_HOME")]
    sdk: Option<PathBuf>,
    #[arg(long)]
    chaquopy: Option<PathBuf>,
    #[arg(long, default_value = "36.0.0")]
    build_tools: String,
}
fn adapter(o: &Options, temp: &Path, files: &mut Files) -> Result<()> {
    let sdk = o.sdk.as_ref().context("--sdk required")?;
    let jar = o.chaquopy.as_ref().context("--chaquopy required")?;
    let platform = sdk.join("platforms/android-36/android.jar");
    let d8 = sdk
        .join("build-tools")
        .join(&o.build_tools)
        .join("lib/d8.jar");
    ensure!(
        platform.is_file() && jar.is_file() && d8.is_file(),
        "missing build tools"
    );
    let dex = temp.join("classes.dex");
    run(Command::new("java")
        .arg("-cp")
        .arg(env::join_paths(bridge::jars(sdk)?)?)
        .arg(root().join("tools/java/ExtractProvider.java"))
        .arg(&o.apk)
        .arg(&dex))?;
    let classes = temp.join("platform");
    let out = temp.join("adapter-dex");
    fs::create_dir(&classes)?;
    fs::create_dir(&out)?;
    run(Command::new("javac")
        .args(["--release", "8", "-encoding", "UTF-8", "-cp"])
        .arg(env::join_paths([&platform, jar])?)
        .arg("-d")
        .arg(&classes)
        .arg(root().join("extera-bootstrap/PackAndroidPlatform.java"))
        .arg(root().join("extera-bootstrap/PackRuntimeFiles.java")))?;
    run(Command::new("java")
        .arg("-cp")
        .arg(d8)
        .args(["com.android.tools.r8.D8", "--min-api", "26", "--lib"])
        .arg(platform)
        .args(["--release", "--output"])
        .arg(&out)
        .arg(jar)
        .args(paths(&classes, "class")?))?;
    ensure!(fs::read_dir(&out)?.count() == 1, "expected one adapter DEX");
    files.insert("dex/classes.dex".into(), read(dex, MAX)?);
    files.insert(
        "dex/classes2.dex".into(),
        read(out.join("classes.dex"), MAX)?,
    );
    Ok(())
}
pub fn rewrite(data: &[u8], bootstrap: bool) -> Result<Vec<u8>> {
    use std::io::Cursor;
    use zip::{ZipArchive, ZipWriter, write::FileOptions};
    let entries = archive::inspect_nested(data, MAX)?;
    if bootstrap {
        ensure!(
            entries.contains("java/android/importer.pyc")
                && !entries.contains("java/android/importer.py")
                && !entries.contains("LICENSE-chaquopy.txt"),
            "unexpected bootstrap layout"
        );
    }
    let mut source = ZipArchive::new(Cursor::new(data))?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let options = FileOptions::default().last_modified_time(zip::DateTime::default());
    for index in 0..source.len() {
        let entry = source.by_index(index)?;
        let name = entry.name();
        if bootstrap && name == "java/android/importer.pyc" {
            output.start_file(
                "java/android/importer.py",
                options.compression_method(zip::CompressionMethod::Deflated),
            )?;
            output.write_all(&fs::read(root().join("extera-bootstrap/importer.py"))?)?;
            continue;
        }
        if !bootstrap
            && ["debugpy/_vendored/pydevd/", "setuptools/"]
                .iter()
                .any(|s| name.starts_with(s))
            && [
                ".exe",
                ".dll",
                ".pyd",
                ".dylib",
                "/pydevd_attach_to_process/attach_linux_amd64.so",
            ]
            .iter()
            .any(|s| name.ends_with(s))
        {
            continue;
        }
        output.raw_copy_file(entry)?;
    }
    if bootstrap {
        output.start_file(
            "LICENSE-chaquopy.txt",
            options.compression_method(zip::CompressionMethod::Stored),
        )?;
        output.write_all(&fs::read(
            root().join("extera-bootstrap/LICENSE-chaquopy.txt"),
        )?)?;
    }
    Ok(output.finish()?.into_inner())
}
pub fn build(o: Options) -> Result<()> {
    release::target(&o.host_build, &o.version)?;
    ensure!(
        o.apk.is_file() && !reparse(&o.apk.symlink_metadata()?),
        "invalid provider APK"
    );
    let abi = abi()?;
    let host_api = host_api(&o.android)?;
    let prefix = format!("lib/{abi}/");
    fs::create_dir_all(&o.out)?;
    let tmp = tempfile::tempdir_in(&o.out)?;
    let mut apk = archive::extract(fs::File::open(&o.apk)?, usize::MAX, MAX, |name| {
        name.starts_with(&prefix) || name.starts_with(packs::PREFIX)
    })?;
    let mut result = json!({});
    let mut outputs = Vec::new();
    for id in IDS {
        if o.engine != "both" && o.engine != id {
            continue;
        }
        let mut files = Files::new();
        for name in elf::INU.iter().chain(python_for(id)) {
            files.insert(
                format!("jni/{abi}/{name}"),
                apk.get(&format!("{prefix}{name}"))
                    .with_context(|| format!("missing {name}"))?
                    .clone(),
            );
        }
        if id == "extera" {
            apk.retain(|k, _| k.starts_with(packs::PREFIX) && !k.ends_with('/'));
            files.append(&mut apk);
            let mut build = packs::inventory(&files)?;
            for (name, digest) in build["assets"].as_object_mut().unwrap() {
                let b = files.get_mut(&format!("{}{name}", packs::PREFIX)).unwrap();
                if matches!(name.as_str(), "bootstrap.imy" | "requirements-common.imy") {
                    *b = rewrite(b, name == "bootstrap.imy")?;
                }
                *digest = sha(b).into();
            }
            files.insert(
                "assets/chaquopy/build.json".into(),
                serde_json::to_vec(&build)?,
            );
            adapter(&o, tmp.path(), &mut files)?;
        }
        let name = format!("{id}-{}-{abi}.egengine", o.version);
        let dest = o.out.join(&name);
        let stage = tmp.path().join(&name);
        ensure!(!dest.try_exists()?, "output already exists");
        result[id] = packs::pack(
            &files,
            &stage,
            id,
            &o.host_build,
            &o.version,
            host_api,
            &abi,
        )?;
        result[id]["path"] = json!(dest);
        outputs.push((stage, dest));
    }
    for (src, dst) in outputs {
        fs::hard_link(src, dst)?;
    }
    println!("{result:#}");
    Ok(())
}
fn python_for(id: &str) -> &'static [&'static str] {
    if id == "extera" { &packs::PYTHON } else { &[] }
}

fn host_api(android: &Path) -> Result<u32> {
    let source = fs::read_to_string(
        android.join("src/core/src/main/java/desu/inugram/core/engines/EngineArchive.java"),
    )?;
    match source.split_once("int HOST_API = ") {
        Some((_, tail)) => Ok(tail.split(';').next().unwrap_or_default().trim().parse()?),
        None => Ok(1),
    }
}
