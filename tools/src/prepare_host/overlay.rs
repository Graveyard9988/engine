use super::*;
use crate::{android, paths, root, run};
use regex::Regex;

#[derive(clap::Args)]
struct Location {
    #[arg(long,default_value_os_t=android())]
    repo: PathBuf,
    #[arg(long)]
    upstream: Option<PathBuf>,
    #[arg(long)]
    runtime_upstream: Option<PathBuf>,
    #[arg(long)]
    fetch: bool,
}
fn bundle() -> PathBuf {
    root().join("exteragram")
}
impl Location {
    fn plan(&self, dir: &Path) -> Result<Plan> {
        let base = canonical(dir)?;
        let path = canonical(&bundle())?;
        let manifest = Manifest::load(&path)?;
        let cache = env::var_os("ENTINY_ENGINE_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| path.join("var/cache"));
        let get = |src: &Source, repo: &Option<PathBuf>| match repo {
            Some(p) => Pinned::open(src, p.clone(), false),
            None => Pinned::acquire(src, &cache, self.fetch),
        };
        let source = get(&manifest.upstream, &self.upstream)?;
        let runtime = get(
            manifest
                .runtime_upstream
                .as_ref()
                .ok_or("missing runtime")?,
            &self.runtime_upstream,
        )?;
        let state = safe_path(&base, "engine/exteragram/var/standalone")?;
        Plan::build(base, state, &path, manifest, &source, Some(&runtime))
    }
}
#[derive(clap::Args)]
pub struct Overlay {
    #[command(flatten)]
    location: Location,
    #[arg(long)]
    check: bool,
    #[arg(long)]
    status: bool,
    #[arg(long, alias = "uninstall")]
    revert: bool,
    #[arg(long)]
    map: bool,
}
fn hook_map() -> Result<String> {
    let mut rows = std::collections::BTreeMap::new();
    for p in paths(&bundle().join("manifest"), "json")? {
        let Some(area) = p
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("edits-")
        else {
            continue;
        };
        for e in entries(fs_json(&p)?.get("edits"), edit)? {
            let row = rows.entry((area.to_string(), e.path)).or_insert((0, 0));
            row.0 += 1;
            row.1 += e.after.matches('\n').count() as i32 - e.before.matches('\n').count() as i32;
        }
    }
    let mut text = String::from("| area | file | hunks | net lines |\n| --- | --- | --- | --- |\n");
    for ((area, file), (hunks, net)) in rows {
        text += &format!("| {area} | `{file}` | {hunks} | {net:+} |\n");
    }
    Ok(text)
}
impl Overlay {
    pub fn execute(self) -> Result<()> {
        if self.map {
            print!("{}", hook_map()?);
            return Ok(());
        }
        if self.revert {
            return revert(&self.location.repo, self.check);
        }
        let plan = self.location.plan(&self.location.repo)?;
        println!(
            "{} of {} overlay files pending",
            plan.changes.len(),
            plan.installed.len()
        );
        for c in &plan.changes {
            println!("{}", c.relative);
        }
        if !self.status && !self.check {
            install(&plan)?;
        }
        Ok(())
    }
}
fn install(plan: &Plan) -> Result<()> {
    let record = safe_path(&plan.state, "active")?;
    plan.apply_recorded(Some(&record))
}

fn revert(repo: &Path, check: bool) -> Result<()> {
    let base = canonical(repo)?;
    let state = safe_path(&base, "engine/exteragram/var/standalone")?;
    let record = safe_path(&state, "active")?;
    let id = fs::read_to_string(&record)?;
    if !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid overlay transaction".into());
    }
    let backup = safe_path(&state, &format!("backups/{id}"))?;
    let doc = fs_json(&safe_path(&backup, "transaction.json")?)?;
    if field(&doc, "repo")? != base.to_string_lossy() {
        return Err("overlay belongs to another checkout".into());
    }
    let mut changes = Vec::new();
    for (i, row) in doc["files"]
        .as_array()
        .ok_or("invalid transaction")?
        .iter()
        .enumerate()
    {
        let name = field(row, "path")?;
        let path = safe_path(&base, name)?;
        let current = fs::read(&path)?;
        if digest(&current) != field(row, "after_sha256")? {
            return Err(format!("changed after apply: {name}").into());
        }
        let previous = if row["before_sha256"].is_null() {
            None
        } else {
            let bytes = read_overlay(&backup, &format!("{i}.bin"))?;
            if digest(&bytes) != field(row, "before_sha256")? {
                return Err("changed backup".into());
            }
            Some(bytes)
        };
        changes.push((path, current, previous));
    }
    println!("{} files to restore", changes.len());
    if check {
        return Ok(());
    }
    for (index, (path, current, previous)) in changes.iter().enumerate() {
        let result = (|| -> Result<()> {
            if &fs::read(path)? != current {
                return Err("file changed during revert".into());
            }
            if let Some(b) = previous {
                atomic_write(path, b)?
            } else {
                fs::remove_file(path)?
            }
            Ok(())
        })();
        if let Err(e) = result {
            for (p, b, _) in changes[..index].iter().rev() {
                atomic_write(p, b)?;
            }
            return Err(e);
        }
    }
    fs::remove_file(record)?;
    let _ = fs::remove_file(state.join("installed.json"));
    Ok(())
}
#[derive(clap::Args)]
pub struct Verify {
    #[command(flatten)]
    location: Location,
    #[arg(long)]
    pinned: bool,
}
impl Verify {
    pub fn execute(self) -> Result<()> {
        let m = Manifest::load(&bundle())?;
        let pins = fs_json(&bundle().join("manifest/sources.json"))?;
        let names = m
            .edits
            .iter()
            .map(|x| &x.path)
            .chain(m.resources.iter().map(|x| &x.target))
            .collect::<HashSet<_>>();
        for current in [false, true] {
            let tmp = tempfile::tempdir()?;
            let dir = canonical(tmp.path())?;
            for name in &names {
                let path = safe_path(&dir, name)?;
                fs::create_dir_all(path.parent().unwrap())?;
                if current {
                    fs::copy(self.location.repo.join(name), path)?;
                } else {
                    let stock = name.starts_with("worktree/");
                    let rev = if self.pinned {
                        field(&pins["host"], if stock { "stock_commit" } else { "commit" })?
                    } else {
                        "HEAD"
                    };
                    let mut command = Command::new("git");
                    command
                        .current_dir(self.location.repo.join(if stock { "worktree" } else { "" }))
                        .args([
                            "show",
                            &format!("{rev}:{}", name.strip_prefix("worktree/").unwrap_or(name)),
                        ]);
                    fs::write(path, git(command, None)?)?;
                }
            }
            if current {
                for name in m
                    .files
                    .iter()
                    .map(|x| &x.target)
                    .chain(m.vendor.iter().map(|x| &x.target))
                {
                    let from = self.location.repo.join(name);
                    if from.is_file() {
                        let dest = safe_path(&dir, name)?;
                        fs::create_dir_all(dest.parent().unwrap())?;
                        fs::copy(from, dest)?;
                    }
                }
            }
            let plan = self.location.plan(&dir)?;
            install(&plan)?;
            let repeated = self.location.plan(&dir)?;
            if !repeated.changes.is_empty() {
                return Err(format!(
                    "overlay is not idempotent: {:?}",
                    repeated
                        .changes
                        .iter()
                        .map(|c| (&c.relative, c.before.as_ref().map(Vec::len), c.after.len()))
                        .take(10)
                        .collect::<Vec<_>>()
                )
                .into());
            }
            revert(&dir, false)?;
            for c in &plan.changes {
                if read_optional(&c.path)? != c.before {
                    return Err(format!("revert drift: {}", c.relative).into());
                }
            }
            install(&plan)?;
            let bridge = dir.join(BRIDGE);
            fs::OpenOptions::new()
                .append(true)
                .open(&bridge)?
                .write_all(b"\nforeign edit\n")?;
            let before = fs::read(&bridge)?;
            if self.location.plan(&dir).is_ok() || fs::read(&bridge)? != before {
                return Err("accepted foreign change".into());
            }
        }
        Ok(())
    }
}
#[derive(clap::Args)]
pub struct Build {
    #[command(flatten)]
    location: Location,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long,default_value="arm64-v8a",value_parser=["arm64-v8a","x86_64"])]
    abi: String,
    #[arg(long,default_value="release",value_parser=["release","beta","debug"])]
    build_type: String,
    #[arg(long)]
    allow_ahead: bool,
    #[arg(long)]
    keep_applied: bool,
    #[arg(long)]
    dry_run: bool,
}
fn next(previous: &str, day: &str, ahead: bool) -> Result<String> {
    if !crate::pattern("^[0-9]{10}$", previous) {
        return Err("expected YYYYMMDDNN".into());
    }
    let date = &previous[..8];
    time::Date::from_calendar_date(
        date[..4].parse()?,
        time::Month::try_from(date[4..6].parse::<u8>()?)?,
        date[6..].parse()?,
    )?;
    if date > day && !ahead {
        return Err("config date ahead of UTC".into());
    }
    let value = if date < day {
        format!("{day}00")
    } else {
        if date == day && previous.ends_with("99") {
            return Err("daily limit reached".into());
        }
        (previous.parse::<u64>()? + 1).to_string()
    };
    value.parse::<i32>()?;
    Ok(value)
}
fn version(text: &str) -> Result<&str> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|s| !s.trim().is_empty() && !s.trim_start().starts_with('#'));
    let line = lines
        .next()
        .ok_or("missing version")?
        .split('#')
        .next()
        .unwrap()
        .trim_end();
    let v = line
        .strip_prefix("build version:")
        .ok_or("invalid build config")?
        .trim();
    if lines.next().is_some() {
        return Err("expected a single version".into());
    }
    Ok(v.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(v))
}
impl Build {
    pub fn execute(self) -> Result<()> {
        let repo = canonical(&self.location.repo)?;
        let config = self
            .config
            .unwrap_or_else(|| bundle().join("var/config.yaml"));
        let lock = config.with_file_name(format!(
            "{}.lock",
            config.file_name().unwrap().to_string_lossy()
        ));
        let _guard = if self.dry_run {
            None
        } else {
            Some(
                tempfile::NamedTempFile::new_in(config.parent().unwrap())?
                    .persist_noclobber(&lock)
                    .map(|f| {
                        drop(f);
                        tempfile::TempPath::try_from_path(&lock)
                    })??,
            )
        };
        let text = fs::read_to_string(&config)?;
        let old = version(&text)?;
        let date = time::OffsetDateTime::now_utc()
            .date()
            .to_string()
            .replace('-', "");
        let v = next(old, &date, self.allow_ahead)?;
        let work = repo.join("worktree");
        let props = fs::read_to_string(work.join("gradle.properties"))?;
        let re = Regex::new(
            r"(?m)^APP_VERSION_NAME[ \t]*=[ \t]*([a-zA-Z0-9][a-zA-Z0-9._-]*)[ \t]*\r?$",
        )?;
        let names = re.captures_iter(&props).collect::<Vec<_>>();
        if names.len() != 1 {
            return Err("expected APP_VERSION_NAME".into());
        }
        let arch = if self.abi == "arm64-v8a" {
            "arm64"
        } else {
            &self.abi
        };
        let out = bundle().join(format!(
            "var/out/entinygram-private-{arch}-{}-{v}.apk",
            &names[0][1]
        ));
        println!(
            "{old} -> {v} ({}, {}) {}",
            self.build_type,
            self.abi,
            out.display()
        );
        if self.dry_run {
            return Ok(());
        }
        if out.try_exists()? {
            return Err("output exists".into());
        }
        let py = crate::extera::python()?;
        let plan = self.location.plan(&repo)?;
        if plan.changes.is_empty() && !self.keep_applied {
            return Err("already applied, use --keep-applied".into());
        }
        install(&plan)?;
        let result = (|| -> Result<PathBuf> {
            run(Command::new("cargo")
                .current_dir(&repo)
                .args(["entiny", "generate-grants"]))?;
            let variant = if self.build_type == "debug" {
                "Debug"
            } else {
                "Release"
            };
            let java = env::var_os("JAVA_HOME")
                .map(|s| PathBuf::from(s).join("bin/java"))
                .unwrap_or_else(|| "java".into());
            run(Command::new(java)
                .current_dir(&work)
                .env("INU_BUILD", &v)
                .env("INU_BUILD_TYPE", &self.build_type)
                .env("ABI_FILTERS", &self.abi)
                .env("CHAQUOPY_BUILD_PYTHON", py)
                .args([
                    "-Dorg.gradle.appname=gradlew",
                    "-classpath",
                    "gradle/wrapper/gradle-wrapper.jar",
                    "org.gradle.wrapper.GradleWrapperMain",
                    "--no-daemon",
                    "-Pinu.pluginless=false",
                    &format!(":TMessagesProj_App:assemble{variant}"),
                ]))?;
            let dir = canonical(
                &work
                    .join("TMessagesProj_App/build/outputs/apk")
                    .join(variant.to_lowercase()),
            )?;
            let metadata = fs_json(&dir.join("output-metadata.json"))?;
            let items = metadata["elements"].as_array().ok_or("missing APK")?;
            if items.len() != 1 || items[0]["versionCode"].to_string().trim_matches('"') != v {
                return Err("incorrect APK version".into());
            }
            safe_path(&dir, field(&items[0], "outputFile")?)
        })();
        if !self.keep_applied {
            revert(&repo, false)?;
        }
        let apk = result?;
        fs::create_dir_all(out.parent().unwrap())?;
        let mut tmp = tempfile::NamedTempFile::new_in(out.parent().unwrap())?;
        io::copy(&mut fs::File::open(apk)?, &mut tmp)?;
        tmp.persist_noclobber(out)?;
        if fs::read_to_string(&config)? != text {
            return Err("config changed during build".into());
        }
        let pos = old.as_ptr() as usize - text.as_ptr() as usize;
        let mut new = text.clone();
        new.replace_range(pos..pos + old.len(), &v);
        atomic_write(&config, new.as_bytes())
    }
}
#[test]
fn calendar() {
    assert_eq!(next("2026121412", "20261215", false).unwrap(), "2026121500");
    assert_eq!(next("2026121508", "20261215", false).unwrap(), "2026121509");
    for v in ["2026023010", "2026121599", "2026121600", "1"] {
        assert!(next(v, "20261215", false).is_err())
    }
    assert_eq!(
        version("\u{feff}# note\r\nbuild version: '2026121503' # build").unwrap(),
        "2026121503"
    );
}
#[test]
fn registry() -> Result<()> {
    assert!(
        fs::read_to_string(bundle().join("docs/hooks.md"))?
            .replace("\r\n", "\n")
            .contains(hook_map()?.trim())
    );
    Ok(())
}
#[test]
fn transaction() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = canonical(tmp.path())?;
    let file = dir.join("test");
    fs::write(&file, b"original")?;
    let plan = Plan {
        state: dir.join("engine/exteragram/var/standalone"),
        root: dir.clone(),
        changes: vec![Change {
            relative: "test".into(),
            path: file.clone(),
            before: Some(b"original".to_vec()),
            after: b"patched".to_vec(),
        }],
        installed: Map::new(),
    };
    install(&plan)?;
    revert(&dir, true)?;
    assert_eq!(fs::read(&file)?, b"patched");
    fs::write(&file, b"external edits")?;
    assert!(revert(&dir, false).is_err());
    assert_eq!(fs::read(&file)?, b"external edits");
    fs::write(&file, b"patched")?;
    revert(&dir, false)?;
    assert_eq!(fs::read(&file)?, b"original");
    Ok(())
}
#[test]
fn provider_only_resolver() -> Result<()> {
    let mut m = Manifest::load(&bundle())?;
    let provider = |m: &Manifest| {
        m.files
            .iter()
            .any(|f| f.target.ends_with("/PythonProvider.kt"))
    };
    assert!(provider(&m));
    m.restrict_to_host(&root().join("bridge"))?;
    assert!(!provider(&m) && m.files.iter().any(|f| f.target == BRIDGE));
    for e in walkdir::WalkDir::new(bundle().join("overlay")) {
        assert!(!e?.file_type().is_symlink());
    }
    Ok(())
}
