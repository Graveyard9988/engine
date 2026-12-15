use super::*;
use p256::{ecdsa::SigningKey, elliptic_curve::rand_core::OsRng};

struct Server {
    release: Release,
    data: BTreeMap<u64, Vec<u8>>,
    calls: usize,
    fail: Option<(usize, bool)>,
    corrupt: bool,
}
impl Server {
    fn add(&mut self, name: &str, b: Vec<u8>) {
        let id = self.data.len() as u64 + 1;
        self.release.assets.push(Asset {
            id,
            name: name.into(),
            size: b.len() as u64,
            state: "uploaded".into(),
            digest: Some(format!("sha256:{}", sha(&b))),
        });
        self.data.insert(id, b);
    }
}
impl Remote for Server {
    fn release(&mut self, _: &str) -> Result<Release> {
        Ok(self.release.clone())
    }
    fn download(&mut self, a: &Asset) -> Result<Vec<u8>> {
        Ok(self.data[&a.id].clone())
    }
    fn upload(&mut self, _: &str, p: &Path, name: &str) -> Result<()> {
        let mut b = fs::read(p)?;
        if self.corrupt {
            b.push(1);
        }
        self.add(name, b);
        Ok(())
    }
    fn rename(&mut self, id: u64, to: &str) -> Result<()> {
        self.calls += 1;
        ensure!(self.fail != Some((self.calls, false)), "network failure");
        ensure!(!self.release.assets.iter().any(|a| a.name == to), "clobber");
        self.release
            .assets
            .iter_mut()
            .find(|a| a.id == id)
            .unwrap()
            .name = to.into();
        ensure!(self.fail != Some((self.calls, true)), "lost reply");
        Ok(())
    }
}
fn fixture(preview: bool) -> Result<(tempfile::TempDir, Server, Update)> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path();
    let packs = base.join("packs");
    fs::create_dir(&packs)?;
    let host = "b".repeat(40);
    let now = catalog::now();
    let key = SigningKey::random(&mut OsRng);
    let mut r = Server {
        release: Release {
            id: 7,
            tag_name: format!("engines-{host}"),
            draft: false,
            prerelease: preview,
            immutable: false,
            assets: vec![],
        },
        data: BTreeMap::new(),
        calls: 0,
        fail: None,
        corrupt: false,
    };
    for (version, seq, time) in [("1.0.0", 1, now - 366 * 86400), ("1.0.1", 2, now)] {
        for id in IDS {
            let name = format!("{id}-{version}-{ARM}.egengine");
            let b = name.as_bytes().to_vec();
            fs::write(packs.join(&name), &b)?;
            if seq == 1 {
                r.add(&name, b);
            }
        }
        let c = release::prepare(&packs, &host, version, seq, time, None)?;
        let signed = catalog::sign(&c, &key)?;
        if seq == 1 {
            for (name, b) in META.into_iter().zip(signed) {
                r.add(name, b);
            }
        } else {
            catalog::save(&base.join("signed"), &signed, None)?;
        }
    }
    Ok((
        tmp,
        r,
        Update {
            host,
            version: "1.0.1".into(),
            preview,
            seq: 2,
            key: *key.verifying_key(),
            now,
        },
    ))
}
#[test]
fn versions() -> Result<()> {
    for (a, b) in [
        ("1.0.0", "1.0.0-rc.1"),
        ("1.0.0-beta.11", "1.0.0-beta.2"),
        ("1.0.0-rc.1", "1.0.0-beta.12"),
        ("1.0.0-beta.2", "1.0.0-beta"),
        ("1.10.0", "1.9.9"),
        ("1.0.0-alpha", "1.0.0-42"),
    ] {
        assert!(parts(a)? > parts(b)?);
    }
    for v in ["0.1.01", "1.2", "1.0.0-1.", "1.0.0-beta.01", "1.0.0--..x"] {
        assert!(parts(v).is_err());
    }
    Ok(())
}
#[test]
fn restore_each_transition_and_retry() -> Result<()> {
    for preview in [false, true] {
        for lost in [false, true] {
            for i in 1..=4 {
                let (dir, mut remote, update) = fixture(preview)?;
                let initial = remote.release.assets()?;
                remote.fail = Some((i, lost));
                let result = update.apply(&mut remote, dir.path(), true);
                if i == 4 && lost {
                    result?;
                } else {
                    assert!(result.is_err());
                    for name in META {
                        assert_eq!(initial[name].id, remote.release.assets()?[name].id);
                    }
                    remote.fail = None;
                    update.apply(&mut remote, dir.path(), true)?;
                }
                let live = remote.release.assets()?;
                assert_eq!(live.len(), 8);
                for name in META {
                    assert_eq!(
                        initial[name].id,
                        live[&name.replace("catalog.", "catalog-1.")].id
                    );
                    assert_ne!(initial[name].id, live[name].id);
                }
            }
        }
    }
    Ok(())
}
#[test]
fn reject_before_switch() -> Result<()> {
    for case in 0..11 {
        let (dir, mut remote, mut update) = fixture(false)?;
        match case {
            0 => remote.release.immutable = true,
            1 => remote.release.draft = true,
            2 => update.preview = true,
            3 => update.seq = 1,
            4 => update.version = "0.9.0".into(),
            5 => update.key = *SigningKey::random(&mut OsRng).verifying_key(),
            6 => remote.release.assets[0].digest = None,
            7 => remote.corrupt = true,
            8 => fs::write(dir.path().join("signed/catalog.sig"), b"wrong")?,
            9 => update.now += 366 * 86400,
            _ => {
                remote.release.assets.remove(0);
            }
        }
        assert!(
            update.apply(&mut remote, dir.path(), true).is_err(),
            "{case}"
        );
        assert_eq!(remote.calls, 0);
    }
    Ok(())
}
#[test]
fn reviewed_preview() -> Result<()> {
    let (_, mut remote, u) = fixture(true)?;
    let r = &mut remote.release;
    r.draft = true;
    r.assets.truncate(2);
    let mut o = Review {
        draft: r.id,
        host: u.host,
        version: "1.0.0-test".into(),
        inu: sha(&remote.data[&1]),
        extera: sha(&remote.data[&2]),
        publish: false,
    };
    for a in &mut r.assets {
        a.name = a.name.replace("1.0.0", &o.version);
    }
    validate_draft(&o, r, false)?;
    assert!(validate_draft(&o, r, true).is_err());
    r.tag_name += &format!("-{}", o.version);
    validate_draft(&o, r, true)?;
    o.publish = true;
    assert!(validate_draft(&o, r, true).is_err());
    o.publish = false;
    r.assets.push(r.assets[0].clone());
    assert!(validate_draft(&o, r, true).is_err());
    r.assets.pop();
    r.assets[0].digest = None;
    assert!(validate_draft(&o, r, true).is_err());
    Ok(())
}
