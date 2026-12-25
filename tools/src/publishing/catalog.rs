use super::*;
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use p256::{
    ecdsa::{
        Signature, SigningKey, VerifyingKey,
        signature::{Signer, Verifier},
    },
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey, LineEnding},
};
use serde::{Deserialize, Serialize};
pub const SAFE: u64 = 9007199254740991;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Catalog {
    pub schema: u8,
    pub sequence: u64,
    pub generated_at: u64,
    pub expires_at: u64,
    pub engines: Vec<Entry>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub host_build: String,
    pub version: String,
    pub release_tag: String,
    pub abi: String,
    pub host_api: u16,
    pub min_android_api: u16,
    pub max_android_api: u16,
    pub asset: String,
    pub size: u64,
    pub sha256: String,
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn parse(data: &[u8]) -> Result<Catalog> {
    ensure!(data.len() <= 65536, "oversized catalog");
    let val = archive::json(data)?;
    ensure!(
        val.get("engines")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().all(Value::is_object)),
        "invalid catalog"
    );
    let c: Catalog = serde_json::from_value(val)?;
    validate(&c)?;
    Ok(c)
}
pub fn validate(c: &Catalog) -> Result<()> {
    ensure!(
        c.schema == 1
            && (1..=SAFE).contains(&c.sequence)
            && c.generated_at > 0
            && c.generated_at < c.expires_at
            && c.expires_at <= SAFE
            && c.engines.len() <= 64,
        "invalid catalog fields"
    );
    let mut keys = BTreeSet::new();
    let token = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$")?;
    let host = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:+-]{0,127}$")?;
    let asset = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,119}\.egengine$")?;
    for e in &c.engines {
        ensure!(
            IDS.contains(&e.id.as_str())
                && token.is_match(&e.version)
                && host.is_match(&e.host_build)
                && token.is_match(&e.release_tag)
                && asset.is_match(&e.asset),
            "invalid catalog identity"
        );
        ensure!(
            e.host_api > 0
                && [ARM, V7, "x86_64"].contains(&e.abi.as_str())
                && e.min_android_api >= 24
                && e.max_android_api <= 1000
                && e.min_android_api <= e.max_android_api
                && hex(&e.sha256, 64)
                && (1..=MAX).contains(&e.size),
            "invalid catalog target or digest"
        );
        ensure!(
            keys.insert((&e.id, &e.host_build, e.host_api, &e.abi)),
            "duplicate engine target"
        );
    }
    Ok(())
}
pub fn trust(path: &Path) -> Result<VerifyingKey> {
    let data = read(path, 16384)?;
    let text = std::str::from_utf8(&data)?.trim();
    let der = B64.decode(text)?;
    let key = VerifyingKey::from_public_key_der(&der)?;
    ensure!(
        text.len() == 124 && key.to_public_key_der()?.as_bytes() == der,
        "noncanonical key"
    );
    Ok(key)
}
pub fn pin() -> Result<VerifyingKey> {
    trust(&root().join("public-key.spki"))
}
pub fn private(text: &str) -> Result<SigningKey> {
    ensure!(
        text.starts_with("-----BEGIN PRIVATE KEY-----"),
        "expected PKCS#8 private key"
    );
    Ok(SigningKey::from_pkcs8_pem(text)?)
}
pub fn sign(c: &Catalog, key: &SigningKey) -> Result<[Vec<u8>; 2]> {
    validate(c)?;
    let mut bytes = serde_json::to_vec(c)?;
    bytes.push(b'\n');
    ensure!(bytes.len() <= 65536, "oversized catalog");
    let sig: Signature = key.sign(&bytes);
    Ok([
        bytes,
        format!("{}\n", B64.encode(sig.to_der().as_bytes())).into_bytes(),
    ])
}
/// Base64 payload and signature on separate lines, so one file carries both.
pub fn sign_text(data: &[u8], key: &SigningKey, pin: &VerifyingKey) -> Result<String> {
    let signature: Signature = key.sign(data);
    pin.verify(data, &signature)?;
    Ok(format!(
        "{}\n{}\n",
        B64.encode(data),
        B64.encode(signature.to_der().as_bytes())
    ))
}
pub fn verify(
    files: &[Vec<u8>; 2],
    key: &VerifyingKey,
    clock: u64,
    min: u64,
    renew: bool,
) -> Result<Catalog> {
    let [data, signature] = files;
    ensure!(
        (1..=65536).contains(&data.len())
            && signature.len() <= 128
            && (1..=SAFE).contains(&clock)
            && (1..=SAFE).contains(&min),
        "invalid signed catalog inputs"
    );
    let bytes = B64.decode(signature.strip_suffix(b"\n").unwrap_or(signature))?;
    ensure!((8..=72).contains(&bytes.len()), "invalid signature");
    key.verify(data, &Signature::from_der(&bytes)?)?;
    let c = parse(data)?;
    ensure!(
        c.sequence >= min && c.generated_at <= clock + 300,
        "rollback or future catalog"
    );
    ensure!(renew || c.expires_at > clock, "catalog expired");
    Ok(c)
}
pub fn load(dir: &Path) -> Result<[Vec<u8>; 2]> {
    Ok([
        read(dir.join(META[0]), 65536)?,
        read(dir.join(META[1]), 128)?,
    ])
}
pub fn save(out: &Path, files: &[Vec<u8>; 2], pin: Option<&VerifyingKey>) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(pin.is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(out)?;
    let first = out.join(META[0]);
    create(&first, &files[0])?;
    if let Err(err) = create(out.join(META[1]), &files[1]) {
        fs::remove_file(first)?;
        return Err(err);
    }
    if let Some(key) = pin {
        create(
            out.join("public-key.spki.pem"),
            key.to_public_key_pem(LineEnding::LF)?.as_bytes(),
        )?;
    }
    Ok(())
}
pub fn digest(path: &Path) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let size = copy_checked(path, MAX, &mut hash)?;
    ensure!(size > 0, "empty package");
    Ok((size, format!("{:x}", hash.finalize())))
}
impl Entry {
    pub fn check(&self, p: &Path) -> Result<()> {
        let (size, hash) = digest(p)?;
        ensure!(
            size == self.size && hash == self.sha256,
            "package mismatch {}",
            self.asset
        );
        Ok(())
    }
}
#[derive(Subcommand)]
pub enum Action {
    Digest {
        package: PathBuf,
    },
    Sign {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        private_key: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
    },
    Verify {
        #[arg(long)]
        catalog: PathBuf,
        #[arg(long)]
        signature: PathBuf,
        #[arg(long)]
        public_key: PathBuf,
        #[arg(long)]
        engine: String,
        #[arg(long)]
        host_build: String,
        #[arg(long)]
        host_api: u16,
        #[arg(long)]
        abi: String,
        #[arg(long)]
        android_api: u16,
        #[arg(long)]
        min_sequence: u64,
        #[arg(long)]
        package: PathBuf,
        #[arg(long)]
        now: Option<u64>,
    },
}
pub fn run_cli(action: Action) -> Result<()> {
    match action {
        Action::Digest { package } => {
            let (size, hash) = digest(&package)?;
            println!("{}", json!({"size":size,"sha256":hash}));
        }
        Action::Sign {
            input,
            private_key,
            out_dir,
        } => {
            let c = parse(&read(input, 65536)?)?;
            save(
                &out_dir,
                &sign(
                    &c,
                    &private(std::str::from_utf8(&read(private_key, 16384)?)?)?,
                )?,
                None,
            )?;
            println!("Signed catalog.json and catalog.sig");
        }
        Action::Verify {
            catalog,
            signature,
            public_key,
            engine,
            host_build,
            host_api,
            abi,
            android_api,
            min_sequence,
            package,
            now: clock,
        } => {
            let pem = read(public_key, 16384)?;
            ensure!(
                pem.starts_with(b"-----BEGIN PUBLIC KEY-----"),
                "expected SPKI PEM"
            );
            let key = VerifyingKey::from_public_key_pem(std::str::from_utf8(&pem)?)?;
            let c = verify(
                &[read(catalog, 65536)?, read(signature, 128)?],
                &key,
                clock.unwrap_or_else(now),
                min_sequence,
                false,
            )?;
            let e = c
                .engines
                .iter()
                .find(|e| {
                    e.id == engine
                        && e.host_build == host_build
                        && e.host_api == host_api
                        && e.abi == abi
                        && (e.min_android_api..=e.max_android_api).contains(&android_api)
                })
                .context("no compatible engine")?;
            e.check(&package)?;
            println!(
                "{}",
                json!({"verified":true,"id":engine,"version":e.version,"hostBuild":host_build,"abi":abi,"sha256":e.sha256,"sequence":c.sequence,"source":format!("https://github.com/{REPO}/releases/download/{}/{}",e.release_tag,e.asset),"executable":false})
            );
        }
    }
    Ok(())
}
