import { readFileSync, mkdirSync, copyFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import {
  BUNDLE, acquire, applyPlan, buildPlan, digest, loadManifest, overlayFile, readFile, safePath,
  type Manifest, type Plan, type Source,
} from "../exteragram/lib/overlay.ts";

const root = resolve(import.meta.dir, "../..");
const bridge = "src/fork/helpers/plugins/PythonEngineBridge.kt";
const java = "engine/exteragram/engine/java/";
const hostJava = "worktree/TMessagesProj/src/main/java/";
const drawable = "worktree/TMessagesProj/src/main/res/drawable";

export function manifestFor(source: Manifest, provider: boolean): Manifest {
  if (provider) return source;
  const manifest = structuredClone(source);
  manifest.edits = manifest.edits!.filter(edit => !edit.path.endsWith("build.gradle"));
  const viewer = hostJava + "org/telegram/ui/PhotoViewer.java";
  const player = hostJava + "org/telegram/ui/Components/VideoPlayer.java";
  const insert = (path: string, before: string, lines: string) =>
    manifest.edits!.push({ path, before, after: before + "\n" + lines });
  insert("worktree/TMessagesProj_App/build.gradle", "            include 'jni/arm64-v8a/libshadowhook_nothing.so'",
    "            include 'jni/armeabi-v7a/libshadowhook_nothing.so'");
  insert(viewer, "import android.content.Intent;", [
    "import androidx.media3.common.text.CueGroup;",
    "import com.exteragram.messenger.components.ChooseSubtitlesLayout;",
    "import com.exteragram.messenger.utils.VideoSubtitlesHelper;",
  ].join("\n"));
  insert(viewer, "    private ActionBarMenuItem videoItem;",
    readFileSync(join(import.meta.dir, "PhotoViewerSubtitles.java.in"), "utf8").trimEnd().replaceAll("\r\n", "\n"));
  insert(viewer, "        videoItemIcon.setCallback(videoItem.getIconView());",
    "        subtitlesItem = null;\n        chooseSubtitlesLayout = null;");
  insert(viewer, "    private void updateQualityItems() {", "        updateExternalSubtitlesMenuItem();");
  insert(viewer, "    private void releasePlayer(boolean onClose) {", [
    "        currentSubtitleState = null;",
    "        inu_subtitlePickerPlayer = null;",
    "        if (inu_cueText != null && inu_cueText.getParent() instanceof ViewGroup) ((ViewGroup) inu_cueText.getParent()).removeView(inu_cueText);",
    "        inu_cueText = null;",
    "        if (subtitlesItem != null) subtitlesItem.setVisibility(View.GONE);",
  ].join("\n"));
  insert(viewer, "            .addGlobal(NotificationCenter.emojiLoaded)",
    "            .addGlobal(NotificationCenter.onActivityResultReceived)");
  const events = "    public void didReceivedNotification(int id, int account, Object... args) {\n";
  const failed = "        if (id == NotificationCenter.fileLoadFailed) {";
  manifest.edits.push({ path: viewer, before: events + failed, after: events +
    "        if (id == NotificationCenter.onActivityResultReceived && inu_subtitlePickerPlayer != null && (Integer) args[0] == VideoSubtitlesHelper.REQUEST) {\n" +
    "            handleSubtitlePickerActivityResult((Integer) args[0], (Integer) args[1], (Intent) args[2]);\n        }\n" + failed });
  insert(viewer, "            videoPlayer.setDelegate(new VideoPlayer.VideoPlayerDelegate() {",
    "                @Override public void inu_onCues(CueGroup group) { updateVideoSubtitles(group); }");
  insert(player, "    public interface VideoPlayerDelegate {",
    "        default void inu_onCues(androidx.media3.common.text.CueGroup group) {}");
  const size = "    @Override\n    public void onVideoSizeChanged(VideoSize videoSize) {";
  manifest.edits.push({ path: player, before: size, after:
    "    @Override\n    public void onCues(androidx.media3.common.text.CueGroup group) {\n" +
    "        if (delegate != null) delegate.inu_onCues(group);\n    }\n\n" + size });
  const boot = manifest.edits.filter(edit => edit.path.endsWith("/InuHooks.kt") && edit.before.includes("PluginManager.onAppBoot()"));
  if (boot.length !== 1) throw new Error("Expected one plugin startup hook");
  boot[0].after = boot[0].before.replace("PluginManager.onAppBoot()",
    "PluginManager.onAppBoot()\n        desu.inugram.helpers.plugins.ExternalEngines.bind(desu.inugram.helpers.plugins.ExternalPythonHost)");
  manifest.runtime_vendor = [];
  manifest.vendor_edits = [];
  manifest.vendor = manifest.vendor!.filter(file =>
    file.target.startsWith(drawable) || file.target.endsWith("/WalletPluginFreeze.java"));
  manifest.files = manifest.files!.filter(file =>
    file.target === bridge || file.target.endsWith("/PythonGrantRow.kt") ||
    file.target.startsWith(java + "de/robv/android/xposed/") || file.target.startsWith(drawable));
  for (const file of [...manifest.vendor, ...manifest.files]) {
    if (file.target.startsWith(java)) file.target = hostJava + file.target.slice(java.length);
  }
  return manifest;
}

function bindLoader(payload: Buffer) {
  const text = payload.toString("utf8").replaceAll("\r\n", "\n");
  if (text.includes("Class.forName") || !text.includes("resolvePythonClass(")) {
    throw new Error("The bridge must resolve provider classes through its loader");
  }
  return Buffer.from(text.trimEnd() + "\n\n" + readFileSync(join(import.meta.dir, "ExternalPythonHost.kt.in"), "utf8"));
}

function addScannerHost(plan: Plan) {
  const host = resolve(import.meta.dir, "../scanner/host");
  const java = "src/main/java/ua/lezneve/pluginguard/";
  for (const file of [
    "build.gradle", "consumer-rules.pro", "scanner.properties", "src/main/AndroidManifest.xml",
    "src/main/aidl/ua/lezneve/pluginguard/IAnalyzer.aidl",
    "src/main/cpp/CMakeLists.txt", "src/main/cpp/guard_loader.c",
    java + "AnalyzerService.java", java + "NativeAnalyzer.java", java + "PluginGuard.java", java + "ScannerModule.java",
  ]) {
    const relative = "src/plugin-guard/" + file;
    const path = safePath(plan.root, relative);
    const after = overlayFile(host, file);
    if (!after) throw new Error("Missing scanner host file: " + file);
    const before = readFile(path);
    if (before && !before.equals(after)) throw new Error("Conflicting scanner host file: " + relative);
    if (!before) plan.changes.push({ relative, path, before, after });
    plan.installed[relative] = digest(after);
  }
}

export function prepare(repo: string, provider: boolean, fetch: boolean) {
  const manifest = manifestFor(loadManifest(BUNDLE), provider);
  const cache = process.env.ENTINY_ENGINE_CACHE || join(BUNDLE, "var/cache");
  const pinned = (source: Source) => acquire(source, fetch ? undefined : join(cache, digest(source.url).slice(0, 20) + ".git"), cache);
  const plan = buildPlan(repo, BUNDLE, manifest, pinned(manifest.upstream),
    provider ? pinned(manifest.runtime_upstream!) : undefined);
  addScannerHost(plan);
  if (!provider) {
    for (const file of ["components/ChooseSubtitlesLayout.java", "utils/VideoSubtitlesHelper.java"]) {
      const relative = hostJava + "com/exteragram/messenger/" + file;
      const path = safePath(repo, relative);
      const after = readFileSync(join(import.meta.dir, file.split("/")[1]));
      const before = readFile(path);
      if (before && !before.equals(after)) throw new Error("Conflicting subtitle bridge: " + relative);
      if (!before) plan.changes.push({ relative, path, before, after });
      plan.installed[relative] = digest(after);
    }
    const change = plan.changes.find(file => file.relative === bridge);
    if (!change?.after) throw new Error("Expected clean host sources for bridge preparation");
    change.after = bindLoader(change.after);
    plan.installed[bridge] = digest(change.after);
    for (const item of plan.changes) {
      if (item.relative.includes("/engine/") || item.relative.startsWith("src/fork-app/") ||
          /\.(?:so|dex|imy|py|jar|aar|apk)$/.test(item.relative)) throw new Error("Engine payload in host plan: " + item.relative);
    }
  }
  return plan;
}

if (import.meta.main) {
  const { values } = parseArgs({ args: Bun.argv.slice(2), options: {
    provider: { type: "boolean" }, apply: { type: "boolean" }, fetch: { type: "boolean" },
  }});
  if ((values.apply || values.fetch) && process.env.GITHUB_ACTIONS !== "true") {
    throw new Error("Use a disposable Actions checkout for preparation. Omit --apply and --fetch for local preflight.");
  }
  const plan = prepare(root, !!values.provider, !!values.fetch);
  if (values.apply) {
    applyPlan(plan);
    if (!values.provider) {
      const output = join(root, "tools/engine-packs");
      mkdirSync(output, { recursive: true });
      copyFileSync(join(import.meta.dir, "host.pro"), join(output, "host.pro"));
    }
  }
  console.log((values.provider ? "Provider" : "Host") + " preflight passed for " + plan.changes.length + " files");
}
