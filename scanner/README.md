# entinyGram plugin scanner

Version 1.1 scans Python and JavaScript offline. The Android host runs the scanner in an isolated process. Each build pins the ruleset version and the SHA-256 of each ABI in `src/plugin-guard/scanner.properties` in entinyGram/android.

## Verify

Run `cargo test --locked` from this directory. To include the three large real-world samples, set `ENTINY_SCANNER_SAMPLES` to a directory containing `sticker_pack_manager.plugin` (3.3), `more_music.plugin` (1.1.2) and `subtitles_plus.plugin` (1.0.0). Samples are read as data only.

## Build and publish

Run `android/build-android.ps1` with NDK r29 and cargo-ndk. It emits Android API 26 libraries under `modules/<abi>/<sha256>.so`. Keep previous digests available for older clients. Verify ELF alignment, the JNI export and scan results before updating the Android pins.

Publish a verified package with `node android/publish.mjs arm64-v8a <sha256>` and the mirror bot token in `ENGINE_MIRROR_BOT_TOKEN`. The client locates the document by its caption and verifies its bytes. GitHub serves the same immutable path under `modules/` as a fallback. No plugin code or scan results leave the device during scanning.
