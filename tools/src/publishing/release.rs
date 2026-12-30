use super::*;
use anyhow::Result;
use catalog::{Catalog, Entry};
use p256::{
    ecdsa::{SigningKey, VerifyingKey},
    elliptic_curve::rand_core::OsRng,
};
#[derive(clap::Args)]

pub struct Options {
    #[arg(long, required_unless_present = "preview", conflicts_with = "preview")]
    release: bool,
    #[arg(long)]
    preview: bool,
    #[arg(long)]
    both: bool,
    #[arg(long, requires = "combined")]
    previous: Option<PathBuf>,
    #[arg(long, requires = "previous")]
    combined: Option<PathBuf>,
    directory: PathBuf,
    output: PathBuf,
    host: String,
    version: String,
    sequence: u64,
}
pub fn workflow() -> Result<()> {
    ensure!(
        env::var("GITHUB_REPOSITORY")? == REPO
            && env::var("GITHUB_REF")? == "refs/heads/main"
            && env::var("GITHUB_EVENT_NAME")? == "workflow_dispatch",
        "manual workflow on main required"
    );
    Ok(())
}
pub fn target(host: &str, version: &str) -> Result<()> {
    ensure!(
        hex(host, 40)
            && version.len() <= 80
            && pattern(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$", version),
        "invalid host SHA or version"
    );
    Ok(())
}
pub fn entry(
    id: &str,
    host: &str,
    version: &str,
    abi: &str,
    host_api: u16,
    size: u64,
    hash: String,
) -> Entry {
    Entry {
        id: id.into(),
        host_build: host.into(),
        version: version.into(),
        release_tag: format!("engines-{host}"),
        abi: abi.into(),
        host_api,
        min_android_api: 26,
        max_android_api: 37,
        asset: format!("{id}-{version}-{abi}.egengine"),
        size,
        sha256: hash,
    }
}
pub fn prepare(
    dir: &Path,
    host: &str,
    version: &str,
    sequence: u64,
    now: u64,
    arm7: Option<&str>,
) -> Result<Catalog> {
    let mut engines = Vec::new();
    for (abi, h) in [(ARM, Some(host)), (V7, arm7)] {
        let Some(h) = h else { continue };
        target(h, version)?;
        for id in IDS {
            let path = dir.join(format!("{id}-{version}-{abi}.egengine"));
            let (size, digest) = catalog::digest(&path)?;
            // entiny: check-pair rejects unreadable manifests before signing, so 1 is only the legacy default
            let api = crate::packaging::packs::host_api(&path).unwrap_or(1);
            engines.push(entry(id, h, version, abi, api, size, digest));
        }
    }
    Ok(Catalog {
        schema: 1,
        sequence,
        generated_at: now,
        expires_at: now + 365 * 86400,
        engines,
    })
}
pub fn sign_pair(
    dir: &Path,
    out: &Path,
    c: &Catalog,
    key: &SigningKey,
    pin: &VerifyingKey,
) -> Result<()> {
    let signed = catalog::sign(c, key)?;
    let checked = catalog::verify(&signed, pin, catalog::now(), c.sequence, false)?;
    let first = checked.engines.first().context("empty release")?;
    let expected = prepare(
        dir,
        &first.host_build,
        &first.version,
        c.sequence,
        c.generated_at,
        c.engines.get(2).map(|e| e.host_build.as_str()),
    )?;
    ensure!(checked == expected, "engine pair changed before signing");
    for e in checked.engines {
        e.check(&dir.join(&e.asset))?;
    }
    catalog::save(out, &signed, Some(pin))
}
// entiny: the higher sequence lets a client that read the Telegram mirror still accept the GitHub catalog
pub fn combine(
    c: &Catalog,
    previous: &Path,
    out: &Path,
    key: &SigningKey,
    pin: &VerifyingKey,
    previous_pin: &VerifyingKey,
) -> Result<usize> {
    let prior = catalog::verify(
        &catalog::load(previous)?,
        previous_pin,
        catalog::now(),
        1,
        true,
    )?;
    ensure!(prior.sequence < c.sequence, "previous catalog is not older");
    let mut combined = c.clone();
    combined.sequence += 1;
    let carried = prior
        .engines
        .into_iter()
        .filter(|old| c.engines.iter().all(|new| new.host_api != old.host_api));
    combined.engines.extend(carried);
    let signed = catalog::sign(&combined, key)?;
    let checked = catalog::verify(&signed, pin, catalog::now(), combined.sequence, false)?;
    ensure!(
        checked == combined,
        "combined catalog changed while signing"
    );
    catalog::save(out, &signed, Some(pin))?;
    Ok(combined.engines.len() - c.engines.len())
}
pub fn sign(o: Options) -> Result<()> {
    let catalog = prepare(
        &o.directory,
        &o.host,
        &o.version,
        o.sequence,
        catalog::now(),
        o.both.then_some(o.host.as_str()),
    )?;
    if o.preview {
        let key = SigningKey::random(&mut OsRng);
        sign_pair(&o.directory, &o.output, &catalog, &key, key.verifying_key())?;
        if let (Some(previous), Some(combined)) = (&o.previous, &o.combined) {
            let pin = key.verifying_key();
            combine(&catalog, previous, combined, &key, pin, &catalog::pin()?)?;
        }
        println!("Preview signed with an ephemeral key. Official clients will reject it.");
    } else {
        ensure!(o.release, "missing signing mode");
        workflow()?;
        let key = catalog::private(&env::var("ENGINE_SIGNING_KEY")?)?;
        let pin = catalog::pin()?;
        sign_pair(&o.directory, &o.output, &catalog, &key, &pin)?;
        if let (Some(previous), Some(combined)) = (&o.previous, &o.combined) {
            let count = combine(&catalog, previous, combined, &key, &pin, &pin)?;
            println!("Carried {count} older packages into the GitHub catalog");
        }
        println!(
            "Signed and verified {} packages for {}",
            catalog.engines.len(),
            o.host
        );
    }
    Ok(())
}
pub fn extend() -> Result<()> {
    workflow()?;
    let pin = catalog::pin()?;
    let now = catalog::now();
    let prior = catalog::verify(&catalog::load(Path::new("previous"))?, &pin, now, 1, false)?;
    let seq = env::var("GITHUB_RUN_ID")?.parse()?;
    let version = env::var("VERSION")?;
    let host = env::var("HOST")?;
    ensure!(
        prior.engines.len() == 2 && prior.sequence < seq && !version.contains('-'),
        "expected older stable ARM64 pair"
    );
    let old = &prior.engines[0].host_build;
    let dir = Path::new("packs");
    let c = prepare(dir, old, &version, seq, now, Some(&host))?;
    ensure!(
        host != *old && c.engines[..2] == prior.engines,
        "changed ARM64 packages"
    );
    sign_pair(
        dir,
        Path::new("signed"),
        &c,
        &catalog::private(&env::var("ENGINE_SIGNING_KEY")?)?,
        &pin,
    )
}
