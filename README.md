# entinyGram plugin engines

Install a compatible engine from **Settings → Plugins** in [entinyGram for Android](https://github.com/entinyGram/android). Choose inugram for JavaScript, exteraGram for Python, or both. Downloads are public and require no GitHub account. The current packages target 64-bit ARM devices running Android API 26–37.

## What ships

| Package | Contents |
| --- | --- |
| inugram | QuickJS and the native hook libraries |
| extera | Python 3.11, Chaquopy, provider DEX files, Python modules and the same native hook libraries |

The Android app contains the plugin bridge, permission UI, scanner and public verification key. The extera package carries its own copy of the common native libraries so it works independently of the JavaScript switch. Both copies must match byte for byte.

Each [release](https://github.com/entinyGram/engine/releases) uses the tag `engines-<hostBuild>`. It contains two `.egengine` files, `catalog.json` and `catalog.sig`. The signature covers the catalog bytes, including the exact host identity, engine version, ABI, file size and SHA-256 of each package. The Android client verifies the signed metadata and payload on download and again before loading a cached engine. A signature identifies the publisher and detects changes. Only install plugins you trust.

## Building

Run **Build signed engine packs** on `main` with the full 40-character commit of the Android app and an engine version such as `1.0.0`. Leave publishing off for a build-only run. The workflow checks the Android revision against `entinyGram/android` main, applies the pinned [extera overlay](https://github.com/entinyGram/extera/tree/2c69fa3ce9d851f4e096f5c1520485ef2f78dfcc), compiles a disposable provider and extracts the engine files. Only the two validated packages are uploaded as build artifacts.

For publication, select **Request approval to sign and publish both engines**. Check the source revision and both SHA-256 values on the Actions summary before approving the `engine-signing` job. Only that job receives the protected `ENGINE_SIGNING_KEY` secret. The release step checks the signature against [the pinned public key](public-key.spki) before publication. No private key, API token or provider APK belongs in a release. A new Android revision gets a distinct release tag.

The Android project supplies [the host and native sources](https://github.com/entinyGram/android/tree/main/src). The separately pinned overlay supplies the Python provider, upstream references and build inputs. The [Chaquopy importer license](extera-bootstrap/LICENSE-chaquopy.txt) is also included in the packaged bootstrap.

## Local checks

Use Node.js 22+, Python 3.11 and JDK 21. Set `ANDROID` to the compatible Android source checkout for Java verification. Neither the tests nor the archive verifier execute provider code.

```sh
node --test *.test.mjs
python3 -B -m unittest discover -s . -p 'test_*.py'
python3 -B -m unittest discover -s extera-bootstrap -p 'test_*.py'
python3 -B verify_artifacts.py --android "$ANDROID" packs/*.egengine
python3 -B check_pair.py packs "$HOST" "$VERSION"
node release.mjs --preview packs out/test-catalog "$HOST" "$VERSION" 1
python3 -B verify_artifacts.py --android "$ANDROID" --signed out/test-catalog packs/*.egengine
```

The preview command uses an ephemeral signing key. Official clients reject that signature. A device test should cover first launch, standalone use of each engine, both together, offline restart, failed startup recovery and removal. See [catalog format](README-catalog.md) and [Python runtime](extera-bootstrap/README.md).

## Local Android previews

The preview workflow accepts a draft prerelease with exactly two validated engine archives. Use the local host fingerprint, prerelease version and independent SHA-256 values from the build. The first job checks the draft and reports its digests. After the environment review, the signing job downloads both assets again and compares the exact bytes, filenames and host binding. Publication checks all four uploaded digests. The workflow never accepts a replacement key from the draft.
