mod xml;

use crate::Result;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const BRIDGE: &str = "src/fork/helpers/plugins/PythonEngineBridge.kt";
const VENDOR_JAVA: &str = "engine/exteragram/engine/java/";
const HOST_JAVA: &str = "worktree/TMessagesProj/src/main/java/";
const DRAWABLE: &str = "worktree/TMessagesProj/src/main/res/drawable";
const SCANNER_FILES: &[&str] = &[
    "build.gradle",
    "consumer-rules.pro",
    "scanner.properties",
    "src/main/AndroidManifest.xml",
    "src/main/aidl/ua/lezneve/pluginguard/IAnalyzer.aidl",
    "src/main/cpp/CMakeLists.txt",
    "src/main/cpp/guard_loader.c",
    "src/main/java/ua/lezneve/pluginguard/AnalyzerService.java",
    "src/main/java/ua/lezneve/pluginguard/NativeAnalyzer.java",
    "src/main/java/ua/lezneve/pluginguard/PluginGuard.java",
    "src/main/java/ua/lezneve/pluginguard/ScannerModule.java",
];

#[derive(Default, clap::Args)]
pub struct Options {
    #[arg(long)]
    provider: bool,
    #[arg(long)]
    apply: bool,
    #[arg(long)]
    fetch: bool,
    #[arg(long, conflicts_with_all = ["apply","fetch"])]
    plan_json: bool,
    #[arg(long, conflicts_with_all = ["apply","fetch","provider","plan_json"])]
    stage: Option<PathBuf>,
}

struct Source {
    url: String,
    commit: String,
}

struct Edit {
    path: String,
    moved_to: Option<String>,
    before: String,
    after: String,
    alternatives: Vec<String>,
    variants: Vec<(Option<String>, String, String)>,
}

struct Mapping {
    source: String,
    target: String,
    exclude: Vec<String>,
}

struct Payload {
    source: String,
    target: String,
    previous: Vec<String>,
}

struct Manifest {
    upstream: Source,
    runtime_upstream: Option<Source>,
    vendor: Vec<Mapping>,
    runtime_vendor: Vec<Mapping>,
    vendor_edits: Vec<Edit>,
    known_drafts: IndexMap<String, Vec<String>>,
    files: Vec<Payload>,
    resources: Vec<Payload>,
    edits: Vec<Edit>,
}

impl Manifest {
    fn load(bundle: &Path) -> Result<Self> {
        let single = bundle.join("manifest.json");
        let mut merged = Map::new();
        if single.is_file() {
            merged = fs_json(&single)?
                .as_object()
                .cloned()
                .ok_or("expected manifest object")?;
        } else {
            let dir = bundle.join("manifest");
            let mut parts = fs::read_dir(&dir)?
                .collect::<io::Result<Vec<_>>>()?
                .into_iter()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .collect::<Vec<_>>();
            parts.sort();
            if parts.is_empty() {
                return Err(format!("no manifest in {}", bundle.display()).into());
            }
            for part in parts {
                let parsed = fs_json(&part)?;
                for (key, value) in parsed.as_object().ok_or("expected manifest part object")? {
                    if let Some(items) = value.as_array() {
                        let array = merged
                            .entry(key)
                            .or_insert(json!([]))
                            .as_array_mut()
                            .ok_or("conflicting manifest types")?;
                        array.extend(items.iter().cloned());
                    } else if key == "known_drafts" && value.is_object() {
                        let drafts = merged
                            .entry(key)
                            .or_insert(json!({}))
                            .as_object_mut()
                            .ok_or("conflicting known_drafts types")?;
                        drafts.extend(value.as_object().unwrap().clone());
                    } else if merged.insert(key.clone(), value.clone()).is_some() {
                        return Err(
                            format!("manifest key {key} repeats in {}", part.display()).into()
                        );
                    }
                }
            }
        }
        let draft_entries = merged
            .get("known_drafts")
            .map(|v| v.as_object().ok_or("expected known_drafts object"))
            .transpose()?;
        let mut known_drafts = IndexMap::new();
        for (key, value) in draft_entries.into_iter().flatten() {
            known_drafts.insert(relative(key)?, strings(Some(value))?);
        }
        Ok(Self {
            upstream: source(merged.get("upstream").ok_or("missing upstream")?)?,
            runtime_upstream: merged.get("runtime_upstream").map(source).transpose()?,
            vendor: entries(merged.get("vendor"), mapping)?,
            runtime_vendor: entries(merged.get("runtime_vendor"), mapping)?,
            vendor_edits: entries(merged.get("vendor_edits"), edit)?,
            known_drafts,
            files: entries(merged.get("files"), payload)?,
            resources: entries(merged.get("resources"), payload)?,
            edits: entries(merged.get("edits"), edit)?,
        })
    }

    fn restrict_to_host(&mut self, bridge_dir: &Path) -> Result<()> {
        self.edits
            .retain(|edit| !edit.path.ends_with("build.gradle"));
        let viewer = format!("{HOST_JAVA}org/telegram/ui/PhotoViewer.java");
        let player = format!("{HOST_JAVA}org/telegram/ui/Components/VideoPlayer.java");
        let viewer_subtitles = read_overlay(bridge_dir, "PhotoViewerSubtitles.java.in")?;
        let viewer_subtitles = js_trim_end(utf8(&viewer_subtitles)?).replace("\r\n", "\n");
        self.insert(
            "worktree/TMessagesProj_App/build.gradle",
            "            include 'jni/arm64-v8a/libshadowhook_nothing.so'",
            "            include 'jni/armeabi-v7a/libshadowhook_nothing.so'",
        );
        self.insert(
            &viewer,
            "import android.content.Intent;",
            concat!(
                "import androidx.media3.common.text.CueGroup;\n",
                "import com.exteragram.messenger.components.ChooseSubtitlesLayout;\n",
                "import com.exteragram.messenger.utils.VideoSubtitlesHelper;",
            ),
        );
        self.insert(
            &viewer,
            "    private ActionBarMenuItem videoItem;",
            &viewer_subtitles,
        );
        self.insert(
            &viewer,
            "        videoItemIcon.setCallback(videoItem.getIconView());",
            "        subtitlesItem = null;\n        chooseSubtitlesLayout = null;",
        );
        self.insert(
            &viewer,
            "    private void updateQualityItems() {",
            "        updateExternalSubtitlesMenuItem();",
        );
        self.insert(&viewer, "    private void releasePlayer(boolean onClose) {", concat!(
            "        currentSubtitleState = null;\n",
            "        inu_subtitlePickerPlayer = null;\n",
            "        if (inu_cueText != null && inu_cueText.getParent() instanceof ViewGroup) ((ViewGroup) inu_cueText.getParent()).removeView(inu_cueText);\n",
            "        inu_cueText = null;\n",
            "        if (subtitlesItem != null) subtitlesItem.setVisibility(View.GONE);",
        ));
        self.insert(
            &viewer,
            "            .addGlobal(NotificationCenter.emojiLoaded)",
            "            .addGlobal(NotificationCenter.onActivityResultReceived)",
        );
        let events =
            "    public void didReceivedNotification(int id, int account, Object... args) {\n";
        let failed = "        if (id == NotificationCenter.fileLoadFailed) {";
        self.replace(&viewer, format!("{events}{failed}"), format!("{events}{}{failed}", concat!(
            "        if (id == NotificationCenter.onActivityResultReceived && inu_subtitlePickerPlayer != null && (Integer) args[0] == VideoSubtitlesHelper.REQUEST) {\n",
            "            handleSubtitlePickerActivityResult((Integer) args[0], (Integer) args[1], (Intent) args[2]);\n        }\n",
        )));
        self.insert(&viewer, "            videoPlayer.setDelegate(new VideoPlayer.VideoPlayerDelegate() {",
            "                @Override public void inu_onCues(CueGroup group) { updateVideoSubtitles(group); }");
        self.insert(
            &player,
            "    public interface VideoPlayerDelegate {",
            "        default void inu_onCues(androidx.media3.common.text.CueGroup group) {}",
        );
        let size = "    @Override\n    public void onVideoSizeChanged(VideoSize videoSize) {";
        self.replace(&player, size.to_owned(), format!("{}{size}", concat!(
            "    @Override\n    public void onCues(androidx.media3.common.text.CueGroup group) {\n",
            "        if (delegate != null) delegate.inu_onCues(group);\n    }\n\n",
        )));
        let mut boot = self.edits.iter_mut().filter(|edit| {
            edit.path.ends_with("/InuHooks.kt") && edit.before.contains("PluginManager.onAppBoot()")
        });
        let hook = boot.next().ok_or("Expected one plugin startup hook")?;
        if boot.next().is_some() {
            return Err("Expected one plugin startup hook".into());
        }
        hook.after = hook.before.replacen("PluginManager.onAppBoot()",
            "PluginManager.onAppBoot()\n        desu.inugram.helpers.plugins.ExternalEngines.bind(desu.inugram.helpers.plugins.ExternalPythonHost)", 1);
        self.runtime_vendor.clear();
        self.vendor_edits.clear();
        self.vendor.retain(|file| {
            file.target.starts_with(DRAWABLE) || file.target.ends_with("/WalletPluginFreeze.java")
        });
        self.files.retain(|file| {
            file.target == BRIDGE
                || file.target.ends_with("/PythonGrantRow.kt")
                || file
                    .target
                    .strip_prefix(VENDOR_JAVA)
                    .is_some_and(|suffix| suffix.starts_with("de/robv/android/xposed/"))
                || file.target.starts_with(DRAWABLE)
        });
        for target in self
            .vendor
            .iter_mut()
            .map(|file| &mut file.target)
            .chain(self.files.iter_mut().map(|file| &mut file.target))
        {
            if let Some(tail) = target.strip_prefix(VENDOR_JAVA) {
                *target = format!("{HOST_JAVA}{tail}");
            }
        }
        Ok(())
    }

    fn insert(&mut self, path: &str, before: &str, lines: &str) {
        self.replace(path, before.to_owned(), format!("{before}\n{lines}"));
    }

    fn replace(&mut self, path: &str, before: String, after: String) {
        self.edits.push(Edit {
            path: path.to_owned(),
            before,
            after,
            alternatives: Vec::new(),
            variants: Vec::new(),
            moved_to: None,
        });
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing or invalid manifest field: {key}").into())
}

fn source(value: &Value) -> Result<Source> {
    Ok(Source {
        url: field(value, "url")?.to_owned(),
        commit: field(value, "commit")?.to_owned(),
    })
}

fn mapping(value: &Value) -> Result<Mapping> {
    Ok(Mapping {
        source: relative(field(value, "source")?)?,
        target: relative(field(value, "target")?)?,
        exclude: strings(value.get("exclude"))?
            .into_iter()
            .map(|p| relative(&p))
            .collect::<Result<_>>()?,
    })
}

fn payload(value: &Value) -> Result<Payload> {
    Ok(Payload {
        source: relative(field(value, "source")?)?,
        target: relative(field(value, "target")?)?,
        previous: strings(value.get("previous_sha256"))?,
    })
}

fn edit(value: &Value) -> Result<Edit> {
    Ok(Edit {
        path: relative(field(value, "path")?)?,
        moved_to: value
            .get("moved_to")
            .map(|_| field(value, "moved_to").and_then(relative))
            .transpose()?,
        before: field(value, "before")?.to_owned(),
        after: field(value, "after")?.to_owned(),
        alternatives: strings(value.get("alternatives"))?,
        variants: entries(value.get("variants"), |item| {
            Ok((
                item.get("requires")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                field(item, "before")?.to_owned(),
                field(item, "after")?.to_owned(),
            ))
        })?,
    })
}

fn entries<T>(value: Option<&Value>, parse: impl FnMut(&Value) -> Result<T>) -> Result<Vec<T>> {
    match value {
        Some(value) => value
            .as_array()
            .ok_or("expected manifest array")?
            .iter()
            .map(parse)
            .collect(),
        None => Ok(Vec::new()),
    }
}

fn strings(value: Option<&Value>) -> Result<Vec<String>> {
    entries(value, |item| {
        Ok(item.as_str().ok_or("expected manifest string")?.to_owned())
    })
}

fn utf8(data: &[u8]) -> Result<&str> {
    Ok(std::str::from_utf8(data)?)
}

fn fs_json(path: &Path) -> Result<Value> {
    let data = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(serde_json::from_str(
        utf8(&data)?.trim_start_matches('\u{feff}'),
    )?)
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    crate::sha(bytes.as_ref())
}

fn relative(value: &str) -> Result<String> {
    let candidate = value.replace('\\', "/");
    if candidate.split('/').any(unsafe_component) {
        return Err(format!("unsafe relative path: {value:?}").into());
    }
    Ok(candidate)
}

fn unsafe_component(part: &str) -> bool {
    if part.is_empty()
        || matches!(part, "." | "..")
        || part.eq_ignore_ascii_case(".git")
        || part.contains(['\0', ':'])
    {
        return true;
    }
    if cfg!(windows) {
        let name = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        return part.ends_with([' ', '.'])
            || matches!(
                name.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|prefix| {
                name.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
    }
    false
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next() {
            let mut normal = match prefix.kind() {
                Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", drive as char)),
                Prefix::VerbatimUNC(host, share) => {
                    let mut unc = std::ffi::OsString::from(r"\\");
                    unc.push(host);
                    unc.push(r"\");
                    unc.push(share);
                    PathBuf::from(unc)
                }
                _ => return Ok(path),
            };
            normal.extend(components);
            return Ok(normal);
        }
    }
    Ok(path)
}

fn safe_path(root: &Path, relative_name: &str) -> Result<PathBuf> {
    let target = root.join(relative(relative_name)?);
    let mut current = target.as_path();
    let mut suffix = Vec::new();
    loop {
        match canonical(current) {
            Ok(mut path) => {
                path.extend(suffix.into_iter().rev());
                if path.starts_with(root) {
                    return Ok(path);
                }
                return Err(format!("path escapes {}: {relative_name}", root.display()).into());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(current).is_ok() {
                    return Err(format!("dangling link in target: {relative_name}").into());
                }
                suffix.push(current.file_name().ok_or("no existing parent directory")?);
                current = current.parent().ok_or("no existing parent directory")?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(fs::read(path)?)),
        Ok(_) => Err(format!("expected a file: {}", path.display()).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn read_overlay(root: &Path, name: &str) -> Result<Vec<u8>> {
    let mut path = root.to_owned();
    for component in relative(name)?.split('/') {
        path.push(component);
        let metadata =
            fs::symlink_metadata(&path).map_err(|e| format!("missing overlay file {name}: {e}"))?;
        let is_link = metadata.file_type().is_symlink();
        #[cfg(windows)]
        let is_link = {
            use std::os::windows::fs::MetadataExt;
            is_link || metadata.file_attributes() & 0x400 != 0
        };
        if is_link {
            return Err(format!("overlay sources must be regular files, not links: {name}").into());
        }
    }
    let path = safe_path(root, name)?;
    read_optional(&path)?.ok_or_else(|| format!("missing overlay file: {name}").into())
}

fn key(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.into_owned()
    }
}

fn git(mut command: Command, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    command.env("GIT_TERMINAL_PROMPT", "0");
    let output = if let Some(input) = input {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or("failed to open git stdin")?;
        thread::scope(|scope| -> Result<_> {
            let send = scope.spawn(move || stdin.write_all(&input));
            let output = child.wait_with_output()?;
            let sent = send.join().map_err(|_| "git input writer panicked")?;
            if output.status.success() {
                sent?;
            }
            Ok(output)
        })?
    } else {
        command.output()?
    };
    if !output.status.success() {
        return Err(format!(
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(output.stdout)
}

struct Pinned {
    repo: PathBuf,
    commit: String,
    fetch: bool,
}

impl Pinned {
    fn acquire(source: &Source, cache: &Path, fetch: bool) -> Result<Self> {
        if source.url.is_empty() {
            return Err("upstream must have a URL and a pinned hexadecimal commit ID".into());
        }
        Self::open(
            source,
            cache.join(format!("{}.git", &digest(&source.url)[..20])),
            fetch,
        )
    }
    fn open(source: &Source, repo: PathBuf, fetch: bool) -> Result<Self> {
        if !(7..=64).contains(&source.commit.len())
            || !source.commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid pinned commit".into());
        }
        if fetch && !repo.exists() {
            fs::create_dir_all(repo.parent().ok_or("missing cache directory")?)?;
            let mut cmd = Command::new("git");
            cmd.args([
                "clone",
                "--bare",
                "--filter=blob:none",
                "--no-tags",
                "--",
                &source.url,
            ])
            .arg(&repo);
            git(cmd, None)?;
        }
        let mut pinned = Self {
            repo: canonical(&repo).map_err(|e| format!("{}: {e}", repo.display()))?,
            commit: source.commit.clone(),
            fetch,
        };
        let rev = format!("{}^{{commit}}", source.commit);
        let resolve = |pinned: &Self| {
            let mut cmd = pinned.command();
            cmd.args(["rev-parse", "--verify", &rev]);
            git(cmd, None)
        };
        let id = match resolve(&pinned) {
            Ok(id) => id,
            Err(_) if fetch => {
                let mut cmd = pinned.command();
                cmd.args(["fetch", "--depth=1", "origin", &source.commit]);
                git(cmd, None)?;
                resolve(&pinned)?
            }
            Err(err) => return Err(err),
        };
        pinned.commit = utf8(&id)?.trim().to_owned();
        Ok(pinned)
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        if !self.fetch {
            cmd.env("GIT_NO_LAZY_FETCH", "1");
        }
        cmd.arg("-c")
            .arg(format!(
                "safe.directory={}",
                self.repo.to_string_lossy().replace('\\', "/")
            ))
            .arg("-C")
            .arg(&self.repo);
        cmd
    }

    fn vendor(&self, mappings: &[Mapping]) -> Result<IndexMap<String, Vec<u8>>> {
        if mappings.is_empty() {
            return Ok(IndexMap::new());
        }
        let mut cmd = self.command();
        let mut unique = HashSet::new();
        cmd.args(["ls-tree", "-r", "-z", "--full-tree", &self.commit, "--"]);
        for mapping in mappings {
            if unique.insert(&mapping.source) {
                cmd.arg(&mapping.source);
            }
        }
        let listing = git(cmd, None)?;
        let mut matched = vec![false; mappings.len()];
        let mut wanted = IndexMap::<String, String>::new();
        for line in utf8(&listing)?.split('\0').filter(|line| !line.is_empty()) {
            let (header, name) = line.split_once('\t').ok_or("invalid git ls-tree record")?;
            let mut header = header.split(' ');
            let mode = header.next().ok_or("invalid ls-tree mode")?;
            let kind = header.next().ok_or("invalid ls-tree kind")?;
            let id = header.next().ok_or("invalid ls-tree id")?;
            let name = relative(name)?;
            if kind == "commit" {
                continue;
            }
            for (index, mapping) in mappings.iter().enumerate() {
                let Some(suffix) = name.strip_prefix(&mapping.source) else {
                    continue;
                };
                let suffix = if suffix.is_empty() {
                    suffix
                } else if let Some(rest) = suffix.strip_prefix('/') {
                    rest
                } else {
                    continue;
                };
                if mapping.exclude.iter().any(|p| {
                    suffix == p
                        || suffix
                            .strip_prefix(p)
                            .is_some_and(|rest| rest.starts_with('/'))
                }) {
                    continue;
                }
                if kind != "blob" || mode == "120000" {
                    return Err(format!("upstream member is not a regular file: {name}").into());
                }
                matched[index] = true;
                let target = if suffix.is_empty() {
                    mapping.target.clone()
                } else {
                    format!("{}/{suffix}", mapping.target)
                };
                if wanted.insert(target.clone(), id.to_owned()).is_some() {
                    return Err(format!("duplicate vendor target: {target}").into());
                }
            }
        }
        for (mapping, found) in mappings.iter().zip(matched) {
            if !found {
                return Err(
                    format!("upstream source has no included files: {}", mapping.source).into(),
                );
            }
        }
        let input = wanted
            .values()
            .map(|id| format!("{id}\n"))
            .collect::<String>()
            .into_bytes();
        let mut cmd = self.command();
        cmd.args(["cat-file", "--batch"]);
        let out = git(cmd, Some(input))?;
        let mut data = out.as_slice();
        let mut files = IndexMap::new();
        for (target, id) in wanted {
            let end = data
                .iter()
                .position(|&b| b == b'\n')
                .ok_or("incomplete git batch header")?;
            let mut header = utf8(&data[..end])?.split(' ');
            if header.next() != Some(id.as_str()) || header.next() != Some("blob") {
                return Err(format!("cannot read upstream object {id}").into());
            }
            let size: usize = header.next().ok_or("missing git blob size")?.parse()?;
            let raw = &data[end + 1..];
            if raw.get(size) != Some(&b'\n') {
                return Err(format!("incomplete git blob {id}").into());
            }
            files.insert(target, raw[..size].to_vec());
            data = &raw[size + 1..];
        }
        Ok(files)
    }
}

fn linebreak(data: &[u8]) -> &'static str {
    match data.iter().position(|&b| b == b'\n') {
        Some(pos) if pos > 0 && data[pos - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

fn line_endings(text: &str, eol: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', eol)
}

fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn format_like(data: &[u8], current: Option<&[u8]>) -> Vec<u8> {
    const BOM: &[u8] = b"\xef\xbb\xbf";
    if let Some(current) = current
        && let Ok(text) = utf8(data)
        && utf8(current).is_ok()
    {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let body = line_endings(text, linebreak(current));
        if current.starts_with(BOM) {
            return [BOM, body.as_bytes()].concat();
        }
        return body.into_bytes();
    }
    data.to_vec()
}

fn occurrences(text: &str, anchor: &str, found: &mut HashSet<(usize, usize)>) -> Result<()> {
    if anchor.is_empty() {
        return Err("before, alternatives and after anchors must be nonempty strings".into());
    }
    let anchor = anchor.replace("\r\n", "\n");
    let windows = anchor.contains('\n').then(|| anchor.replace('\n', "\r\n"));
    for candidate in std::iter::once(anchor.as_str()).chain(windows.as_deref()) {
        let stride = candidate.chars().next().unwrap().len_utf8();
        let mut offset = 0;
        while let Some(index) = text[offset..].find(candidate) {
            let start = offset + index;
            found.insert((start, start + candidate.len()));
            offset = start + stride;
        }
    }
    Ok(())
}

fn choose_edit_path<'a>(root: &Path, edit: &'a Edit) -> Result<&'a str> {
    if let Some(path) = &edit.moved_to
        && safe_path(root, path)?.try_exists()?
    {
        return Ok(path);
    }
    Ok(&edit.path)
}

fn edit_bytes(data: &[u8], edit: &Edit) -> Result<Vec<u8>> {
    let text = utf8(data)?;
    for (requires, before, after) in &edit.variants {
        if requires
            .as_ref()
            .is_some_and(|marker| !text.contains(marker.as_str()))
        {
            continue;
        }
        let mut found = HashSet::new();
        occurrences(text, after, &mut found)?;
        occurrences(text, before, &mut found)?;
        if !found.is_empty() {
            let variant = Edit {
                path: edit.path.clone(),
                moved_to: None,
                before: before.clone(),
                after: after.clone(),
                alternatives: Vec::new(),
                variants: Vec::new(),
            };
            return edit_bytes(data, &variant);
        }
    }
    let mut after = HashSet::new();
    occurrences(text, &edit.after, &mut after)?;
    let mut before = HashSet::new();
    for anchor in std::iter::once(&edit.before).chain(&edit.alternatives) {
        occurrences(text, anchor, &mut before)?;
    }
    if after.len() == 1 {
        let (left, right) = *after.iter().next().unwrap();
        if before.iter().all(|&(a, b)| left <= a && b <= right) {
            return Ok(data.to_vec());
        }
        return Err(format!("both applied and unapplied anchors exist: {}", edit.path).into());
    }
    if !after.is_empty() || before.len() != 1 {
        return Err(format!(
            "anchor conflict in {}: before={}, after={}",
            edit.path,
            before.len(),
            after.len()
        )
        .into());
    }
    let (left, right) = *before.iter().next().unwrap();
    let replacement = line_endings(&edit.after, linebreak(data));
    Ok([&data[..left], replacement.as_bytes(), &data[right..]].concat())
}

struct Change {
    relative: String,
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

struct Plan {
    root: PathBuf,
    state: PathBuf,
    changes: Vec<Change>,
    installed: Map<String, Value>,
}

impl Plan {
    fn prepare(root: &Path, engine: &Path, options: &Options, staged: bool) -> Result<Self> {
        let root = canonical(root)?;
        let bundle = canonical(&engine.join("exteragram"))?;
        let bridge_dir = canonical(&engine.join("bridge"))?;
        let mut manifest = Manifest::load(&bundle)?;
        if !options.provider {
            manifest.restrict_to_host(&bridge_dir)?;
        }
        let cache = env::var_os("ENTINY_ENGINE_CACHE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| bundle.join("var/cache"));
        let source = Pinned::acquire(&manifest.upstream, &cache, options.fetch)?;
        let runtime = if options.provider {
            Some(Pinned::acquire(
                manifest
                    .runtime_upstream
                    .as_ref()
                    .ok_or("runtime upstream is required")?,
                &cache,
                options.fetch,
            )?)
        } else {
            None
        };
        let state = if staged {
            safe_path(&root, "tools/engine-packs/overlay-state")?
        } else {
            safe_path(
                &bundle,
                &format!(
                    "var/state/{}",
                    &digest(root.to_string_lossy().as_bytes())[..20]
                ),
            )?
        };
        let mut plan = Self::build(root, state, &bundle, manifest, &source, runtime.as_ref())?;
        let scanner = canonical(&engine.join("scanner/host"))?;
        for file in SCANNER_FILES {
            plan.add_unchanged_or_new(
                format!("src/plugin-guard/{file}"),
                read_overlay(&scanner, file)?,
                "Conflicting scanner host file",
            )?;
        }
        if !options.provider {
            for (subdir, name) in [
                ("components", "ChooseSubtitlesLayout.java"),
                ("utils", "VideoSubtitlesHelper.java"),
            ] {
                let path = format!("{HOST_JAVA}com/exteragram/messenger/{subdir}/{name}");
                plan.add_unchanged_or_new(
                    path,
                    read_overlay(&bridge_dir, name)?,
                    "Conflicting subtitle bridge",
                )?;
            }
            let change = plan
                .changes
                .iter_mut()
                .find(|change| change.relative == BRIDGE)
                .ok_or("Expected clean host sources for bridge preparation")?;
            let text = String::from_utf8_lossy(&change.after).replace("\r\n", "\n");
            if text.contains("Class.forName") || !text.contains("resolvePythonClass(") {
                return Err("The bridge must resolve provider classes through its loader".into());
            }
            let mut source = js_trim_end(&text).as_bytes().to_vec();
            source.extend_from_slice(b"\n\n");
            source.extend_from_slice(&read_overlay(&bridge_dir, "ExternalPythonHost.kt.in")?);
            change.after = source;
            plan.installed
                .insert(BRIDGE.to_owned(), json!(digest(&change.after)));
            for change in &plan.changes {
                let path = &change.relative;
                if path.contains("/engine/")
                    || path.starts_with("src/fork-app/")
                    || path.rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(ext, "so" | "dex" | "imy" | "py" | "jar" | "aar" | "apk")
                    })
                {
                    return Err(format!("Engine payload in host plan: {path}").into());
                }
            }
        }
        Ok(plan)
    }

    fn build(
        root: PathBuf,
        state: PathBuf,
        bundle: &Path,
        manifest: Manifest,
        source: &Pinned,
        runtime: Option<&Pinned>,
    ) -> Result<Self> {
        let installed_path = safe_path(&state, "installed.json")?;
        let mut installed = if installed_path.exists() {
            fs_json(&installed_path)?
                .as_object()
                .cloned()
                .ok_or("invalid installed overlay state")?
        } else {
            Map::new()
        };
        let mut vendored = source.vendor(&manifest.vendor)?;
        if !manifest.runtime_vendor.is_empty() {
            let runtime = runtime.ok_or("runtime upstream is required")?;
            for (target, data) in runtime.vendor(&manifest.runtime_vendor)? {
                if vendored.insert(target, data).is_some() {
                    return Err("runtime and engine vendor targets overlap".into());
                }
            }
        }
        let mut desired = vendored.clone();
        let mut allowed = manifest.known_drafts;
        for edit in manifest.vendor_edits {
            let bytes = desired
                .get_mut(&edit.path)
                .ok_or_else(|| format!("vendor edit has no source: {}", edit.path))?;
            *bytes = edit_bytes(bytes, &edit)?;
        }
        for entry in manifest.files {
            let bytes = read_overlay(bundle, &entry.source)?;
            desired.insert(entry.target.clone(), bytes);
            allowed
                .entry(entry.target)
                .or_default()
                .extend(entry.previous);
        }
        let managed: HashSet<_> = desired.keys().cloned().collect();
        let mut changes = IndexMap::new();
        for (target, wanted) in desired {
            let path = safe_path(&root, &target)?;
            let before = read_optional(&path)?;
            let content = format_like(&wanted, before.as_deref());
            if let Some(current) = &before
                && !target.starts_with("engine/exteragram/engine/")
                && *current != content
                && *current
                    != format_like(vendored.get(&target).unwrap_or(&wanted), before.as_deref())
            {
                let digest = digest(current);
                if !allowed.get(&target).is_some_and(|a| a.contains(&digest))
                    && installed.get(&target).and_then(Value::as_str) != Some(digest.as_str())
                {
                    return Err(format!("unknown existing content: {target}").into());
                }
            }
            if changes
                .insert(
                    key(&path),
                    Change {
                        relative: target.clone(),
                        path,
                        before,
                        after: content,
                    },
                )
                .is_some()
            {
                return Err(format!("targets resolve to the same file: {target}").into());
            }
        }
        for mut edit in manifest.edits {
            edit.path = choose_edit_path(&root, &edit)?.to_owned();
            if managed.contains(&edit.path) {
                return Err(format!(
                    "use vendor_edits or payload for managed file: {}",
                    edit.path
                )
                .into());
            }
            let change = existing(&root, &mut changes, &edit.path, "edit target is missing")?;
            change.after = edit_bytes(&change.after, &edit)?;
        }
        for entry in manifest.resources {
            if managed.contains(&entry.target) {
                return Err(
                    format!("resource target overlaps managed file: {}", entry.target).into(),
                );
            }
            let change = existing(
                &root,
                &mut changes,
                &entry.target,
                "resource target is missing",
            )?;
            change.after = xml::merge(
                &change.after,
                &read_overlay(bundle, &entry.source)?,
                &entry.target,
            )?;
        }
        let mut pending = Vec::new();
        for change in changes.into_values() {
            installed.insert(change.relative.clone(), json!(digest(&change.after)));
            if change.before.as_deref() != Some(change.after.as_slice()) {
                pending.push(change);
            }
        }
        pending.sort_by(|a, b| a.relative.encode_utf16().cmp(b.relative.encode_utf16()));
        Ok(Self {
            root,
            state,
            changes: pending,
            installed,
        })
    }

    fn add_unchanged_or_new(
        &mut self,
        relative: String,
        after: Vec<u8>,
        error: &str,
    ) -> Result<()> {
        let path = safe_path(&self.root, &relative)?;
        let before = read_optional(&path)?;
        if let Some(before) = before {
            if before != after {
                return Err(format!("{error}: {relative}").into());
            }
        } else {
            if self
                .changes
                .iter()
                .any(|change| key(&change.path) == key(&path))
            {
                return Err(format!("targets resolve to the same file: {relative}").into());
            }
            self.changes.push(Change {
                relative: relative.clone(),
                path,
                before: None,
                after: after.clone(),
            });
        }
        self.installed.insert(relative, json!(digest(&after)));
        Ok(())
    }

    fn json(&self) -> Value {
        let changes = self
            .changes
            .iter()
            .map(|c| {
                json!({
                    "path":c.relative,
                    "before_sha256":c.before.as_ref().map(digest),
                    "after_sha256":digest(&c.after),
                })
            })
            .collect::<Vec<_>>();
        json!({ "changes": changes, "installed": self.installed })
    }

    fn verify_change(&self, change: &Change, context: &str) -> Result<()> {
        if safe_path(&self.root, &change.relative)? != change.path
            || read_optional(&change.path)? != change.before
        {
            return Err(format!("file changed {context}: {}", change.relative).into());
        }
        Ok(())
    }

    fn apply(&self) -> Result<()> {
        self.apply_recorded(None)
    }

    fn apply_recorded(&self, active: Option<&Path>) -> Result<()> {
        if self.changes.is_empty() {
            return Ok(());
        }
        for change in &self.changes {
            self.verify_change(change, "after preflight")?;
        }
        let backups = safe_path(&self.state, "backups")?;
        let installed = safe_path(&self.state, "installed.json")?;
        fs::create_dir_all(&backups)?;
        let backup = backups.join(unique_id());
        fs::create_dir(&backup)?;
        let mut records = Vec::with_capacity(self.changes.len());
        for (i, change) in self.changes.iter().enumerate() {
            let name = if let Some(before) = &change.before {
                let name = format!("{i}.bin");
                fs::write(backup.join(&name), before)?;
                Some(name)
            } else {
                None
            };
            records.push(json!({
              "path":change.relative,
              "backup": name,
              "before_sha256": change.before.as_ref().map(digest),
              "after_sha256":digest(&change.after)
            }));
        }
        fs::write(
            backup.join("transaction.json"),
            serde_json::to_vec_pretty(&json!({
                "repo":self.root.to_string_lossy(), "files":records
            }))?,
        )?;
        if let Some(active) = active {
            crate::create(
                active,
                backup.file_name().unwrap().to_str().unwrap().as_bytes(),
            )?;
        }
        let mut touched = Vec::new();
        let mut directories = Vec::new();
        let result = (|| -> Result<()> {
            for change in &self.changes {
                self.verify_change(change, "during apply")?;
                let parent = change
                    .path
                    .parent()
                    .ok_or("target has no parent directory")?;
                let missing = parent
                    .ancestors()
                    .take_while(|p| !p.exists())
                    .collect::<Vec<_>>();
                for directory in missing.into_iter().rev() {
                    fs::create_dir(directory)?;
                    directories.push(directory);
                }
                atomic_write(&change.path, &change.after)?;
                touched.push(change);
            }
            atomic_write(&installed, &serde_json::to_vec_pretty(&self.installed)?)?;
            Ok(())
        })();
        if let Err(error) = result {
            let mut failures = Vec::new();
            for change in touched.into_iter().rev() {
                let restore = (|| -> Result<()> {
                    if safe_path(&self.root, &change.relative)? != change.path {
                        return Err(
                            "another process changed the path; preserved its content".into()
                        );
                    }
                    let current = read_optional(&change.path)?;
                    if current == change.before {
                        return Ok(());
                    }
                    if current.as_deref() != Some(change.after.as_slice()) {
                        return Err(
                            "another process changed the file; preserved its content".into()
                        );
                    }
                    if let Some(before) = &change.before {
                        atomic_write(&change.path, before)?;
                    } else {
                        fs::remove_file(&change.path)?;
                    }
                    Ok(())
                })();
                if let Err(rollback) = restore {
                    failures.push(format!("{}: {rollback}", change.relative));
                }
            }
            for dir in directories.into_iter().rev() {
                let _ = fs::remove_dir(dir);
            }
            if failures.is_empty()
                && let Some(active) = active
            {
                fs::remove_file(active)?;
            }
            let detail = if failures.is_empty() {
                "target changes rolled back".to_owned()
            } else {
                format!("rollback incomplete: {}", failures.join("; "))
            };
            return Err(format!(
                "apply failed: {error}; {detail}; backups: {}",
                backup.display()
            )
            .into());
        }
        Ok(())
    }
}

fn existing<'a>(
    root: &Path,
    changes: &'a mut IndexMap<String, Change>,
    relative: &str,
    missing: &str,
) -> Result<&'a mut Change> {
    let path = safe_path(root, relative)?;
    Ok(match changes.entry(key(&path)) {
        indexmap::map::Entry::Occupied(entry) => entry.into_mut(),
        indexmap::map::Entry::Vacant(entry) => {
            let bytes = read_optional(&path)?.ok_or_else(|| format!("{missing}: {relative}"))?;
            entry.insert(Change {
                relative: relative.to_owned(),
                path,
                before: Some(bytes.clone()),
                after: bytes,
            })
        }
    })
}

fn unique_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{time:x}{:08x}{:016x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let temporary = path.with_file_name(format!(".plugin-overlay-{}", unique_id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        if let Ok(metadata) = fs::metadata(path) {
            fs::set_permissions(&temporary, metadata.permissions())?;
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn install_host_pro(root: &Path, engine: &Path) -> Result<()> {
    let data = read_overlay(&canonical(&engine.join("bridge"))?, "host.pro")?;
    let target = safe_path(root, "tools/engine-packs/host.pro")?;
    fs::create_dir_all(target.parent().ok_or("missing host.pro directory")?)?;
    atomic_write(&target, &data)
}

pub(crate) fn apply_to_stage(android: &Path, stage: &Path) -> Result<usize> {
    let android = canonical(android)?;
    let stage = canonical(stage)?;
    if stage != android.join("out").join("b") {
        return Err("host preparation requires the disposable out/b checkout".into());
    }
    let engine = android.join("engine");
    let plan = Plan::prepare(&stage, &engine, &Options::default(), true)?;
    plan.apply()?;
    install_host_pro(&plan.root, &engine)?;
    Ok(plan.changes.len())
}

pub fn run(root: &Path, options: Options) -> Result<()> {
    if let Some(stage) = &options.stage {
        println!("Prepared {} files", apply_to_stage(root, stage)?);
        return Ok(());
    }
    if (options.apply || options.fetch) && env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        return Err("Use a disposable Actions checkout for preparation. Omit --apply and --fetch for local preflight.".into());
    }
    let engine = root.join("engine");
    let plan = Plan::prepare(root, &engine, &options, false)?;
    if options.apply {
        plan.apply()?;
        if !options.provider {
            install_host_pro(&plan.root, &engine)?;
        }
    }
    if options.plan_json {
        println!("{}", serde_json::to_string(&plan.json())?);
    } else {
        let mode = if options.provider { "Provider" } else { "Host" };
        println!("{mode} preflight passed for {} files", plan.changes.len());
    }
    Ok(())
}

mod overlay;
pub use overlay::{Build, Overlay, Verify};

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Result<Self> {
            let path = env::temp_dir().join(format!("entiny-host-test-{}", unique_id()));
            fs::create_dir(&path)?;
            Ok(Self(canonical(&path)?))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn moved_edit_keeps_the_legacy_anchor_for_old_checkouts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = canonical(dir.path())?;
        let edit = edit(&json!({
            "path": "legacy.kt",
            "moved_to": "current.kt",
            "before": "anchor",
            "after": "hook\nanchor",
        }))?;
        fs::write(root.join("legacy.kt"), b"anchor")?;
        assert_eq!(choose_edit_path(&root, &edit)?, "legacy.kt");
        fs::write(root.join("current.kt"), b"different")?;
        let current = choose_edit_path(&root, &edit)?;
        assert_eq!(current, "current.kt");
        assert!(edit_bytes(&fs::read(root.join(current))?, &edit).is_err());
        fs::write(root.join(current), b"anchor")?;
        assert_eq!(
            edit_bytes(&fs::read(root.join(current))?, &edit)?,
            b"hook\nanchor"
        );
        Ok(())
    }

    #[test]
    fn reject_unsafe_paths_and_writing_plan_flags() {
        for bad in [
            "",
            "C:/out",
            "/abs",
            "foo/../escape",
            "foo\\.git\\config",
            "foo//bar",
            "foo/.GIT/index",
            "foo\0bar",
        ] {
            assert!(relative(bad).is_err(), "{bad:?}");
        }
        assert_eq!(relative("src\\foo/bar").unwrap(), "src/foo/bar");
        use clap::Parser;
        let parse = |args: &[&str]| {
            crate::Cli::try_parse_from(
                ["engine", "bridge", "prepare-host"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&["target"]).is_err());
        assert!(parse(&["--apply", "--plan-json"]).is_err());
        assert!(parse(&["--fetch", "--plan-json"]).is_err());
        assert!(parse(&["--provider", "--plan-json"]).is_ok());
    }

    #[test]
    fn local_preparation_rejects_the_project_root() -> Result<()> {
        let Fixture(root) = &Fixture::new()?;
        assert!(
            apply_to_stage(root, root)
                .unwrap_err()
                .to_string()
                .contains("disposable out/b")
        );
        Ok(())
    }

    #[test]
    fn edits_require_one_anchor_and_preserve_crlf() -> Result<()> {
        let edit = Edit {
            path: "fixture.java".into(),
            before: "anchor\nbody".into(),
            after: "anchor\nbody\nhook".into(),
            alternatives: vec!["old\nbody".into()],
            variants: Vec::new(),
            moved_to: None,
        };
        let data = b"\xef\xbb\xbfintro\r\nanchor\r\nbody\r\nend\r\n";
        let result = b"\xef\xbb\xbfintro\r\nanchor\r\nbody\r\nhook\r\nend\r\n";
        assert_eq!(edit_bytes(data, &edit)?, result);
        assert_eq!(edit_bytes(result, &edit)?, result);
        assert_eq!(edit_bytes(b"old\nbody", &edit)?, b"anchor\nbody\nhook");
        assert!(edit_bytes(b"nothing", &edit).is_err());
        assert!(edit_bytes(b"anchor\nbody\nhook\nold\nbody", &edit).is_err());
        assert!(edit_bytes(b"anchor\nbody\nanchor\nbody", &edit).is_err());
        assert!(edit_bytes(b"\xffinvalid UTF-8", &edit).is_err());
        let mut spans = HashSet::new();
        occurrences("ééé\n", "éé", &mut spans)?;
        assert_eq!(spans, HashSet::from([(0, 4), (2, 6)]));
        assert_eq!(
            format_like(b"a\nb\n", Some(data)),
            b"\xef\xbb\xbfa\r\nb\r\n"
        );
        Ok(())
    }

    #[test]
    fn resource_merge_keeps_raw_bytes_and_blocks_conflicts() -> Result<()> {
        let original = b"\xef\xbb\xbf<resources>\r\n  <string name=\"key\">a &amp; b</string>\r\n</resources>\r\n";
        let same = b"<resources><string name='key'><![CDATA[a & b]]></string></resources>";
        assert_eq!(xml::merge(original, same, "values.xml")?, original);
        let payload = b"<resources>\n  <plurals name=\"days\">\n    <item quantity=\"one\">one</item>\n  </plurals>\n</resources>";
        let merged = xml::merge(original, payload, "values.xml")?;
        assert_eq!(merged, b"\xef\xbb\xbf<resources>\r\n  <string name=\"key\">a &amp; b</string>\r\n  <plurals name=\"days\">\r\n    <item quantity=\"one\">one</item>\r\n  </plurals>\r\n</resources>\r\n");
        assert_eq!(xml::merge(&merged, payload, "values.xml")?, merged);
        for invalid in [
            "<resources><string name='key'>else</string></resources>",
            "<!DOCTYPE resources><resources/>",
            "<resources><string name='key'>&nope;</string></resources>",
            "<resources><string name='key'/><string name='key'/></resources>",
            "<resources><string name='key'></plurals></resources>",
        ] {
            assert!(
                xml::merge(original, invalid.as_bytes(), "values.xml").is_err(),
                "{invalid}"
            );
        }
        Ok(())
    }

    #[test]
    fn apply_preserves_concurrent_change_and_rolls_back_failed_state() -> Result<()> {
        let Fixture(root) = &Fixture::new()?;
        let state = root.join("state");
        let path = root.join("hello");
        let nested = root.join("new/sub/file");
        fs::write(&path, b"before")?;
        let plan = Plan {
            root: root.clone(),
            state: state.clone(),
            changes: vec![
                Change {
                    relative: "hello".into(),
                    path: path.clone(),
                    before: Some(b"before".to_vec()),
                    after: b"after".to_vec(),
                },
                Change {
                    relative: "new/sub/file".into(),
                    path: nested.clone(),
                    before: None,
                    after: b"new".to_vec(),
                },
            ],
            installed: Map::new(),
        };
        fs::write(&path, b"other")?;
        assert!(
            plan.apply()
                .unwrap_err()
                .to_string()
                .contains("file changed after preflight")
        );
        assert_eq!(fs::read(&path)?, b"other");
        assert!(!state.exists());
        fs::write(&path, b"before")?;
        fs::create_dir_all(state.join("installed.json"))?;
        assert!(
            plan.apply()
                .unwrap_err()
                .to_string()
                .contains("target changes rolled back")
        );
        assert_eq!(fs::read(&path)?, b"before");
        assert!(!root.join("new").exists());
        fs::remove_dir(state.join("installed.json"))?;
        plan.apply()?;
        assert_eq!(fs::read(path)?, b"after");
        assert_eq!(fs::read(nested)?, b"new");
        assert_eq!(fs::read(state.join("installed.json"))?, b"{}");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn in_root_target_links_are_accepted_but_escaping_and_source_links_are_not() -> Result<()> {
        use std::os::unix::fs::symlink;
        let Fixture(root) = &Fixture::new()?;
        let Fixture(outside) = &Fixture::new()?;
        fs::write(root.join("file"), b"file")?;
        symlink(root.join("file"), root.join("in-link"))?;
        symlink(outside, root.join("out-link"))?;
        symlink(root.join("nonexistent"), root.join("dangling"))?;
        assert_eq!(safe_path(root, "in-link")?, root.join("file"));
        assert!(safe_path(root, "out-link/missing").is_err());
        assert!(safe_path(root, "dangling").is_err());
        assert!(read_overlay(root, "in-link").is_err());
        Ok(())
    }
}
