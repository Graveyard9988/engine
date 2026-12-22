# engine catalog

the Android app pins the release public key. each release contains a signed catalog and two engine archives. the catalog records the build each pack was made from, with the version, ABI, API range, size and SHA-256 of each archive. structural validation and Android runtime tests are separate checks.

Run these commands from the engine repository root with stable Rust. The Android Java verifier independently checks the detached DER signature.

## wire format v1

`catalog.json` contains UTF-8 JSON, at most 65,536 bytes. `catalog.sig` is standard
base64 of an ASN.1 DER ECDSA P-256 signature over the **exact JSON bytes** using
SHA-256, with an optional final LF. do not parse/reserialize bytes before signature
verification. the signer writes one final LF and signs it too.

Android verification: trusted X.509/SPKI public key + `Signature.getInstance("SHA256withECDSA")`.
signer private key: PKCS#8 PEM. verify with a key provisioned separately in the host,
never one fetched from the same release. the test fixture public key must never be
used as production trust. key rotation/revocation is not implemented in this prototype.

required exact schema (unknown fields and duplicate JSON keys are rejected):

```json
{
  "schema": 1,
  "sequence": 7,
  "generatedAt": 1797033540,
  "expiresAt": 1797120000,
  "engines": [{
    "id": "extera",
    "version": "0.1.0-test",
    "hostBuild": "test-host-0123456789abcdef",
    "hostApi": 1,
    "abi": "arm64-v8a",
    "minAndroidApi": 24,
    "maxAndroidApi": 37,
    "releaseTag": "test-20261212",
    "asset": "test-only.egengine",
    "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
    "size": 52
  }]
}
```

the illustrative digest/size above are not for a real engine. see fixtures-catalog
for an internally consistent, signed **non-executable test fixture**.

- IDs are restricted to `extera` and `inugram`. ABIs to `arm64-v8a` and `x86_64`.
- `hostBuild` is an exact opaque build fingerprint, **not a semver range**. it names
  the build a pack was made from and its release tag. the Android client does not
  compare it with its own build; `catalog verify --host-build` still does.
- `hostApi`, process ABI and Android API interval must match. the ABI is the running
  process ABI, not merely the first CPU ABI the device advertises.
- artifact maximum is 134,217,728 bytes (128 MiB). catalog maximum is 64 entries.
- one catalog entry per `(id, hostBuild, hostApi, abi)` is allowed. the Android client
  also rejects a catalog where two entries for one engine match its `hostApi`, ABI
  and API level.
- all numeric fields are safe JSON integers. timestamp values are Unix seconds.
- A catalog from more than five minutes in the future, expired catalog, or a
  sequence below the caller's persisted floor is rejected for new installs.
- publish a new monotonic sequence for every changed catalog. the verifier does not
  persist the floor: the host must persist it securely after accepting a catalog.
  rollback to a previously accepted working installed engine is a separate explicit
  recovery path, not permission to install an arbitrary old catalog.
- release tag and artifact name are safe single-segment tokens. no catalog URL,
  repository, class name or arbitrary entrypoint is accepted.
- `artifactUrl()` derives only `https://github.com/entinyGram/engine/releases/download/<tag>/<asset>`.
  Android additionally checks the exact tag and basename for the entry's `hostBuild`, engine and version.

## commands

run these commands from the repository root.

```sh
cargo test --locked signed_fixture
cargo run --locked -- catalog digest /path/to/engine.egengine
cargo run --locked -- catalog sign --input catalog.unsigned.json --private-key /secure/location/release.pk8.pem --out-dir dist
cargo run --locked -- catalog verify --catalog dist/catalog.json --signature dist/catalog.sig --public-key /trusted/location/release.spki.pem --engine extera --host-build EXACT_BUILD --host-api 1 --abi arm64-v8a --android-api 37 --min-sequence 7 --package /path/to/engine.egengine
```

signing refuses to overwrite catalog/signature outputs and does not copy the key.
keep signing keys out of repositories, artifacts, untrusted PR jobs and this folder.
use a protected signing/promotion step after package validation and host compatibility
checks. the tool does not automatically sign arbitrary latest upstream code.

deterministic fixture verification (fixed test clock, never use `--now` to bypass
expiry in production).

```sh
cargo run --locked -- catalog verify --catalog fixtures-catalog/catalog.json --signature fixtures-catalog/catalog.sig --public-key fixtures-catalog/trusted-test-public-key.spki.txt --engine extera --host-build test-host-0123456789abcdef --host-api 1 --abi arm64-v8a --android-api 37 --min-sequence 7 --package fixtures-catalog/test-only.egengine --now 1797033600
```

## integration boundary

runtime files must be copied into a verified private staging directory, checked by
inventory/DEX/ELF validators, then atomically activated. hashing a path and later loading
the same writable path is not an installation protocol. the Android host must prevent
that time-of-check/time-of-use race and satisfy read-only DEX/native requirements.
do not use this tool's `executable:false` success result to claim a runtime boot test.
the fixture artifact is plain text on purpose and must fail a real ZIP/runtime validator.
