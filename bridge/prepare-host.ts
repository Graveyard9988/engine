import { readFileSync, mkdirSync, copyFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import {
  BUNDLE, acquire, applyPlan, buildPlan, digest, loadManifest, type Manifest, type Source,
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
  let text = payload.toString("utf8").replaceAll("\r\n", "\n");
  const direct = text.match(/Class\.forName\(/g)?.length;
  if (direct !== 11) throw new Error("Review new Extera class lookups before loading the provider");
  text = text.replaceAll("Class.forName(", "ExternalPythonHost.resolve(")
    .replace(/(private fun get\w+Class\(\): Class<\*>\? \{)/g,
      "$1\n        if (!ExternalPythonHost.available()) return null")
    .replace(/(fun handle(?:MessageTap|ViewIntent)\([^\n]*\): Boolean \{)/g,
      "$1\n        if (!available()) return false")
    .replace(/(private fun invokeMenu\([^\n]*\): Any\? \{)/,
      "$1\n        if (!ExternalPythonHost.available()) return null")
    .replace("fun mirrors(): List<Plugin> {", "fun mirrors(): List<Plugin> {\n        if (!available()) return emptyList()")
    .replace("if (!InuConfig.PYTHON_PLUGINS.value || path == null", "if (!available() || path == null");
  return Buffer.from(text.trimEnd() + "\n\n" + readFileSync(join(import.meta.dir, "ExternalPythonHost.kt.in"), "utf8"));
}

export function prepare(repo: string, provider: boolean, fetch: boolean) {
  const manifest = manifestFor(loadManifest(BUNDLE), provider);
  const cache = process.env.ENTINY_ENGINE_CACHE || join(BUNDLE, "var/cache");
  const pinned = (source: Source) => acquire(source, fetch ? undefined : join(cache, digest(source.url).slice(0, 20) + ".git"), cache);
  const plan = buildPlan(repo, BUNDLE, manifest, pinned(manifest.upstream),
    provider ? pinned(manifest.runtime_upstream!) : undefined);
  if (!provider) {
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
