use super::*;
use anyhow::Result;
use pyo3::{
    prelude::*,
    types::{PyBytes, PyInt, PyList},
};
type Names = BTreeSet<String>;
fn body<'py>(py: Python<'py>, file: &Path) -> Result<Bound<'py, PyList>> {
    let bytes = read(file, MAX)?;
    let src = PyBytes::new(py, &bytes);
    let path = file.to_string_lossy();
    py.import("builtins")?
        .call_method1("compile", (&src, path.as_ref(), "exec"))?;
    py.import("ast")?
        .call_method1("parse", (&src, path.as_ref()))?
        .getattr("body")?
        .cast_into::<PyList>()
        .map_err(|e| anyhow::anyhow!("{e}"))
}
fn declarations(nodes: &Bound<'_, PyList>, snapshot: bool, nested: bool) -> Result<Names> {
    let mut names = Names::new();
    let ast = nodes.py().import("ast")?;
    for node in nodes {
        let kind = node.get_type().name()?.to_string();
        match kind.as_str() {
            "ClassDef" | "FunctionDef" => {
                let n: String = node.getattr("name")?.extract()?;
                if snapshot && (n.starts_with('_') || (nested && kind == "ClassDef")) {
                    continue;
                }
                if kind == "ClassDef" {
                    let members = node.getattr("body")?;
                    for m in declarations(members.cast::<PyList>().unwrap(), snapshot, true)? {
                        names.insert(format!("{n}.{m}"));
                    }
                }
                names.insert(n);
            }
            "ImportFrom" if !snapshot => {
                for alias in node.getattr("names")?.try_iter()? {
                    let alias = alias?;
                    names.insert(
                        alias
                            .getattr("asname")?
                            .extract::<Option<String>>()?
                            .unwrap_or(alias.getattr("name")?.extract()?),
                    );
                }
            }
            "Assign" if !snapshot => {
                for t in node.getattr("targets")?.try_iter()? {
                    names.insert(ast.call_method1("unparse", (t?,))?.extract()?);
                }
            }
            "AnnAssign" if !snapshot => {
                names.insert(
                    ast.call_method1("unparse", (node.getattr("target")?,))?
                        .extract()?,
                );
            }
            _ => {}
        }
    }
    Ok(names)
}
fn version(nodes: &Bound<'_, PyList>) -> Result<String> {
    let mut found = BTreeMap::new();
    for node in nodes {
        if node.get_type().name()? != "Assign" {
            continue;
        }
        let targets = node.getattr("targets")?;
        if targets.len()? != 1 {
            continue;
        }
        let Ok(key) = targets.get_item(0)?.getattr("id") else {
            continue;
        };
        let k = key.to_string();
        if matches!(k.as_str(), "version" | "__version__") {
            let value = nodes
                .py()
                .import("ast")?
                .call_method1("literal_eval", (node.getattr("value")?,))?;
            ensure!(found.insert(k, value).is_none(), "duplicate SDK version");
        }
    }
    let v = found
        .get("__version__")
        .context("missing SDK version")?
        .extract::<String>()?;
    ensure!(
        pattern(r"^[0-9]{1,4}(\.[0-9]{1,4}){1,3}$", &v),
        "invalid SDK version"
    );
    let parts = found.get("version").context("missing SDK tuple")?;
    ensure!(
        parts.get_type().name()? == "tuple" && parts.len()? == v.split('.').count(),
        "invalid tuple"
    );
    for (i, n) in v.split('.').enumerate() {
        let x = parts.get_item(i)?;
        ensure!(
            x.is_exact_instance_of::<PyInt>() && x.extract::<u32>()? == n.parse::<u32>()?,
            "SDK tuple mismatch"
        );
    }
    Ok(v)
}
pub fn check(provider: Option<PathBuf>, upstream: Option<PathBuf>) -> Result<()> {
    Python::attach(|py| -> Result<()> {
        let sdk = root().join("exteragram/sdk");
        let reference = archive::json(&fs::read(sdk.join("exteragram-api.json"))?)?;
        let snapshot = upstream.is_some();
        let dir = upstream.unwrap_or_else(|| sdk.join("src"));
        if !snapshot {
            for m in packs::MODULES {
                ensure!(
                    !read(dir.join(format!("{m}.py")), MAX)?.is_empty(),
                    "missing SDK module {m}"
                );
            }
            for entry in walkdir::WalkDir::new(&dir) {
                let entry = entry?;
                ensure!(!reparse(&entry.path().symlink_metadata()?), "SDK link");
                if entry.path().extension().is_some_and(|s| s == "py") {
                    body(py, entry.path())?;
                }
            }
            let v = version(&body(py, &dir.join("_sdk_version.py"))?)?;
            ensure!(reference["version"] == v, "review SDK API snapshot");
            if let Some(p) = provider {
                let constants = fs::read_to_string(
                    p.join("java/app/exteraless/plugins/PluginsConstants.java"),
                )?;
                let values = Regex::new(r#"\bString\s+SDK_VERSION\s*=\s*"([^"]+)"\s*;"#)?
                    .captures_iter(&constants)
                    .map(|x| x[1].to_owned())
                    .collect::<Vec<_>>();
                ensure!(values == [v], "provider and SDK versions differ");
            }
        }
        for (name, expected) in reference["modules"]
            .as_object()
            .context("invalid snapshot")?
        {
            let nodes = body(py, &dir.join(format!("{name}.py")))?;
            let mut actual = declarations(&nodes, snapshot, false)?;
            if !snapshot {
                for n in nodes {
                    if n.get_type().name()? != "ImportFrom"
                        || n.getattr("level")?.extract::<usize>()? != 0
                    {
                        continue;
                    }
                    let Some(module) = n.getattr("module")?.extract::<Option<String>>()? else {
                        continue;
                    };
                    let file = dir.join(format!("{}.py", module.replace('.', "/")));
                    if !file.is_file() {
                        continue;
                    }
                    let members = declarations(&body(py, &file)?, false, false)?;
                    for alias in n.getattr("names")?.try_iter()? {
                        let alias = alias?;
                        let from = alias.getattr("name")?.to_string();
                        let to = alias
                            .getattr("asname")?
                            .extract::<Option<String>>()?
                            .unwrap_or_else(|| from.clone());
                        for m in &members {
                            if let Some(tail) = m.strip_prefix(&format!("{from}.")) {
                                actual.insert(format!("{to}.{tail}"));
                            }
                        }
                    }
                }
            }
            let expected: Names = serde_json::from_value(expected.clone())?;
            ensure!(
                if snapshot {
                    actual == expected
                } else {
                    expected.is_subset(&actual)
                },
                "API mismatch in {name}: {:?}",
                expected.symmetric_difference(&actual).collect::<Vec<_>>()
            );
        }
        println!(
            "Verified SDK {} against {}",
            reference["version"], reference["commit"]
        );
        Ok(())
    })
}
#[test]
fn sdk_api() -> Result<()> {
    check(None, None)
}
#[test]
fn bootstrap() -> Result<()> {
    Python::attach(|py| -> Result<()> {
        let globals = pyo3::types::PyDict::new(py);
        for (module, attrs) in [
            ("zipfile", "ZipFile ZipInfo"),
            ("os.path", "normpath join dirname basename exists"),
            ("shutil", "copyfileobj"),
            ("tempfile", "NamedTemporaryFile"),
            ("calendar", "timegm"),
        ] {
            for attr in attrs.split_whitespace() {
                globals.set_item(attr, py.import(module)?.getattr(attr)?)?;
            }
        }
        for module in ["os", "time"] {
            globals.set_item(module, py.import(module)?)?;
        }
        let code = fs::read_to_string(root().join("extera-bootstrap/importer.py"))?;
        let class = &code[code
            .find("class AssetZipFile(")
            .context("missing importer")?..];
        py.run(&std::ffi::CString::new(class)?, Some(&globals), None)?;
        let archive = globals.get_item("AssetZipFile")?.unwrap();
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let file = dir.join("app.imy");
        let ctx = py.import("types")?.getattr("SimpleNamespace")?.call0()?;
        let mock = py.import("unittest.mock")?.getattr("Mock")?;
        let resolve = mock.call0()?;
        ctx.setattr("resolveChaquopyAsset", &resolve)?;
        resolve.setattr("return_value", py.None())?;
        assert!(
            archive
                .call1((&ctx, "app.imy"))
                .unwrap_err()
                .is_instance_of::<pyo3::exceptions::PyFileNotFoundError>(py)
        );
        resolve.setattr("return_value", file.to_string_lossy().as_ref())?;
        for name in [
            "../escape",
            "/absolute",
            "a//b",
            "a/./b",
            "a\\b",
            "c:escape",
        ] {
            fs::write(
                &file,
                archive::encode(&Files::from([(name.into(), vec![1])]), None)?,
            )?;
            assert!(
                archive
                    .call1((&ctx, "app.imy"))
                    .unwrap_err()
                    .is_instance_of::<pyo3::exceptions::PyValueError>(py)
            );
        }
        let bytes = archive::encode(
            &Files::from([
                ("pkg/mod.py".into(), b"pass".to_vec()),
                ("pkg/data.txt".into(), vec![1]),
                ("native.so".into(), b"trusted".to_vec()),
            ]),
            None,
        )?;
        fs::write(&file, &bytes)?;
        let z = archive.call1((&ctx, "app.imy"))?;
        assert_eq!(
            z.call_method1("listdir", ("pkg",))?
                .extract::<Vec<String>>()?,
            ["data.txt", "mod.py"]
        );
        assert_eq!(
            z.call_method1("read", ("pkg/mod.py",))?
                .extract::<Vec<u8>>()?,
            b"pass"
        );
        let target = dir.join("native.so");
        fs::write(&target, b"corrupt")?;
        py.import("os")?
            .call_method1("utime", (&target, (315532800, 315532800)))?;
        z.call_method1("extract_if_changed", ("native.so", dir))?;
        assert_eq!(fs::read(&target)?, b"trusted");
        assert!(target.metadata()?.permissions().readonly());
        py.import("os")?.call_method1("chmod", (&target, 0o600))?;
        z.call_method0("close")?;
        let java = mock.call0()?;
        java.getattr("chaquopy")?.getattr("AssetFile")?.setattr(
            "return_value",
            py.import("io")?
                .call_method1("BytesIO", (PyBytes::new(py, &bytes),))?,
        )?;
        globals.set_item("java", &java)?;
        let embedded = archive.call1((py.None(), "app.imy"))?;
        assert!(!embedded.getattr("pack_assets")?.is_truthy()?);
        java.getattr("chaquopy")?
            .getattr("AssetFile")?
            .call_method1("assert_called_once_with", (py.None(), "app.imy"))?;
        embedded.call_method0("close")?;
        Ok(())
    })
}
#[test]
fn dex_loader() -> Result<()> {
    Python::attach(|py| -> Result<()> {
        let module = py
            .import("types")?
            .getattr("ModuleType")?
            .call1(("extera_utils.class_aliases",))?;
        let globals = module.getattr("__dict__")?;
        let globals = globals.cast::<pyo3::types::PyDict>().unwrap();
        globals.set_item("__package__", "extera_utils")?;
        let src =
            fs::read_to_string(root().join("exteragram/sdk/src/extera_utils/class_aliases.py"))?;
        py.run(&std::ffi::CString::new(src)?, Some(globals), None)?;
        let mock = py.import("unittest.mock")?.getattr("Mock")?;
        let loader = mock.call0()?;
        let plugin = mock.call0()?;
        let host = mock.call0()?;
        let provider = mock.call0()?;
        let custom = mock.call0()?;
        let parent = plugin
            .getattr("engine_java_class")?
            .getattr("return_value")?
            .getattr("pluginParent")?;
        parent.setattr("side_effect", (&provider, &custom))?;
        let modules = py.import("sys")?.getattr("modules")?;
        modules.set_item("extera_utils.plugin_loader", &plugin)?;
        let key = "dalvik.system.InMemoryDexClassLoader";
        let adapter = module.call_method1("adapt", (key, &loader))?;
        assert!(module.call_method1("adapt", (key, &adapter))?.is(&adapter));
        for (before, after) in [
            (&host, &provider),
            (&custom, &custom),
            (&py.None().into_bound(py), &py.None().into_bound(py)),
        ] {
            adapter.call1(("payload", before))?;
            loader.call_method1("assert_called_with", ("payload", after))?;
            if !before.is_none() {
                parent.call_method1("assert_called_with", (before, "payload"))?;
            }
        }
        assert_eq!(parent.getattr("call_count")?.extract::<usize>()?, 2);
        modules.del_item("extera_utils.plugin_loader")?;
        Ok(())
    })
}
