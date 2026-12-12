# entinyGram plugin engines

Install a compatible engine from **Settings → Plugins** in [entinyGram for Android](https://github.com/entinyGram/android). Choose inugram for JavaScript, exteraGram for Python, or both. Downloads are public and require no GitHub account. The current packages target 64-bit ARM devices running Android API 26–37.

## Plugin development

- [inugram](inugram/) contains the JavaScript and TypeScript CLI, the API declarations, the grant catalog and the [authoring guides](inugram/docs/README.md).
- [exteraGram](exteragram/) contains the [Python SDK](exteragram/sdk/), Android adapter, provider overlay and tests. This is an independent adaptation for entinyGram.

Choose **Update** next to an installed engine to check the signed catalog. Confirm the version and size to install. Restart when prompted. Removing an engine leaves plugins and their settings on the device.

## What ships

| Package | Contents |
| --- | --- |
| inugram | QuickJS and the native hook libraries |
| extera | Python 3.11, Chaquopy, provider DEX files, Python modules and the same native hook libraries |

The Android app contains the plugin bridge, permission UI, scanner and public verification key. The extera package carries its own copy of the common native libraries so it works independently of the JavaScript switch. Both copies must match byte for byte.

Each [release](https://github.com/entinyGram/engine/releases) uses the tag `engines-<hostBuild>`. A fresh release contains two `.egengine` files, `catalog.json` and `catalog.sig`. Later releases for that build retain previous archives. The signed catalog selects the current pair. The signature covers the catalog bytes, including the exact host identity, engine version, ABI, file size and SHA-256 of each package. The Android client verifies the signed metadata and payload on download and again before loading a cached engine. A signature identifies the publisher and detects changes. Only install plugins you trust.

## Building

Run **Build signed engine packs** on `main` with the full 40-character commit of the Android app and an engine version such as `1.0.0`. Leave publishing off for a build-only run. The workflow checks the Android revision against `entinyGram/android` main, uses both SDKs and the [provider overlay](exteragram/manifest/) from the same engine revision, compiles a disposable provider and extracts the engine files. Only the two validated packages are uploaded as build artifacts.

For publication, select **Request approval to sign and publish both engines**. Check the source revision and both SHA-256 values on the Actions summary before approving the `engine-signing` job. Only that job receives the protected `ENGINE_SIGNING_KEY` secret. The release step checks the signature against [the pinned public key](public-key.spki) before publication. No private key, API token or provider APK belongs in a release. A new Android revision gets a distinct release tag.

The Android project supplies [the host and native sources](https://github.com/entinyGram/android/tree/main/src). The [provider manifest](exteragram/manifest/sources.json) pins public dependencies and supplies the Python provider, upstream references and build inputs. The [Chaquopy importer license](extera-bootstrap/LICENSE-chaquopy.txt) is also included in the packaged bootstrap.

## Updating an existing Android build

Use a higher version such as `0.1.0-beta.4` after `0.1.0-beta.3`. The Android build identity stays fixed. A new catalog must have a higher sequence number and target the same release channel, host, API and ABI. Keep the bridge and the shared native libraries compatible across both engines. Use a new Android build when that contract changes.

- **Published Android build** — Run **Build signed engine packs** with the original full Android commit, the new version and **Update an existing release for this Android build**. Leave publishing off to test the build. Enable publishing to request review.
- **Local preview APK** — Create an unpublished prerelease draft tagged `engines-<host>-<version>` with exactly the two new versioned packages. Under **Sign a reviewed ARM64 preview**, select **Update a published preview from a versioned draft** and enter its ID, the original host fingerprint, the new version and both SHA-256 values. The draft remains unpublished. The signed pair goes to the existing preview.
- **Approval** — Compare the build identity, versions and digests in the run summary before approving `engine-signing`. The signing key is scoped to signing. Publication uses the checked-in public key and the repository token.

The publisher verifies the current catalog and the new files, uploads versioned archives and checks GitHub's digests before switching the two catalog filenames. During the switch a client can briefly receive mismatched metadata. It rejects the update and keeps its installed engine. Tap **Update** again after publication. Earlier archives remain available for downloads already in progress.

If an upload fails before the switch, identical versioned assets can be reused on retry. An existing filename with different bytes stops the run. The publisher attempts to restore the old names on a failed rename. If interrupted mid-switch, inspect the release assets before retrying. Keep the matching signed pair together. After a new catalog has been served, publish a higher sequence to correct it. Clients reject older sequences.

## Local checks

Use Bun 1.4.2, Node.js 22+, Python 3.11 and JDK 21. Set `ANDROID` to the compatible Android source checkout for Java verification. Neither the tests nor the archive verifier execute provider code.

```sh
bun install --cwd inugram --frozen-lockfile --ignore-scripts
bun run --cwd inugram typecheck
bun run --cwd inugram build
bun test ./exteragram/tests
python3 -B exteragram/sdk/check.py
python3 -B -m unittest discover -s exteragram/tests -p 'test_*.py'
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
