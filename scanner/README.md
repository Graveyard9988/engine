# entinyGram plugin scanner

version 1.1 scans Python and JavaScript offline. the Android host runs the scanner in an isolated process. each build pins the ruleset version and the SHA-256 of each ABI in `src/plugin-guard/scanner.properties` in entinyGram/android.

## verify

run `cargo test --locked` from this directory. to include the three large real-world samples, set `ENTINY_SCANNER_SAMPLES` to a directory containing `sticker_pack_manager.plugin` (3.3), `more_music.plugin` (1.1.2) and `subtitles_plus.plugin` (1.0.0). samples are read as data only.

## build and publish

run `android/build-android.ps1` with NDK r29 and cargo-ndk. it emits Android API 26 libraries under `modules/<abi>/<sha256>.so`. keep previous digests available for older clients. verify ELF alignment, the JNI export and scan results before updating the Android pins.

publish a verified package with `node android/publish.mjs arm64-v8a <sha256>` and the mirror bot token in `ENGINE_MIRROR_BOT_TOKEN`. the client locates the document by its caption and verifies its bytes. GitHub serves the same immutable path under `modules/` as a fallback. no plugin code or scan results leave the device during scanning.
