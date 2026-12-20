# android host for downloadable engines

the published ARM64 APK includes plugin settings, the permission and scanning UI, Java and Kotlin hooks, the Python bridge and the trusted P-256 public key. it omits the engine binaries. A fresh installation keeps both engines off. opening Plugins shows installation choices. opening Plugins checks the signed catalog for installed engines. the archive download waits for a second confirmation showing the signed version and size.

the build workflow uses the normal plugin-capable checkout with `-Pinu.external.engines=true`, `-Pinu.engine.hostBuild=<40 hex digits>` and `-Pinu.engine.publicKey=<Base64 DER SPKI>`. the Android copy of `src/engine/public-key.spki` must match the public key in [entinyGram/engine](https://github.com/entinyGram/engine). production builds use the full Android commit. A local preview uses a separate fingerprint of its inputs. the fingerprint does not limit which packs the app installs, see verification. plugin files and preferences are retained.

## preparation

run these commands from the Android checkout. the host workflow needs the Rust CLI, bridge, scanner host, manifest, selected Android resources and sources, and two JSON files for generation. the provider build uses the full engine checkout. preparation copies `host.pro` to the ignored `tools/engine-packs/` directory used by the Android Gradle patch.

the workflow checks out [entinyGram/engine](https://github.com/entinyGram/engine) at `engine/` before setup. the JavaScript SDK and permission catalogue live in `engine/inugram/`. the Python SDK lives in `engine/exteragram/sdk/src/`, next to the provider overlay. the ARM64 APK contains the ShadowHook Java registration class and the 1,112-byte initialization probe from ShadowHook 2.0.1. the host verifier pins its SHA-256. ShadowHook must load this probe by name during initialization. preloading it with `System.load` breaks the first-load check. the actual ShadowHook, LSPlant and native runtime libraries come from the selected signed package. in the host profile, `bridge prepare-host` applies the event, intent, settings and permission hooks. it binds the bridge to an explicit provider class loader. only the provider profile includes Python, native hook libraries and provider classes. its APK is a disposable build input for [the engine packager](https://github.com/entinyGram/engine).

For a sparse host checkout, include `/Cargo.toml`, `/Cargo.lock` and `/tools/src/` alongside the bridge, scanner host and selected SDK and overlay files. The CLI resolves Android paths relative to the engine checkout. Use `--repo` to override the Android root. The JavaScript syntax command calls `node --check` on each runtime file.

The two preflights below read the existing checkout and cached pinned sources. set `ENTINY_ENGINE_CACHE` to reuse an existing cache of the pinned public sources. only a disposable build checkout should receive the generated files.

```sh
bun install --cwd engine/inugram --frozen-lockfile --ignore-scripts
bun run --cwd engine/inugram typecheck
cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-plugin-syntax
cargo run --locked --manifest-path engine/Cargo.toml -- bridge trust
cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-boundary
cargo test --locked --manifest-path engine/Cargo.toml boundary::android_guards
cargo run --locked --manifest-path engine/Cargo.toml -- bridge prepare-host
cargo run --locked --manifest-path engine/Cargo.toml -- bridge prepare-host --provider
cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-host-apk "$APK" --extera "$EXTERA_PACK" --sdk "$ANDROID_HOME"
```

A disposable Actions checkout can use `bridge prepare-host --apply --fetch` and add `--provider` for the provider profile. For a local staged host, `bridge prepare-host --stage out/b` only accepts the existing Android staging directory and uses the local source cache. The host command runs from the Android root with the same Cargo prefix shown above.

The SDK check uses Java 17 or later, Android platform 36 and the Android command-line tools. it compares the provider's field and method references against the compiled APK. run it on the exact pair before submitting a preview for signing. A provider taken from an optimized APK may depend on synthetic or private members that only exist in that build.

## verification

the app fetches `catalog.json` and `catalog.sig` from the latest release of this repository. it takes the entries that match its `hostApi`, process ABI and Android API level, whatever their `hostBuild`, and downloads each package from the release the entry names. any app build picks up the latest packs, so when a change breaks them, raise `HOST_API` in the app and publish packs with the new `hostApi`. no GitHub credentials are shipped. the verifier authenticates the raw catalog bytes before reading the JSON, checks the selected target and rejects expired or rolled-back remote metadata. it checks the archive length and SHA-256 while writing it into private no-backup storage. each file must match the manifest, the allowed inventory and the expected ABI.

A cached engine is reverified with its signed receipt on each cold start. loading uses a fresh read-only stage. A failed boot leaves a marker to stop crash loops. removing an active engine requires a restart to release its native libraries. user-installed plugins remain on disk.

## updates

tap **Update** when it appears next to an installed engine. the app verifies the installed receipt and the current signed catalog. it shows both versions and the download size when the signed sequence advances and the digest changes. the previous receipt stays active until the new download passes validation. disabled engines stay disabled. restart after updating an engine already loaded into the process. the downloadable Python provider uses this same signed release path for the SDK.

## device test

start with both switches off. install each engine alone, then both together. check a harmless plugin in each language, including one that uses method hooks. if initialization fails, Plugins shows the failing library or the ShadowHook error code below the engines. close and reopen the app offline, disable each engine and remove it. confirm that plugin data survives, a mismatched package never starts and a failed startup can be recovered from Plugins. normal updates use the single APK per CPU architecture. an older client that filters for `-plugins-` may need a one-time manual update.
