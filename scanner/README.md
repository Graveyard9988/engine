# entinyGram plugin scanner

version 1.2 scans Python and JavaScript offline. the [android host](host/) runs the scanner in an isolated process. each build pins the ruleset version and the SHA-256 of each ABI in [scanner.properties](host/scanner.properties).

## verify

run `cargo test --locked` from this directory. to include the three large real-world samples, set `ENTINY_SCANNER_SAMPLES` to a directory containing `sticker_pack_manager.plugin` (3.3), `more_music.plugin` (1.1.2) and `subtitles_plus.plugin` (1.0.0). samples are read as data only.

## build and publish

run [build plugin scanner](../.github/workflows/scanner.yml) from main with the version in both Cargo manifests. select publish for a stable release. it also signs `index.txt` with the engine key and offers the version to installed apps through the `scanner-index` release and Telegram. raise `HOST_API` in `ScannerModule.java` and `hostApi` in the sign command together when a report stops being readable by released apps. to change the version built into new apps, verify the assets against SHA256SUMS before updating the host pins and the matching modules below.

run `cargo run --locked --manifest-path ../Cargo.toml -- scanner build` from this directory with NDK r29 and cargo-ndk. it emits Android API 26 libraries under `modules/<abi>/<sha256>.so`. keep previous digests available for older clients. verify ELF alignment, the JNI export and scan results before updating the Android pins.

publish a verified package with `cargo run --locked --manifest-path ../Cargo.toml -- scanner publish arm64-v8a <sha256>` and the mirror bot token in `ENGINE_MIRROR_BOT_TOKEN`. the client locates the document by its caption and verifies its bytes. GitHub serves the same immutable path under `modules/` as a fallback. no plugin code or scan results leave the device during scanning.
