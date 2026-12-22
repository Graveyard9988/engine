# building and signing engines

run commands from the repository root.

## what ships

| package | Contents |
| --- | --- |
| inugram | QuickJS and the native hook libraries |
| extera | Python 3.11, Chaquopy, provider DEX files, Python modules and the same native hook libraries |

the Android app contains the plugin bridge, permission UI, scanner and public verification key. the extera package carries its own copy of the common native libraries so it works independently of the JavaScript switch. both copies must match byte for byte.

each [release](https://github.com/entinyGram/engine/releases) uses the tag `engines-<hostBuild>`. A fresh release contains two `.egengine` files, `catalog.json` and `catalog.sig`. later releases for that build retain previous archives. the signed catalog selects the current pair. the signature covers the catalog bytes, including the exact host identity, engine version, ABI, file size and SHA-256 of each package. the Android client verifies the signed metadata and payload on download and again before loading a cached engine. the app is not tied to an Android commit: it reads the catalog of the latest release and takes the entries that match its `hostApi`, ABI and Android version, whatever their `hostBuild`. A signature identifies the publisher and detects changes. only install plugins you trust.

## building

For a new stable release, select **both** in **Build signed engine packs** and leave **Update an existing release** off. The two jobs build ARM64 and ARMv7 from the same Android and engine revisions. With publishing enabled, signing waits for both jobs, validates each pair again and publishes one signed catalog with four packages. Standalone ARMv7 runs are for verification only.

run **Build signed engine packs** on `main` with the full 40-character commit of the Android app and an engine version such as `1.0.0`. leave publishing off for a build-only run. the workflow checks the Android revision against `entinyGram/android` main, uses both SDKs and the [provider overlay](../exteragram/manifest/) from the same engine revision, compiles a disposable provider and extracts the engine files. only the two validated packages are uploaded as build artifacts.

for publication, select **Request approval to sign and publish both engines**. check the source revision and both SHA-256 values on the Actions summary before approving the `engine-signing` job. only that job receives the protected `ENGINE_SIGNING_KEY` secret. the release step checks the signature against [the pinned public key](../public-key.spki) before publication. no private key, API token or provider APK belongs in a release. A new Android revision gets a distinct release tag.

the Android project supplies [the host and native sources](https://github.com/entinyGram/android/tree/main/src). the [provider manifest](../exteragram/manifest/sources.json) pins public dependencies and supplies the Python provider, upstream references and build inputs. the [Chaquopy importer license](../extera-bootstrap/LICENSE-chaquopy.txt) is also included in the packaged bootstrap.

## updating an existing android build

use a higher version such as `0.1.0-beta.4` after `0.1.0-beta.3`. the Android build identity stays fixed. A new catalog must have a higher sequence number and target the same release channel, host, API and ABI. keep the bridge and the shared native libraries compatible across both engines. when that contract changes, raise `HOST_API` in the app and publish packs with the new `hostApi`.

- **published Android build** — Run **Build signed engine packs** with the original full Android commit, the new version and **Update an existing release for this Android build**. leave publishing off to test the build. enable publishing to request review.
- **local preview APK** — Create an unpublished prerelease draft tagged `engines-<host>-<version>` with exactly the two new versioned packages. under **Sign a reviewed ARM64 preview**, select **Update a published preview from a versioned draft** and enter its ID, the original host fingerprint, the new version and both SHA-256 values. the draft remains unpublished. the signed pair goes to the existing preview.
- **approval** — Compare the build identity, versions and digests in the run summary before approving `engine-signing`. the signing key is scoped to signing. publication uses the checked-in public key and the repository token.

the publisher verifies the current catalog and the new files, uploads versioned archives and checks GitHub's digests before switching the two catalog filenames. during the switch a client can briefly receive mismatched metadata. it rejects the update and keeps its installed engine. tap **Update** again after publication. earlier archives remain available for downloads already in progress.

if an upload fails before the switch, identical versioned assets can be reused on retry. an existing filename with different bytes stops the run. the publisher attempts to restore the old names on a failed rename. if interrupted mid-switch, inspect the release assets before retrying. keep the matching signed pair together. after a new catalog has been served, publish a higher sequence to correct it. clients reject older sequences.

## local checks

Use stable Rust and JDK 21. The inugram SDK uses Bun 1.4.2 and Node.js 24 for Vite. CPython 3.11 is needed for the Python SDK, runtime tests and Cython build. Set `PYO3_PYTHON` to the interpreter path if multiple Python versions are installed. set `ANDROID` to the compatible Android source checkout for Java verification. neither the tests nor the archive verifier execute provider code.

```sh
bun install --cwd inugram --frozen-lockfile --ignore-scripts
bun run --cwd inugram typecheck
bun run --cwd inugram build
cargo test --locked --all-features
cargo test --locked --manifest-path scanner/Cargo.toml
cargo run --locked --features python -- extera check-sdk
cargo run --locked -- verify-artifacts --android "$ANDROID" packs/*.egengine
cargo run --locked -- check-pair packs "$HOST" "$VERSION"
cargo run --locked -- release --preview packs out/test-catalog "$HOST" "$VERSION" 1
cargo run --locked -- verify-artifacts --android "$ANDROID" --signed out/test-catalog packs/*.egengine
```

the preview command uses an ephemeral signing key. official clients reject that signature. A device test should cover first launch, standalone use of each engine, both together, offline restart, failed startup recovery and removal. see [catalog format](catalog.md) and [Python runtime](../extera-bootstrap/README.md).

## package commands

`cargo run --locked -- assemble --help` lists the provider APK, Android SDK, Chaquopy JAR and output options. Set `ENGINE_ABI=armeabi-v7a` for ARMv7. The default is `arm64-v8a`. To package an extracted directory, use `pack-inugram` or `pack-extera` with `--input-dir`, `--output`, `--version`, `--host-build` and `--host-api 1`. Output archives must be new files outside the input directory.

The workflows run `review-preview` against GitHub drafts, `update-release --check` before updates, and `update-release --publish` to switch signed catalogs. `extend-catalog` keeps the approved ARM64 pair and adds ARMv7. `telegram-mirror` verifies the signature and every document before sending either album. The GitHub commands use the authenticated `gh` CLI.

## local android previews

the preview workflow accepts a draft prerelease with exactly two validated engine archives. use the local host fingerprint, prerelease version and independent SHA-256 values from the build. the first job checks the draft and reports its digests. after the environment review, the signing job downloads both assets again and compares the exact bytes, filenames and host binding. publication checks all four uploaded digests. the workflow never accepts a replacement key from the draft.
