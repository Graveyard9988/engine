<p align="center">
  <img src="assets/banner.svg" width="100%" alt="entinyGram engine" />
</p>

<p align="center">
  <a href="docs/">docs</a> · <a href="https://github.com/entinyGram/engine/releases">releases</a> · <a href="https://github.com/entinyGram/android">android</a>
</p>

# engine

two optional plugin engines for entinyGram. install either one, or both, from **Settings → Plugins** on arm64 devices running Android 8 through API 37. downloads are public.

| engine | write plugins | try them on a device |
| --- | --- | --- |
| inugram | [JavaScript and TypeScript](inugram/docs/README.md) | [inu cli](inugram/cli/) |
| exteraGram | [Python 3.11](exteragram/sdk/) | [developer mode](docs/development.md) |

## updates

open **Plugins** to check for updates. **Update** appears beside an installed engine when the signed catalog offers a new package. confirm the download and restart if prompted. removing an engine keeps your plugins and their settings.

the app verifies the catalog signature, Android build, architecture and package digest. [how releases work](docs/build.md)

## Plugin scanner

The [scanner](scanner/) runs locally in an isolated Android process. The app downloads the matching module on demand and checks its SHA-256 against the digest in the APK.

## Telegram mirror

**Settings → Plugins → Telegram mirror** is on by default. Downloads use the current Telegram account first and fall back to GitHub. Turn it off to use GitHub only. The app checks the same signed catalog and package hashes on both paths.

Grant the bot permission to post in @entinyGramStorage and set `ENGINE_MIRROR_BOT_TOKEN` in the engine repository's `engine-signing` environment. Without that secret, releases skip the mirror with a warning. Both release and signed preview workflows upload the two documents first, then post their message IDs with the original catalog and signature. Keep the index and its documents together.
