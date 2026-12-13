# android host for downloadable engines

The published ARM64 APK includes plugin settings, the permission and scanning UI, Java and Kotlin hooks, the Python bridge and the trusted P-256 public key. It omits the engine binaries. A fresh installation keeps both engines off. Opening Plugins shows installation choices. Opening Plugins checks the signed catalog for installed engines. The archive download waits for a second confirmation showing the signed version and size.

The build workflow uses the normal plugin-capable checkout with `-Pinu.external.engines=true`, `-Pinu.engine.hostBuild=<40 hex digits>` and `-Pinu.engine.publicKey=<Base64 DER SPKI>`. The Android copy of `src/engine/public-key.spki` must match the public key in [entinyGram/engine](https://github.com/entinyGram/engine). Production builds use the full Android commit. A local preview uses a separate fingerprint of its inputs. Installing an APK with a different fingerprint requires matching engine downloads. Plugin files and preferences are retained.

## preparation

run these commands from the Android checkout. the host workflow downloads only the bridge, the manifest, selected Android resources and sources, and two JSON files for generation. the provider build uses the full engine checkout. preparation copies `host.pro` to the ignored `tools/engine-packs/` directory used by the Android Gradle patch.

The workflow checks out [entinyGram/engine](https://github.com/entinyGram/engine) at `engine/` before setup. The JavaScript SDK and permission catalogue live in `engine/inugram/`. The Python SDK lives in `engine/exteragram/sdk/src/`, next to the provider overlay. The ARM64 APK contains the ShadowHook Java registration class and the 1,112-byte initialization probe from ShadowHook 2.0.1. The host verifier pins its SHA-256. ShadowHook must load this probe by name during initialization. Preloading it with `System.load` breaks the first-load check. The actual ShadowHook, LSPlant and native runtime libraries come from the selected signed package. In the host profile, `prepare-host.ts` applies the event, intent, settings and permission hooks. It binds the bridge to an explicit provider class loader. Only the provider profile includes Python, native hook libraries and provider classes. Its APK is a disposable build input for [the engine packager](https://github.com/entinyGram/engine).

The two preflights below read the existing checkout and cached pinned sources. Set `ENTINY_ENGINE_CACHE` to reuse an existing cache of the pinned public sources. Only a disposable build checkout should receive the generated files.

```sh
bun install --cwd engine/inugram --frozen-lockfile --ignore-scripts
bun run typecheck-plugins
node engine/bridge/trust.mjs
python3 -B engine/bridge/check_inugram_boundary.py
python3 -B -m unittest discover -s engine/bridge
bun engine/bridge/prepare-host.ts
bun engine/bridge/prepare-host.ts --provider
python3 -B engine/bridge/check_host_apk.py "$APK" --extera "$EXTERA_PACK" --sdk "$ANDROID_HOME"
```

The SDK check uses Java 17 or later, Android platform 36 and the Android command-line tools. It compares the provider's field and method references against the compiled APK. Run it on the exact pair before submitting a preview for signing. A provider taken from an optimized APK may depend on synthetic or private members that only exist in that build.

## verification

The app fetches `catalog.json` and `catalog.sig` from the release named `engines-<hostBuild>`. No GitHub credentials are shipped. The verifier authenticates the raw catalog bytes before reading the JSON, checks the selected target and rejects expired or rolled-back remote metadata. It checks the archive length and SHA-256 while writing it into private no-backup storage. Each file must match the manifest, the allowed inventory and the expected ABI.

A cached engine is reverified with its signed receipt on each cold start. Loading uses a fresh read-only stage. A failed boot leaves a marker to stop crash loops. Removing an active engine requires a restart to release its native libraries. User-installed plugins remain on disk.

## updates

Tap **Update** when it appears next to an installed engine. The app verifies the installed receipt and the current signed catalog. It shows both versions and the download size when the signed sequence advances and the digest changes. The previous receipt stays active until the new download passes validation. Disabled engines stay disabled. Restart after updating an engine already loaded into the process. The downloadable Python provider uses this same signed release path for the SDK.

## device test

Start with both switches off. Install each engine alone, then both together. Check a harmless plugin in each language, including one that uses method hooks. If initialization fails, Plugins shows the failing library or the ShadowHook error code below the engines. Close and reopen the app offline, disable each engine and remove it. Confirm that plugin data survives, a mismatched package never starts and a failed startup can be recovered from Plugins. Normal updates use the single APK per CPU architecture. An older client that filters for `-plugins-` may need a one-time manual update.
