# building and signing engines

run commands from the repository root.

## what ships

| package | Contents |
| --- | --- |
| inugram | QuickJS and the native hook libraries |
| extera | Python 3.11, Chaquopy, provider DEX files, Python modules and the same native hook libraries |

the Android app contains the plugin bridge, permission UI, scanner and public verification key. the extera package carries its own copy of the common native libraries so it works independently of the JavaScript switch. both copies must match byte for byte.

each [release](https://github.com/entinyGram/engine/releases) uses the tag `engines-<hostBuild>`. A fresh release contains two `.egengine` files, `catalog.json` and `catalog.sig`. later releases for that build retain previous archives. the signed catalog selects the current pair. the signature covers the catalog bytes, including the exact host identity, engine version, ABI, file size and SHA-256 of each package. the Android client verifies the signed metadata and payload on download and again before loading a cached engine. A signature identifies the publisher and detects changes. only install plugins you trust.

## building

run **Build signed engine packs** on `main` with the full 40-character commit of the Android app and an engine version such as `1.0.0`. leave publishing off for a build-only run. the workflow checks the Android revision against `entinyGram/android` main, uses both SDKs and the [provider overlay](../exteragram/manifest/) from the same engine revision, compiles a disposable provider and extracts the engine files. only the two validated packages are uploaded as build artifacts.

for publication, select **Request approval to sign and publish both engines**. check the source revision and both SHA-256 values on the Actions summary before approving the `engine-signing` job. only that job receives the protected `ENGINE_SIGNING_KEY` secret. the release step checks the signature against [the pinned public key](../public-key.spki) before publication. no private key, API token or provider APK belongs in a release. A new Android revision gets a distinct release tag.

the Android project supplies [the host and native sources](https://github.com/entinyGram/android/tree/main/src). the [provider manifest](../exteragram/manifest/sources.json) pins public dependencies and supplies the Python provider, upstream references and build inputs. the [Chaquopy importer license](../extera-bootstrap/LICENSE-chaquopy.txt) is also included in the packaged bootstrap.

## updating an existing android build

use a higher version such as `0.1.0-beta.4` after `0.1.0-beta.3`. the Android build identity stays fixed. A new catalog must have a higher sequence number and target the same release channel, host, API and ABI. keep the bridge and the shared native libraries compatible across both engines. use a new Android build when that contract changes.

- **published Android build** — Run **Build signed engine packs** with the original full Android commit, the new version and **Update an existing release for this Android build**. leave publishing off to test the build. enable publishing to request review.
- **local preview APK** — Create an unpublished prerelease draft tagged `engines-<host>-<version>` with exactly the two new versioned packages. under **Sign a reviewed ARM64 preview**, select **Update a published preview from a versioned draft** and enter its ID, the original host fingerprint, the new version and both SHA-256 values. the draft remains unpublished. the signed pair goes to the existing preview.
- **approval** — Compare the build identity, versions and digests in the run summary before approving `engine-signing`. the signing key is scoped to signing. publication uses the checked-in public key and the repository token.

the publisher verifies the current catalog and the new files, uploads versioned archives and checks GitHub's digests before switching the two catalog filenames. during the switch a client can briefly receive mismatched metadata. it rejects the update and keeps its installed engine. tap **Update** again after publication. earlier archives remain available for downloads already in progress.

if an upload fails before the switch, identical versioned assets can be reused on retry. an existing filename with different bytes stops the run. the publisher attempts to restore the old names on a failed rename. if interrupted mid-switch, inspect the release assets before retrying. keep the matching signed pair together. after a new catalog has been served, publish a higher sequence to correct it. clients reject older sequences.

## local checks

use Bun 1.4.2, Node.js 22+, Python 3.11 and JDK 21. set `ANDROID` to the compatible Android source checkout for Java verification. neither the tests nor the archive verifier execute provider code.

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

the preview command uses an ephemeral signing key. official clients reject that signature. A device test should cover first launch, standalone use of each engine, both together, offline restart, failed startup recovery and removal. see [catalog format](../README-catalog.md) and [Python runtime](../extera-bootstrap/README.md).

## local android previews

the preview workflow accepts a draft prerelease with exactly two validated engine archives. use the local host fingerprint, prerelease version and independent SHA-256 values from the build. the first job checks the draft and reports its digests. after the environment review, the signing job downloads both assets again and compares the exact bytes, filenames and host binding. publication checks all four uploaded digests. the workflow never accepts a replacement key from the draft.
