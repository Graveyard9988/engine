<p align="center">
  <img src="assets/banner.svg" width="100%" alt="entinyGram engine" />
</p>

<p align="center">
  <a href="docs/">docs</a> · <a href="https://github.com/entinyGram/engine/releases">releases</a> · <a href="https://github.com/entinyGram/android">android</a>
</p>

# engine

two optional plugin engines for entinyGram. install either one, or both, from **Settings → Plugins** on arm64 and armv7 devices running Android 8 through API 37. downloads are public.

select `armeabi-v7a` with publishing and release updates disabled to build both packages as a separate workflow artifact. after checking the artifact, use the catalog extension workflow with its run id, zip sha-256, android revision and version. it verifies and retains the existing arm64 pair, signs all four entries and creates a new release. the original tag is preserved.

| engine | write plugins | try them on a device |
| --- | --- | --- |
| inugram | [JavaScript and TypeScript](inugram/docs/README.md) | [inu cli](inugram/cli/) |
| exteraGram | [Python 3.11](exteragram/sdk/) | [developer mode](docs/development.md) |

## engine tooling

Run `cargo run --locked -- --help` here for the Rust CLI in [tools/src](tools/src/). Run `cargo test --locked --all-features` with CPython 3.11 and JDK 21 to include the SDK, importer and Java bridge tests. The [build guide](docs/build.md) covers the signing workflow and the [host guide](bridge/) lists commands for the Android checkout. The scanner and its JNI wrapper keep their own Cargo manifests and lockfiles.

## updates

open **Plugins** to check for updates. **Update** appears beside an installed engine when the signed catalog offers a new package. confirm the download and restart if prompted. removing an engine keeps your plugins and their settings.

the app verifies the catalog signature, host api, architecture and package digest. [how releases work](docs/build.md)

## plugin scanner

the [scanner](scanner/) runs locally in an isolated Android process. the app downloads the matching module on demand and checks its SHA-256 against the digest in the APK.

## telegram mirror

the **Telegram mirror** option in **Settings → Plugins** is on by default. downloads use the current Telegram account first and fall back to GitHub. turn it off to use GitHub only. the app checks the same signed catalog and package hashes on both paths.

grant the bot permission to post in @entinyGramStorage and set `ENGINE_MIRROR_BOT_TOKEN` in the engine repository's `engine-signing` environment. without that secret, releases skip the mirror with a warning. both release and signed preview workflows upload the two documents first, then post their message IDs with the original catalog and signature. the combined release posts an arm64 index for older clients and a second index with both pairs in arm64, armv7 order. keep the indexes and their documents together.
