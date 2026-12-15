use super::*;
use anyhow::Result;
use sha1::Sha1;
#[derive(Default)]
pub struct Classes {
    pub defs: BTreeSet<String>,
    pub refs: BTreeSet<String>,
}
impl Classes {
    pub fn add(&mut self, d: &[u8], strict: bool) -> Result<()> {
        let u = |p: usize| u32::from_le_bytes(d[p..p + 4].try_into().unwrap()) as usize;
        ensure!(
            (112..=64 * 1024 * 1024).contains(&d.len())
                && d.starts_with(b"dex\n")
                && matches!(
                    &d[4..8],
                    b"035\0" | b"037\0" | b"038\0" | b"039\0" | b"040\0"
                )
                && u(32) == d.len()
                && u(36) == 112
                && u(40) == 0x12345678,
            "invalid DEX header"
        );
        ensure!(
            Sha1::digest(&d[32..])[..] == d[12..32]
                && adler2::adler32_slice(&d[12..]) as usize == u(8),
            "invalid DEX checksum"
        );
        let table = |p, w| -> Result<Vec<usize>> {
            let (count, start) = (u(p), u(p + 4));
            ensure!(
                count <= 2_000_000
                    && (start >= 112 || count == 0)
                    && start <= d.len()
                    && count * w <= d.len() - start,
                "invalid DEX table"
            );
            Ok((0..count).map(|i| u(start + i * w)).collect())
        };
        let strings = table(56, 4)?;
        let mut types = Vec::new();
        for idx in table(64, 4)? {
            let mut pos = *strings.get(idx).context("invalid type index")?;
            let mut len = 0u64;
            for i in 0..5 {
                let b = *d.get(pos).context("truncated DEX string")?;
                pos += 1;
                len |= ((b & 127) as u64) << (7 * i);
                if b < 128 {
                    break;
                }
                ensure!(i < 4, "invalid DEX length");
            }
            let end = d[pos..]
                .iter()
                .take(4097)
                .position(|b| *b == 0)
                .context("invalid descriptor")?;
            ensure!(end > 0, "empty descriptor");
            let name = &d[pos..pos + end];
            types.push((name, len));
            let s = String::from_utf8_lossy(name);
            let r = s.trim_start_matches('[');
            if r.starts_with('L') {
                self.refs.insert(r.into());
            }
        }
        let descriptor = Regex::new(r"^L[A-Za-z0-9_$/-]+;$")?;
        let ui = Regex::new(
            r"^Ldesu/inugram/(?:helpers/plugins/Python(?:PluginUi|PluginTitles|MenuBridge)|ui/settings/Python(?:EngineSettingsActivity|EnginePluginList|PluginPermissionsActivity|PluginSettingsActivity))(?:\$[A-Za-z0-9_$-]+)?;$",
        )?;
        for idx in table(96, 32)? {
            let &(bytes, len) = types.get(idx).context("invalid class index")?;
            let name = String::from_utf8_lossy(bytes);
            ensure!(
                name.starts_with('L') && name.ends_with(';'),
                "invalid definition"
            );
            if strict {
                ensure!(
                    descriptor.is_match(&name) && name.len() as u64 == len,
                    "invalid provider class {name}"
                );
                ensure!(
                    ui.is_match(&name)
                        || ![
                            "Landroid/",
                            "Landroidx/",
                            "Ljava/",
                            "Ljavax/",
                            "Lsun/",
                            "Lkotlin/",
                            "Lkotlinx/",
                            "Lorg/telegram/",
                            "Ldesu/inugram/",
                            "Lua/lezneve/pluginguard/",
                            "Lde/robv/android/xposed/"
                        ]
                        .iter()
                        .any(|p| name.starts_with(p)),
                    "host-owned class {name}"
                );
            }
            ensure!(self.defs.insert(name.to_string()), "duplicate class {name}");
        }
        Ok(())
    }
}
pub fn is_dex(name: &str) -> bool {
    static RE: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"^classes(?:[2-9]|[1-9][0-9]+)?\.dex$").unwrap());
    RE.is_match(name)
}
