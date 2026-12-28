use super::*;
#[test]
fn cli() {
    use clap::CommandFactory;
    Cli::command().debug_assert();
    assert!(
        Cli::try_parse_from([
            "engine",
            "release",
            "--preview",
            "packs",
            "signed",
            "host",
            "1.0.0",
            "1"
        ])
        .is_ok()
    );
}
use anyhow::Result;
use p256::{ecdsa::SigningKey, elliptic_curve::rand_core::OsRng, pkcs8::DecodePublicKey};
use std::io::Cursor;
#[test]
fn hook_bridge() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    for (name, body) in [
        (
            "android.util.Log",
            r#"
        public class Log {
            public static void e(String tag, String msg, Throwable t) { throw new AssertionError(t); }
        }
    "#,
        ),
        (
            "androidx.annotation.Nullable",
            r#"public @interface Nullable {}"#,
        ),
        (
            "org.lsposed.hiddenapibypass.HiddenApiBypass",
            r#"
        public class HiddenApiBypass {
            public static boolean addHiddenApiExemptions(String x) { throw new UnsupportedOperationException(); }
        }
    "#,
        ),
        (
            "desu.inugram.helpers.plugins.QuickJs",
            r#"
        public class QuickJs {
            public static class Companion { public static void ensureLoaded() {} }
        }
    "#,
        ),
        (
            "desu.inugram.helpers.plugins.platform.PluginXposed",
            r#"
        import java.lang.reflect.*;
        import java.util.function.Function;

        public class PluginXposed {
            public static final PluginXposed INSTANCE = new PluginXposed();
            public interface Layer {
                Object dispatch(Object receiver, Object[] args, Function<Object[], Object> next) throws Throwable;
            }
            public static Layer layer;
            public boolean ensureReady() { return true; }
            public Method attachLayer(Member m, Layer l) { layer = l; return (Method) m; }
            public boolean detachLayer(Member m, Layer l) { return true; }
            public static class Native {
                public static final Native INSTANCE = new Native();
                public Object nativeAllocateInstance(Class<?> c) { return null; }
                public boolean nativeIsHooked(Member t) { return false; }
                public boolean nativeDisableProfileSaver() { return false; }
            }
        }
    "#,
        ),
    ] {
        let (package, class) = name.rsplit_once('.').unwrap();
        fs::write(
            dir.join(format!("{class}.java")),
            format!("package {package};\n{body}"),
        )?;
    }
    fs::write(
        dir.join("Probe.java"),
        r#"
import de.robv.android.xposed.*;
import desu.inugram.helpers.plugins.platform.PluginXposed;

public class Probe {
    public Object outer(Object value) { throw new AssertionError(); }
    public static Object inner() { throw new AssertionError(); }

    public static void main(String[] args) throws Throwable {
        Probe self = new Probe();
        var failure = new IllegalStateException();
        XposedBridge.hookMethod(Probe.class.getMethod("inner"), new XC_MethodHook() {
            protected void beforeHookedMethod(MethodHookParam p) {
                assert p.thisObject == null && p.args.length == 0;
                p.setResult("nested");
            }
        });
        var inner = PluginXposed.layer;
        XposedBridge.hookMethod(Probe.class.getMethod("outer", Object.class), new XC_MethodHook() {
            protected void beforeHookedMethod(MethodHookParam p) throws Throwable {
                assert p.thisObject == self;
                p.args[0] = inner.dispatch(null, new Object[0], a -> { throw new AssertionError(); });
            }
            protected void afterHookedMethod(MethodHookParam p) {
                if (!p.hasThrowable()) p.setResult(p.getResult() + "!");
            }
        });
        var outer = PluginXposed.layer;
        Object[] values = {"input"};
        Object result = outer.dispatch(self, values, a -> {
            assert a == values;
            return a[0];
        });
        assert result.equals("nested!");
        try {
            outer.dispatch(self, values, a -> { throw failure; });
            throw new AssertionError();
        } catch (IllegalStateException e) {
            assert e == failure;
        }
    }
}
"#,
    )?;
    let xposed = root().join("exteragram/overlay/engine/java/de/robv/android/xposed");
    run(Command::new("javac")
        .args(["-encoding", "UTF-8", "-d"])
        .arg(dir)
        .args(paths(dir, "java")?)
        .args(
            [
                "XposedBridge.java",
                "XC_MethodHook.java",
                "callbacks/IXUnhook.java",
                "callbacks/XCallback.java",
            ]
            .map(|p| xposed.join(p)),
        ))?;
    run(Command::new("java")
        .args(["-ea", "-cp"])
        .arg(dir)
        .arg("Probe"))
}
#[test]
fn package_digest_and_read_limits() -> Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    let path = file.path();
    assert!(catalog::digest(path).is_err());

    let data: Vec<_> = (0..=255u8).cycle().take(256 * 1024 + 13).collect();
    fs::write(path, &data)?;
    let size = data.len() as u64;
    assert_eq!(catalog::digest(path)?, (size, sha(&data)));
    assert_eq!(read(path, size)?, data);
    assert!(read(path, size - 1).is_err());

    file.as_file().set_len(MAX + 1)?;
    assert!(catalog::digest(path).is_err());
    Ok(())
}
#[test]
fn signed_fixture_and_rejections() -> Result<()> {
    let dir = root().join("fixtures-catalog");
    let files = catalog::load(&dir)?;
    let key = p256::ecdsa::VerifyingKey::from_public_key_pem(&fs::read_to_string(
        dir.join("trusted-test-public-key.spki.txt"),
    )?)?;
    let now = 1797033600;
    let c = catalog::verify(&files, &key, now, 7, false)?;
    let e = &c.engines[0];
    e.check(&dir.join(&e.asset))?;
    assert!(catalog::verify(&files, &catalog::pin()?, now, 7, false).is_err());
    for (time, seq) in [
        (now, 8),
        (0, 1),
        (now, 0),
        (c.generated_at - 301, 1),
        (c.expires_at, 1),
        (catalog::SAFE + 1, 1),
    ] {
        assert!(catalog::verify(&files, &key, time, seq, false).is_err());
    }
    for bad in ["", "AAAA", "AA??", "AA===", "AA==\n\n"] {
        assert!(
            catalog::verify(
                &[files[0].clone(), bad.as_bytes().to_vec()],
                &key,
                now,
                1,
                false
            )
            .is_err()
        );
    }
    let mut changed = files.clone();
    changed[0].pop();
    assert!(catalog::verify(&changed, &key, now, 7, false).is_err());
    for b in [
        br#"{"a":1,"\u0061":2}"#.as_slice(),
        b"{}\x01",
        b"\xef\xbb\xbf{}",
        b"\xff",
    ] {
        assert!(archive::json(b).is_err())
    }
    for (k, v) in [
        ("schema", json!(2)),
        ("sequence", json!(0)),
        ("expiresAt", json!(c.generated_at)),
        ("engines", json!([e, e])),
        ("extra", json!(1)),
    ] {
        let mut obj = json!(c);
        obj[k] = v;
        assert!(catalog::parse(&serde_json::to_vec(&obj)?).is_err());
    }
    for (k, v) in [
        ("asset", json!("../x.egengine")),
        ("releaseTag", json!("bad/tag")),
        ("id", json!("other")),
        ("size", json!(0)),
        ("size", json!(MAX + 1)),
        ("hostApi", json!(0)),
        ("abi", json!("x86")),
        ("sha256", json!("A".repeat(64))),
        ("minAndroidApi", json!(23)),
        ("maxAndroidApi", json!(20)),
        ("hostBuild", json!("")),
        ("version", json!("x/y")),
        ("extra", json!(0)),
    ] {
        let mut obj = json!(c);
        obj["engines"][0][k] = v;
        assert!(catalog::parse(&serde_json::to_vec(&obj)?).is_err(), "{k}");
    }
    let key = SigningKey::random(&mut OsRng);
    let data = catalog::sign(&c, &key)?;
    let tmp = tempfile::tempdir()?;
    create(tmp.path().join("catalog.sig"), b"old")?;
    assert!(catalog::save(tmp.path(), &data, None).is_err());
    assert!(!tmp.path().join("catalog.json").exists());
    assert_eq!(fs::read(tmp.path().join("catalog.sig"))?, b"old");
    assert!(catalog::digest(tmp.path()).is_err());
    Ok(())
}
#[test]
fn release_and_mirror() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let key = SigningKey::random(&mut OsRng);
    let host = "a".repeat(40);
    let other = "b".repeat(40);
    let now = catalog::now();
    for bad in ["../", "0.1", "1.2.3+url", "1.2.3-../x"] {
        assert!(release::target(&host, bad).is_err());
    }
    assert!(release::prepare(dir, &host, "1.2.3", 10, now, None).is_err());
    for abi in [ARM, V7] {
        for id in IDS {
            create(
                dir.join(format!("{id}-1.2.3-{abi}.egengine")),
                id.as_bytes(),
            )?;
        }
    }
    let pair = release::prepare(dir, &host, "1.2.3", 10, now, None)?;
    let both = release::prepare(dir, &host, "1.2.3", 10, now, Some(&host))?;
    assert_eq!(both.engines.len(), 4);
    assert_eq!(pair.engines, both.engines[..2]);
    assert!(
        both.engines[2..]
            .iter()
            .all(|e| e.abi == V7 && e.host_build == host)
    );
    release::sign_pair(dir, &dir.join("both"), &both, &key, key.verifying_key())?;
    let c = release::prepare(dir, &host, "1.2.3", 10, now, Some(&other))?;
    assert_eq!(pair.engines, c.engines[..2]);
    let out = dir.join("signed");
    assert!(
        release::sign_pair(
            dir,
            &out,
            &c,
            &key,
            SigningKey::random(&mut OsRng).verifying_key()
        )
        .is_err()
    );
    release::sign_pair(dir, &out, &c, &key, key.verifying_key())?;
    let files = catalog::load(&out)?;
    let mut n = 0;
    let indexes = mirror::indexes(&c, &files, dir, |_| {
        let mut album = Vec::new();
        for e in &c.engines[n..n + 2] {
            n += 1;
            album.push(json!({"message_id":n,"document":{"file_name":e.asset,"file_size":e.size}}));
        }
        album.reverse();
        Ok(json!(album))
    })?;
    assert_eq!(indexes.len(), 2);
    assert!(indexes[0].ends_with("\n1\n2"));
    assert!(indexes[1].ends_with("\n1\n2\n3\n4"));
    assert!(mirror::indexes(&c, &files, dir, |_| Ok(json!([]))).is_err());
    for e in &c.engines {
        let path = dir.join(&e.asset);
        fs::write(&path, b"changed")?;
        assert!(mirror::indexes(&c, &files, dir, |_| panic!("premature upload")).is_err());
        assert!(release::sign_pair(dir, &dir.join("bad"), &c, &key, key.verifying_key()).is_err());
        fs::write(path, e.id.as_bytes())?;
    }
    Ok(())
}
fn put(b: &mut [u8], at: usize, n: usize, width: usize) {
    b[at..at + width].copy_from_slice(&n.to_le_bytes()[..width]);
}
fn dex(names: &[&str]) -> Vec<u8> {
    let n = names.len();
    let defs = 112 + 8 * n;
    let mut b = vec![0; defs + 32 * n];
    b[..8].copy_from_slice(b"dex\n039\0");
    for (i, name) in names.iter().enumerate() {
        let p = b.len();
        put(&mut b, 112 + i * 4, p, 4);
        put(&mut b, 112 + (n + i) * 4, i, 4);
        put(&mut b, defs + i * 32, i, 4);
        b.push(name.len() as u8);
        b.extend(name.as_bytes());
        b.push(0);
    }
    for (p, v) in [
        (32, b.len()),
        (36, 112),
        (40, 0x12345678),
        (56, n),
        (60, 112),
        (64, n),
        (68, 112 + 4 * n),
        (96, n),
        (100, defs),
    ] {
        put(&mut b, p, v, 4);
    }
    let hash = sha1::Sha1::digest(&b[32..]);
    b[12..32].copy_from_slice(&hash);
    let checksum = adler2::adler32_slice(&b[12..]);
    put(&mut b, 8, checksum as usize, 4);
    b
}
#[test]
fn host_guards() -> Result<()> {
    let mut host = dex::Classes::default();
    host.add(&dex(bridge::BRIDGE), false)?;
    bridge::check_host(&host.defs)?;
    for name in bridge::BRIDGE {
        let mut partial = host.defs.clone();
        partial.remove(*name);
        assert!(bridge::check_host(&partial).is_err());
    }
    for prefix in bridge::RUNTIMES {
        let mut leaked = host.defs.clone();
        leaked.insert(format!("{prefix}Engine;"));
        assert!(bridge::check_host(&leaked).is_err());
    }
    let mut all = host.defs.clone();
    all.insert("Lcom/exteragram/messenger/speech/VoiceRecognitionController;".to_string());
    bridge::check_host(&all)?;
    let mut leaked = all.clone();
    leaked.insert("Lcom/exteragram/messenger/speech/utils/FormatConverter;".to_string());
    assert!(bridge::check_host(&leaked).is_err());
    all.extend(bridge::SUBTITLE_BRIDGE.iter().map(|n| n.to_string()));
    bridge::check_host(&all)?;
    for n in bridge::SUBTITLE_BRIDGE {
        let mut partial = all.clone();
        partial.remove(*n);
        assert!(bridge::check_host(&partial).is_err());
    }
    assert!(bridge::dependencies(&host, &host).is_err());
    for r in [
        "Lcom/android/dx/TypeId;",
        "Lorg/telegram/Utilities;",
        "Lj$/util/Objects;",
        "Lfoo/Test$$ExternalSynthetic;",
    ] {
        let mut provider = dex::Classes::default();
        provider.refs.insert(r.into());
        assert!(bridge::dependencies(&host, &provider).is_err());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.apk");
    let mut files = Files::from([
        ("classes.dex".into(), dex(bridge::BRIDGE)),
        ("classes10.dex".into(), dex(&["Lx;"])),
    ]);
    fs::write(&path, archive::encode(&files, None)?)?;
    assert_eq!(
        bridge::classes(&path, true)?.defs.len(),
        bridge::BRIDGE.len() + 1
    );
    for (p, b) in [
        ("classes2.dex", dex(&["Lx;"])),
        ("classes2.dex", vec![]),
        ("assets/chaquopy/file", vec![]),
        ("a.egengine", vec![]),
        ("other.imy", vec![]),
        ("x/libpython3.so", vec![]),
        ("lib/arm64-v8a/scanner.so", vec![]),
        ("lib/armeabi-v7a/scanner.so", vec![]),
        ("lib/arm64-v8a/libshadowhook_nothing.so", vec![0; 1112]),
        ("lib/armeabi-v7a/libshadowhook_nothing.so", vec![0; 704]),
    ] {
        files.insert(p.into(), b);
        fs::write(&path, archive::encode(&files, None)?)?;
        assert!(bridge::classes(&path, true).is_err(), "{p}");
        files.remove(p);
    }
    Ok(())
}
fn elf(abi: &str, lib: &str, dependency: &str, exports: &[String]) -> Vec<u8> {
    let (w, h, p, s, sym) = if abi == V7 {
        (4, 52, 32, 40, 16)
    } else {
        (8, 64, 56, 64, 24)
    };
    let mut b = vec![0; 120];
    b[..7].copy_from_slice(&[127, b'E', b'L', b'F', if w == 4 { 1 } else { 2 }, 1, 1]);
    b.push(0);
    let mut indices = Vec::new();
    for n in [lib, dependency]
        .into_iter()
        .chain(exports.iter().map(String::as_str))
    {
        indices.push(b.len() - 120);
        b.extend(n.as_bytes());
        b.push(0);
    }
    let symbols = b.len();
    for &idx in &indices[2..] {
        let pos = b.len();
        b.resize(pos + sym, 0);
        put(&mut b, pos, idx, 4);
        let off = pos + if w == 4 { 12 } else { 4 };
        b[off] = 0x12;
        b[off + 2] = 1;
    }
    let dynamic = b.len();
    b.resize(dynamic + w * 6, 0);
    for (i, v) in [14, indices[0], 1, indices[1]].into_iter().enumerate() {
        put(&mut b, dynamic + i * w, v, w);
    }
    let table = b.len();
    b.resize(table + 4 * s, 0);
    for (i, v) in [
        (16, 3),
        (18, if w == 4 { 40 } else { 183 }),
        (h - 12, h),
        (h - 10, p),
        (h - 8, 1),
        (h - 6, s),
        (h - 4, 4),
    ] {
        put(&mut b, i, v, 2);
    }
    put(&mut b, 20, 1, 4);
    put(&mut b, 24 + w, h, w);
    put(&mut b, 24 + 2 * w, table, w);
    put(&mut b, h, 1, 4);
    let len = b.len();
    put(&mut b, h + 4 * w, len, w);
    put(&mut b, h + 5 * w, len, w);
    for (i, (kind, start, end, entry)) in [
        (3, 120, symbols, 0),
        (11, symbols, dynamic, sym),
        (6, dynamic, table, w * 2),
    ]
    .into_iter()
    .enumerate()
    {
        let pos = table + (i + 1) * s;
        put(&mut b, pos + 4, kind, 4);
        put(&mut b, pos + 8 + 2 * w, start, w);
        put(&mut b, pos + 8 + 3 * w, end - start, w);
        put(&mut b, pos + 8 + 4 * w, 1, 4);
        put(&mut b, pos + s - w, entry, w);
    }
    b
}
#[test]
fn native_packs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host = "f".repeat(40);
    for abi in [V7, ARM] {
        let mut files = Files::new();
        let mut exports = ["nativeCreate", "nativeEvaluate", "nativeDestroy"]
            .map(|n| format!("{}{n}", boundary::OWNERS[0].0))
            .to_vec();
        for lib in elf::INU {
            let b = elf(
                abi,
                lib,
                "libc.so",
                if lib == elf::INU[0] { &exports } else { &[] },
            );
            elf::audit(&b, lib, abi)?;
            assert!(elf::audit(&b, lib, if abi == ARM { V7 } else { ARM }).is_err());
            assert!(elf::audit(&b[..b.len() - 1], lib, abi).is_err());
            assert!(elf::audit(&b, "libwrong.so", abi).is_err());
            files.insert(format!("jni/{abi}/{lib}"), b);
        }
        let lib = elf::INU[0];
        for (dep, symbols) in [("libc.so", &[][..]), ("libmissing.so", &exports[..])] {
            assert!(elf::audit(&elf(abi, lib, dep, symbols), lib, abi).is_err());
        }
        exports.push("Java_bad_native".into());
        assert!(elf::audit(&elf(abi, lib, "libc.so", &exports), lib, abi).is_err());
        let out = tmp.path().join(abi);
        let other = out.with_extension("copy");
        for p in [&out, &other] {
            packs::pack(&files, p, "inugram", &host, "1.2.3", 1, abi)?;
        }
        assert_eq!(fs::read(&out)?, fs::read(&other)?);
        assert!(packs::pack(&files, &out, "inugram", &host, "1.2.3", 1, abi).is_err());
        files.insert("dex/classes.dex".into(), vec![1]);
        assert!(
            packs::pack(
                &files,
                &out.with_extension("bad"),
                "inugram",
                &host,
                "1.2.3",
                1,
                abi
            )
            .is_err()
        );
    }
    Ok(())
}
#[test]
fn bootstrap_and_archives() -> Result<()> {
    let zip = |n: &str| archive::encode(&Files::from([(n.into(), vec![1])]), None);
    let patched = assemble::rewrite(&zip("java/android/importer.pyc")?, true)?;
    let files = archive::nested(&patched, MAX)?;
    for (p, name) in [
        ("java/android/importer.py", "importer.py"),
        ("LICENSE-chaquopy.txt", "LICENSE-chaquopy.txt"),
    ] {
        assert_eq!(
            files[p],
            fs::read(root().join("extera-bootstrap").join(name))?
        );
    }
    assert!(!files.contains_key("java/android/importer.pyc"));
    assert!(assemble::rewrite(&zip("other")?, true).is_err());
    let entries = [
        "setuptools/cli.exe",
        "debugpy/_vendored/pydevd/debug.dll",
        "debugpy/_vendored/pydevd/pydevd_attach_to_process/attach_linux_amd64.so",
        "debugpy/__init__.py",
        "setuptools/__init__.py",
        "library/android.so",
        "other/unexpected.exe",
    ];
    let data = archive::encode(&entries.map(|p| (p.into(), vec![1])).into(), None)?;
    let filtered = archive::nested(&assemble::rewrite(&data, false)?, MAX)?;
    for (i, k) in entries.iter().enumerate() {
        assert_eq!(filtered.contains_key(*k), i >= 3);
    }
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for _ in 0..2 {
        z.start_file("same", zip::write::FileOptions::default())?;
    }
    let duplicate = z.finish()?.into_inner();
    assert!(archive::nested(&duplicate, MAX).is_err());
    assert!(archive::inspect_nested(&duplicate, MAX).is_err());
    for n in ["../x", "/file", "a//b", "a/./b", "a\\b", "x:y"] {
        assert!(archive::nested(&zip(n)?, MAX).is_err(), "{n}");
        assert!(archive::inspect_nested(&zip(n)?, MAX).is_err(), "{n}");
    }
    assert!(archive::nested(&zip("abc")?, 0).is_err());
    assert!(archive::inspect_nested(&zip("abc")?, 0).is_err());
    assert_eq!(
        archive::inspect_nested(&data, MAX)?,
        entries.into_iter().map(str::to_owned).collect()
    );
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file(
        "stored",
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )?;
    let payload = b"checksum test marker";
    z.write_all(payload)?;
    let mut corrupt = z.finish()?.into_inner();
    let offset = corrupt
        .windows(payload.len())
        .position(|b| b == payload)
        .unwrap();
    corrupt[offset] ^= 1;
    assert!(archive::inspect_nested(&corrupt, MAX).is_err());
    assert!(assemble::rewrite(&corrupt, false).is_err());
    Ok(())
}
#[test]
fn provider_inventory() -> Result<()> {
    let mut files = Files::from([("dex/classes.dex".into(), dex(&packs::REQUIRED))]);
    let lib = elf(ARM, "libx.so", "libc.so", &[]);
    for name in packs::PYTHON {
        files.insert(format!("jni/{ARM}/{name}"), lib.clone());
    }
    for name in [
        "bootstrap",
        "app",
        "stdlib-common",
        "stdlib-arm64-v8a",
        "requirements-common",
    ] {
        files.insert(
            format!("assets/chaquopy/{name}.imy"),
            archive::encode(&Files::new(), None)?,
        );
    }
    files.insert("assets/chaquopy/cacert.pem".into(), vec![1]);
    files.insert(
        "assets/chaquopy/bootstrap-native/arm64-v8a/java/chaquopy.so".into(),
        lib,
    );
    let mut modules: Files = packs::MODULES.map(|m| (format!("{m}.pyc"), vec![1])).into();
    let app = "assets/chaquopy/app.imy";
    files.insert(app.into(), archive::encode(&modules, None)?);
    let assets: BTreeMap<_, _> = files
        .iter()
        .filter_map(|(p, b)| p.strip_prefix(packs::PREFIX).map(|k| (k, sha(b))))
        .collect();
    files.insert(
        "assets/chaquopy/build.json".into(),
        serde_json::to_vec(&json!({"python_version":"3.11","assets":assets}))?,
    );
    assert_eq!(packs::extera(&files, ARM, false)?, packs::REQUIRED.len());
    for key in files.keys() {
        let mut bad = files.clone();
        bad.remove(key);
        assert!(packs::extera(&bad, ARM, false).is_err(), "{key}");
    }
    for name in ["Lorg/telegram/Test;", "Lde/robv/android/xposed/Test;"] {
        assert!(dex::Classes::default().add(&dex(&[name]), true).is_err());
    }
    for (key, data) in [
        ("dex/classes3.dex", dex(&["Lx;"])),
        ("dex/classes2.dex", dex(&packs::REQUIRED)),
        ("assets/chaquopy/unlisted", vec![1]),
        ("assets/chaquopy/cacert.pem", vec![2]),
        ("bad.apk", vec![]),
    ] {
        let mut bad = files.clone();
        bad.insert(key.into(), data);
        assert!(packs::extera(&bad, ARM, false).is_err());
    }
    for m in packs::MODULES {
        modules.remove(&format!("{m}.pyc"));
        files.insert(app.into(), archive::encode(&modules, None)?);
        assert!(
            packs::extera(&files, ARM, false)
                .unwrap_err()
                .to_string()
                .contains("module")
        );
    }
    Ok(())
}
