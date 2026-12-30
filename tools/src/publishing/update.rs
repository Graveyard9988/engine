use super::*;
use anyhow::Result;
use catalog::{Catalog, Entry};
use serde::Deserialize;
#[derive(clap::Args)]
pub struct Options {
    #[arg(long, required_unless_present = "publish", conflicts_with = "publish")]
    check: bool,
    #[arg(long)]
    publish: bool,
    #[arg(value_parser=["preview","release"])]
    channel: String,
}
#[derive(clap::Args)]
pub struct Review {
    draft: u64,
    host: String,
    version: String,
    inu: String,
    extera: String,
    #[arg(long)]
    publish: bool,
}
#[derive(Clone, Deserialize, Debug)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    state: String,
    digest: Option<String>,
}
#[derive(Clone, Deserialize)]
struct Release {
    id: u64,
    tag_name: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    immutable: bool,
    assets: Vec<Asset>,
}
type Assets = BTreeMap<String, Asset>;
impl Release {
    fn assets(&self) -> Result<Assets> {
        let mut assets = Assets::new();
        for a in &self.assets {
            ensure!(
                (1..=catalog::SAFE).contains(&a.id)
                    && assets.insert(a.name.clone(), a.clone()).is_none(),
                "invalid or duplicate asset"
            );
        }
        Ok(assets)
    }
}
impl Asset {
    fn matches(&self, size: u64, h: &str) -> bool {
        self.state == "uploaded"
            && self.size == size
            && self.digest.as_deref() == Some(&format!("sha256:{h}"))
    }
}
trait Remote {
    fn release(&mut self, tag: &str) -> Result<Release>;
    fn download(&mut self, asset: &Asset) -> Result<Vec<u8>>;
    fn upload(&mut self, tag: &str, path: &Path, name: &str) -> Result<()>;
    fn rename(&mut self, id: u64, to: &str) -> Result<()>;
}
struct Github;
fn api(endpoint: &str, args: &[&str], limit: u64) -> Result<Vec<u8>> {
    use std::process::Stdio;
    let mut child = Command::new("gh")
        .args(["api", &format!("repos/{REPO}/releases/{endpoint}")])
        .args(args)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut data = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        let _ = child.kill();
    }
    ensure!(
        child.wait()?.success() && data.len() as u64 <= limit,
        "failed or oversized GitHub response"
    );
    Ok(data)
}
impl Remote for Github {
    fn release(&mut self, tag: &str) -> Result<Release> {
        Ok(serde_json::from_slice(&api(
            &format!("tags/{tag}"),
            &[],
            8 << 20,
        )?)?)
    }
    fn download(&mut self, a: &Asset) -> Result<Vec<u8>> {
        api(
            &format!("assets/{}", a.id),
            &["-H", "Accept: application/octet-stream"],
            a.size,
        )
    }
    fn upload(&mut self, tag: &str, path: &Path, name: &str) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join(name);
        fs::copy(path, &file)?;
        run(Command::new("gh")
            .args(["release", "upload", tag, "--repo", REPO])
            .arg(file))
    }
    fn rename(&mut self, id: u64, to: &str) -> Result<()> {
        api(
            &format!("assets/{id}"),
            &["--method", "PATCH", "-f", &format!("name={to}")],
            8 << 20,
        )?;
        Ok(())
    }
}
fn parts(v: &str) -> Result<Vec<(bool, usize, &str)>> {
    ensure!(
        v.len() <= 80
            && pattern(
                r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?$",
                v
            ),
        "invalid version"
    );
    let (base, suffix) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    let mut fields = Vec::new();
    for part in base
        .split('.')
        .chain([if suffix.is_some() { "0" } else { "1" }])
        .chain(suffix.into_iter().flat_map(|s| s.split('.')))
    {
        let numeric = part.bytes().all(|b| b.is_ascii_digit());
        ensure!(
            !numeric || part.len() == 1 || !part.starts_with('0'),
            "noncanonical number"
        );
        fields.push((!numeric, if numeric { part.len() } else { 0 }, part));
    }
    Ok(fields)
}
fn check_pair(c: &Catalog, host: &str, version: &str) -> Result<()> {
    release::target(host, version)?;
    ensure!(c.engines.len() == 2, "incomplete pair");
    for id in IDS {
        let e = c
            .engines
            .iter()
            .find(|e| e.id == id)
            .context("missing engine")?;
        ensure!(
            *e == release::entry(id, host, version, ARM, e.host_api, e.size, e.sha256.clone()),
            "unexpected target"
        );
    }
    Ok(())
}
fn verified(assets: &Assets, entries: &[Entry]) -> Result<()> {
    for e in entries {
        ensure!(
            assets
                .get(&e.asset)
                .is_some_and(|a| a.matches(e.size, &e.sha256)),
            "digest mismatch {}",
            e.asset
        );
    }
    Ok(())
}
struct Update {
    host: String,
    version: String,
    preview: bool,
    seq: u64,
    key: p256::ecdsa::VerifyingKey,
    now: u64,
}
impl Update {
    fn current(&self, r: &mut impl Remote, id: Option<u64>) -> Result<(u64, Assets)> {
        let tag = format!("engines-{}", self.host);
        let rel = r.release(&tag)?;
        ensure!(
            rel.tag_name == tag
                && !rel.draft
                && !rel.immutable
                && rel.prerelease == self.preview
                && (1..=catalog::SAFE).contains(&rel.id)
                && id.is_none_or(|x| x == rel.id),
            "wrong channel, immutable or changed release"
        );
        Ok((rel.id, rel.assets()?))
    }
    fn apply(&self, r: &mut impl Remote, base: &Path, publish: bool) -> Result<()> {
        release::target(&self.host, &self.version)?;
        let (id, assets) = self.current(r, None)?;
        let mut meta = [vec![], vec![]];
        for (i, name) in META.iter().enumerate() {
            let a = assets.get(*name).context("missing release metadata")?;
            ensure!(
                (1..=[65536, 128][i]).contains(&a.size),
                "invalid metadata size"
            );
            meta[i] = r.download(a)?;
            ensure!(
                a.matches(meta[i].len() as u64, &sha(&meta[i])),
                "changed metadata"
            );
        }
        let previous = catalog::verify(&meta, &self.key, self.now, 1, true)?;
        let old = &previous.engines.first().context("empty release")?.version;
        check_pair(&previous, &self.host, old)?;
        verified(&assets, &previous.engines)?;
        ensure!(
            (1..=catalog::SAFE).contains(&self.seq)
                && self.seq > previous.sequence
                && parts(&self.version)? > parts(old)?,
            "sequence and version must increase"
        );
        let tag = format!("engines-{}", self.host);
        println!("Update {tag} {old} -> {}", self.version);
        if !publish {
            return Ok(());
        }
        let signed = base.join("signed");
        let packs = base.join("packs");
        let files = catalog::load(&signed)?;
        let next = catalog::verify(&files, &self.key, self.now, self.seq, false)?;
        ensure!(
            next.sequence == self.seq && next.generated_at >= previous.generated_at,
            "unexpected sequence or time"
        );
        check_pair(&next, &self.host, &self.version)?;
        let mut uploads = Vec::new();
        for e in &next.engines {
            let path = packs.join(&e.asset);
            e.check(&path)?;
            uploads.push((path, e.asset.clone(), e.size, e.sha256.clone()));
        }
        let backups =
            META.map(|name| name.replace("catalog.", &format!("catalog-{}.", previous.sequence)));
        let mut names = Vec::new();
        for (name, data) in META.iter().zip(&files) {
            let hash = sha(data);
            let tmp = format!("next-{}-{}-{name}", self.seq, &hash[..16]);
            uploads.push((signed.join(name), tmp.clone(), data.len() as u64, hash));
            names.push(tmp);
        }
        ensure!(
            !backups.iter().any(|k| assets.contains_key(k)),
            "backup already exists"
        );
        for (_, name, size, hash) in &uploads {
            ensure!(
                assets.get(name).is_none_or(|a| a.matches(*size, hash)),
                "conflicting upload"
            );
        }
        for (path, name, _, _) in &uploads {
            if !assets.contains_key(name) {
                r.upload(&tag, path, name)?;
            }
        }
        let staged = self.current(r, Some(id))?.1;
        ensure!(
            !backups.iter().any(|k| staged.contains_key(k)),
            "backup appeared"
        );
        verified(&staged, &previous.engines)?;
        for (_, name, size, hash) in &uploads {
            ensure!(
                staged.get(name).is_some_and(|a| a.matches(*size, hash)),
                "unverified upload"
            );
        }
        for k in META {
            ensure!(
                staged
                    .get(k)
                    .is_some_and(|a| a.id == assets[k].id && a.digest == assets[k].digest),
                "catalog changed during upload"
            );
        }
        let moves: Vec<_> = META
            .iter()
            .enumerate()
            .map(|(i, k)| (&staged[*k], backups[i].as_str()))
            .chain(names.iter().enumerate().map(|(i, k)| (&staged[k], META[i])))
            .collect();
        for (i, (a, to)) in moves.iter().enumerate() {
            if let Err(e) = r.rename(a.id, to) {
                let current = self.current(r, Some(id))?.1;
                if moves
                    .iter()
                    .all(|(x, k)| current.get(*k).is_some_and(|y| y.id == x.id))
                {
                    break;
                }
                for (x, k) in moves[..=i].iter().rev() {
                    if current.get(*k).is_some_and(|y| y.id == x.id) {
                        r.rename(x.id, &x.name)?;
                    }
                }
                let restored = self.current(r, Some(id))?.1;
                ensure!(
                    META.iter()
                        .all(|k| restored.get(*k).is_some_and(|a| a.id == assets[*k].id)),
                    "check release metadata manually"
                );
                return Err(e);
            }
        }
        let live = self.current(r, Some(id))?.1;
        verified(&live, &previous.engines)?;
        verified(&live, &next.engines)?;
        for (a, k) in moves {
            ensure!(
                live.get(k)
                    .is_some_and(|b| b.id == a.id && b.digest == a.digest),
                "check final assets"
            );
        }
        Ok(())
    }
}
pub fn update(o: Options) -> Result<()> {
    release::workflow()?;
    ensure!(
        env::var("UPDATE_EXISTING")? == "true",
        "update flag required"
    );
    Update {
        host: env::var("HOST")?,
        version: env::var("VERSION")?,
        seq: env::var("GITHUB_RUN_ID")?.parse()?,
        preview: o.channel == "preview",
        key: catalog::pin()?,
        now: catalog::now(),
    }
    .apply(&mut Github, Path::new("."), o.publish)
}
fn validate_draft(o: &Review, rel: &Release, update: bool) -> Result<Assets> {
    release::target(&o.host, &o.version)?;
    ensure!(
        o.version.contains('-') && !(update && o.publish),
        "invalid preview mode"
    );
    let mut tag = format!("engines-{}", o.host);
    if update {
        tag.push('-');
        tag.push_str(&o.version);
    }
    ensure!(
        rel.id == o.draft && rel.draft && rel.prerelease && rel.tag_name == tag,
        "unexpected preview draft"
    );
    let assets = rel.assets()?;
    let mut expected = BTreeMap::new();
    for (id, h) in IDS.into_iter().zip([&o.inu, &o.extera]) {
        ensure!(hex(h, 64), "invalid approved digest");
        expected.insert(format!("{id}-{}-{}.egengine", o.version, abi()?), h.clone());
    }
    if o.publish {
        for (k, b) in META.into_iter().zip(catalog::load(Path::new("signed"))?) {
            expected.insert(k.into(), sha(&b));
        }
    }
    ensure!(assets.len() == expected.len(), "unexpected draft assets");
    for (k, h) in expected {
        ensure!(
            assets
                .get(&k)
                .is_some_and(|a| (1..=MAX).contains(&a.size) && a.matches(a.size, &h)),
            "draft asset mismatch {k}"
        );
    }
    Ok(assets)
}
pub fn review(o: Review) -> Result<()> {
    ensure!(o.draft > 0, "invalid draft id");
    let endpoint = o.draft.to_string();
    let rel = serde_json::from_slice(&api(&endpoint, &[], 8 << 20)?)?;
    let assets = validate_draft(
        &o,
        &rel,
        env::var("UPDATE_EXISTING").as_deref() == Ok("true"),
    )?;
    if o.publish {
        let url = api(
            &endpoint,
            &[
                "--method",
                "PATCH",
                "-F",
                "draft=false",
                "-F",
                "prerelease=true",
                "-f",
                "make_latest=false",
                "--jq",
                ".html_url",
            ],
            8192,
        )?;
        println!("{}", String::from_utf8(url)?);
        return Ok(());
    }
    let dir = Path::new("packs");
    fs::create_dir(dir)?;
    for (n, a) in assets {
        let b = Github.download(&a)?;
        ensure!(a.matches(b.len() as u64, &sha(&b)), "changed download");
        create(dir.join(n), &b)?;
    }
    packs::pair(dir, &o.host, &o.version, None)
}

#[cfg(test)]
mod tests;
