# Rust tooling

Run `cargo run --locked -- --help` from the engine checkout. The package and lockfile are at the repository root. The CLI lives in [tools/src](../tools/src/) and calls the Java helpers in [tools/java](../tools/java/) and [bridge](../bridge/) for Android interoperability. The scanner and its JNI crate retain their independent Cargo manifests, lockfiles and Android linker configuration.

The Rust sources are grouped under [packaging](../tools/src/packaging/) for archive and APK tooling, [prepare_host](../tools/src/prepare_host/) for Android host preparation, and [publishing](../tools/src/publishing/) for catalogs, releases and mirrors. The CLI entry point stays at `tools/src/main.rs`.

## Android callers

`apk.yml` checks out engine `main`, without a `ref:` pin. In the sparse checkout in `apk.yml`, add `/Cargo.toml`, `/Cargo.lock` and `/tools/src/`. Remove `/exteragram/lib/`. Keep the existing bridge, scanner host, manifests, selected overlays and inugram JSON inputs.

Run from the Android checkout unless the row specifies another directory. Cargo preserves the caller's working directory for APK and pack paths.

| Retired entrypoint or call site | Replacement |
| --- | --- |
| `bridge/trust.mjs` in `apk.yml` and `build_apk.rs` | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge trust` |
| `bridge/check_inugram_boundary.py` in both callers | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-boundary` |
| `bridge/check_host_apk.py` in `apk.yml` from `worktree/` | `cargo run --locked --manifest-path ../engine/Cargo.toml -- bridge check-host-apk TMessagesProj_App/build/outputs/apk/release/app.apk` |
| `bridge/check_host_apk.py` in both `build_apk.rs` checks | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-host-apk "$APK"` with optional `--extera "$PACK" --sdk "$ANDROID_HOME"` |
| `bridge/check-plugin-syntax.mjs` in `package.json` and the Android docs | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge check-plugin-syntax` |
| `bridge/prepare-host.ts` or the Android CI preparation command | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge prepare-host --apply --fetch` |
| Local staging helper in `build_apk.rs` | `cargo run --locked --manifest-path engine/Cargo.toml -- bridge prepare-host --stage out/b` |
| `bridge/test_check_host_apk.py`, `bridge/test_inugram_boundary.py` | `cargo test --locked --manifest-path engine/Cargo.toml` with the full engine checkout |

Update the APK verification references in Android's `docs/README.md` and `AGENTS.md` too. The `typecheck-plugins` task can keep invoking `check-plugin-syntax`. The Rust syntax command still uses Node's parser. The two preparation replacements are optional for callers already using the Android Rust implementation. Local preflight takes no flags or `--provider`. Only use the write and fetch flags in a disposable Actions checkout.

## Engine commands

Use `cargo run --locked --` before each subcommand from here. `--features python` goes before the separator for the two SDK checks. The optional feature uses CPython to compile and inspect Python sources and to exercise the actual importer and loader in tests.

| Retired files | Rust subcommands |
| --- | --- |
| `assemble.py`, `pack_inugram_engine.py`, `pack_extera_engine.py` | `assemble`, `pack-inugram`, `pack-extera` |
| `check_pair.py`, `verify_artifacts.py` | `check-pair`, `verify-artifacts` |
| `engine-catalog.mjs`, `extend_catalog.mjs` | `catalog digest`, `catalog sign`, `catalog verify`, `extend-catalog` |
| `release.mjs`, `update_release.mjs`, `review_preview.py` | `validate-target`, `release`, `update-release`, `review-preview` |
| `telegram_mirror.mjs` | `telegram-mirror` |
| `scanner/android/build-android.ps1`, `scanner/android/publish.mjs` | `scanner build`, `scanner publish` and workflow validation via `scanner check-version` |
| `exteragram/apply.ts`, `exteragram/lib/overlay.ts`, `exteragram/lib/xml.ts`, `exteragram/tests/verify.ts` | `extera apply`, `extera verify`, `bridge prepare-host` |
| `exteragram/build.ts`, `exteragram/overlay/engine/build_runtime.py` | `extera build`, `extera build-runtime` |
| `exteragram/dev.py`, `exteragram/sdk.ts` | `extera dev`, `extera pack-sdk` |
| `exteragram/sdk/check.py`, `exteragram/sdk/upstream.py` | `extera check-sdk`, `extera check-upstream` |

The standalone overlay stores a transaction under `exteragram/var/standalone/`. Revert a legacy standalone installation with its original tool before upgrading. The new command checks all transaction hashes and refuses to overwrite later edits. It restores the pre-apply files, including generated provider files.

## Test migration

Use `cargo test --locked --all-features` with CPython 3.11 and JDK 21. Rust tests group related malformed inputs and failure cases together. The following suites moved into the CLI crate alongside the two bridge suites above.

| Location | Retired test files |
| --- | --- |
| Root | `test_assemble.py`, `test_pack_extera_engine.py`, `test_pack_inugram_engine.py`, `test_review_preview.py`, `engine-catalog.test.mjs`, `release.test.mjs`, `telegram_mirror.test.mjs`, `update_release.test.mjs` |
| `extera-bootstrap/` | `test_pack_assets.py` |
| `exteragram/tests/` | `apply.test.ts`, `build.test.ts`, `sdk.test.ts`, `test_build_runtime.py`, `test_dev.py`, `test_dex_loader.py`, `test_hook_bridge.py`, `test_sdk.py` |

Run `cargo test --locked --manifest-path scanner/Cargo.toml` separately. The scanner workflow still checks the exported JNI symbol and load segment alignment of each Android library.
