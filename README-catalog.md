# Engine catalog

The Android app pins the release public key. Each release contains a signed catalog and two engine archives. The catalog links a precise host fingerprint to the version, ABI, API range, size and SHA-256 of each archive. Structural validation and Android runtime tests are separate checks.

The tools require Node.js 22+. The independent signature test also uses OpenSSL when available.

## Wire format v1

`catalog.json` contains UTF-8 JSON, at most 65,536 bytes. `catalog.sig` is standard
base64 of an ASN.1 DER ECDSA P-256 signature over the **exact JSON bytes** using
SHA-256, with an optional final LF. Do not parse/reserialize bytes before signature
verification. The signer writes one final LF and signs it too.

Android verification: trusted X.509/SPKI public key + `Signature.getInstance("SHA256withECDSA")`.
Signer private key: PKCS#8 PEM. Verify with a key provisioned separately in the host,
never one fetched from the same release. The test fixture public key must never be
used as production trust. Key rotation/revocation is not implemented in this prototype.

Required exact schema (unknown fields and duplicate JSON keys are rejected):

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

The illustrative digest/size above are not for a real engine. See fixtures-catalog
for an internally consistent, signed **non-executable test fixture**.

- IDs are restricted to `extera` and `inugram`. ABIs to `arm64-v8a` and `x86_64`.
- `hostBuild` is an exact opaque build fingerprint, **not a semver range**. The host
  must generate/provision its own fingerprint from actual host ABI/build inputs;
  a Git commit alone is insufficient when uncommitted code changes the interface.
- `hostApi`, process ABI and Android API interval must match. The ABI is the running
  process ABI, not merely the first CPU ABI the device advertises.
- Artifact maximum is 134,217,728 bytes (128 MiB). Catalog maximum is 64 entries.
- One catalog entry per `(id, hostBuild, hostApi, abi)` is allowed.
- All numeric fields are safe JSON integers. timestamp values are Unix seconds.
- A catalog from more than five minutes in the future, expired catalog, or a
  sequence below the caller's persisted floor is rejected for new installs.
- Publish a new monotonic sequence for every changed catalog. The verifier does not
  persist the floor: the host must persist it securely after accepting a catalog.
  Rollback to a previously accepted working installed engine is a separate explicit
  recovery path, not permission to install an arbitrary old catalog.
- Release tag and artifact name are safe single-segment tokens. No catalog URL,
  repository, class name or arbitrary entrypoint is accepted.
- `artifactUrl()` derives only `https://github.com/entinyGram/engine/releases/download/<tag>/<asset>`.
  Android additionally checks the exact tag and basename for the selected host, engine and version.

## Commands

Run these commands from the repository root.

```sh
node --test engine-catalog.test.mjs
node engine-catalog.mjs digest /path/to/engine.egengine
node engine-catalog.mjs sign --input catalog.unsigned.json --private-key /secure/location/release.pk8.pem --out-dir dist
node engine-catalog.mjs verify --catalog dist/catalog.json --signature dist/catalog.sig --public-key /trusted/location/release.spki.pem --engine extera --host-build EXACT_BUILD --host-api 1 --abi arm64-v8a --android-api 37 --min-sequence 7 --package /path/to/engine.egengine
```

Signing refuses to overwrite catalog/signature outputs and does not copy the key.
Keep signing keys out of repositories, artifacts, untrusted PR jobs and this folder.
Use a protected signing/promotion step after package validation and host compatibility
checks. The tool does not automatically sign arbitrary latest upstream code.

Deterministic fixture verification (fixed test clock, never use `--now` to bypass
expiry in production).

```sh
node engine-catalog.mjs verify --catalog fixtures-catalog/catalog.json --signature fixtures-catalog/catalog.sig --public-key fixtures-catalog/trusted-test-public-key.spki.txt --engine extera --host-build test-host-0123456789abcdef --host-api 1 --abi arm64-v8a --android-api 37 --min-sequence 7 --package fixtures-catalog/test-only.egengine --now 1797033600
```

## Integration boundary

Runtime files must be copied into a verified private staging directory, checked by
inventory/DEX/ELF validators, then atomically activated. Hashing a path and later loading
the same writable path is not an installation protocol. The Android host must prevent
that time-of-check/time-of-use race and satisfy read-only DEX/native requirements.
Do not use this tool's `executable:false` success result to claim a runtime boot test.
The fixture artifact is plain text on purpose and must fail a real ZIP/runtime validator.
