mod boundary;
mod bridge;
mod extera;
mod packaging;
mod prepare_host;
mod publishing;
mod scanner;
#[cfg(feature = "python")]
mod sdk;
#[cfg(test)]
mod tests;

use packaging::{archive, assemble, dex, elf, packs};
use publishing::{catalog, mirror, release, update};

use anyhow::{Context, ensure};
use clap::{Parser, Subcommand};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Files = BTreeMap<String, Vec<u8>>;
const MAX: u64 = 128 * 1024 * 1024;
const ARM: &str = "arm64-v8a";
const V7: &str = "armeabi-v7a";
const IDS: [&str; 2] = ["inugram", "extera"];
const META: [&str; 2] = ["catalog.json", "catalog.sig"];
const REPO: &str = "entinyGram/engine";
fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}
fn android() -> PathBuf {
    root().parent().unwrap().to_owned()
}
fn abi() -> anyhow::Result<String> {
    let a = env::var("ENGINE_ABI").unwrap_or_else(|_| ARM.into());
    ensure!([ARM, V7].contains(&a.as_str()), "unsupported ENGINE_ABI");
    Ok(a)
}
fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn pattern(p: &str, s: &str) -> bool {
    Regex::new(p).unwrap().is_match(s)
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn run(cmd: &mut Command) -> anyhow::Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("starting {:?}", cmd.get_program()))?;
    ensure!(
        status.success(),
        "{:?} failed ({status})",
        cmd.get_program()
    );
    Ok(())
}
fn read(path: impl AsRef<Path>, limit: u64) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    copy_checked(path.as_ref(), limit, &mut bytes)?;
    Ok(bytes)
}
fn copy_checked(path: &Path, limit: u64, sink: &mut impl Write) -> anyhow::Result<u64> {
    let meta = path
        .symlink_metadata()
        .with_context(|| path.display().to_string())?;
    ensure!(
        meta.is_file() && !reparse(&meta) && meta.len() <= limit,
        "invalid or oversized file {}",
        path.display()
    );
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let f = options.open(path)?;
    let before = f.metadata()?;
    ensure!(
        before.is_file() && !reparse(&before) && before.len() <= limit,
        "invalid file"
    );
    let mut source = (&f).take(limit + 1);
    let size = std::io::copy(&mut source, sink)?;
    let after = f.metadata()?;
    ensure!(
        before.len() == size
            && after.len() == before.len()
            && before.modified()? == after.modified()?,
        "file changed while reading"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec()),
            "file changed while reading"
        );
    }
    Ok(size)
}
fn reparse(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}
fn create(path: impl AsRef<Path>, data: &[u8]) -> anyhow::Result<()> {
    let p = path.as_ref();
    let mut file = fs::File::create_new(p)?;
    if let Err(e) = file.write_all(data) {
        drop(file);
        let _ = fs::remove_file(p);
        return Err(e.into());
    }
    Ok(())
}
fn paths(dir: &Path, ext: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(dir) {
        let e = entry?;
        if e.file_type().is_file() && e.path().extension().is_some_and(|s| s == ext) {
            files.push(e.into_path())
        }
    }
    files.sort();
    Ok(files)
}
#[derive(Parser)]
#[command(about = "Build, verify and release entinyGram plugin engines")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    #[command(about = "Split a provider APK into verified engine packs")]
    Assemble(assemble::Options),
    #[command(about = "Package the QuickJS runtime and shared libraries")]
    PackInugram(packs::Options),
    #[command(about = "Package the Python provider, DEX and Chaquopy assets")]
    PackExtera(packs::Options),
    #[command(about = "Check filenames, target, contents and shared libraries")]
    CheckPair {
        directory: PathBuf,
        host: String,
        version: String,
        #[arg(long, help = "Also check both packages with the Android Java verifier")]
        android: Option<PathBuf>,
    },
    #[command(about = "Run the Rust checks and Android Java verifier")]
    VerifyArtifacts {
        #[arg(long,default_value_os_t=android())]
        android: PathBuf,
        #[arg(long)]
        signed: Option<PathBuf>,
        #[arg(required = true)]
        packages: Vec<PathBuf>,
    },
    #[command(subcommand)]
    #[command(about = "Digest packages and sign or verify a catalog")]
    Catalog(catalog::Action),
    #[command(about = "Check an Android host SHA and engine version")]
    ValidateTarget { host: String, version: String },
    #[command(about = "Sign a preview or production pair")]
    Release(release::Options),
    #[command(about = "Keep the signed ARM64 pair and add ARMv7")]
    ExtendCatalog,
    #[command(about = "Check or publish a versioned GitHub release update")]
    UpdateRelease(update::Options),
    #[command(about = "Verify a reviewed preview draft or publish it")]
    ReviewPreview(update::Review),
    #[command(about = "Mirror a signed catalog and its documents to Telegram")]
    TelegramMirror,
    #[command(subcommand)]
    #[command(about = "Prepare and verify the Android host and provider")]
    Bridge(bridge::Action),
    #[command(subcommand)]
    #[command(about = "Manage the provider overlay, runtime and SDK")]
    Extera(extera::Action),
    #[command(subcommand)]
    #[command(about = "Validate, build and publish the native analyzer")]
    Scanner(scanner::Action),
}
fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Action::Assemble(o) => assemble::build(o),
        Action::PackInugram(o) => packs::export(o, "inugram"),
        Action::PackExtera(o) => packs::export(o, "extera"),
        Action::CheckPair {
            directory,
            host,
            version,
            android,
        } => packs::pair(&directory, &host, &version, android.as_deref()),
        Action::VerifyArtifacts {
            android,
            signed,
            packages,
        } => packs::verify_all(&android, signed, &packages),
        Action::Catalog(a) => catalog::run_cli(a),
        Action::ValidateTarget { host, version } => release::target(&host, &version),
        Action::Release(o) => release::sign(o),
        Action::ExtendCatalog => release::extend(),
        Action::UpdateRelease(o) => update::update(o),
        Action::ReviewPreview(o) => update::review(o),
        Action::TelegramMirror => mirror::publish(),
        Action::Bridge(a) => bridge::dispatch(a),
        Action::Extera(a) => extera::dispatch(a),
        Action::Scanner(a) => scanner::dispatch(a),
    }
}
