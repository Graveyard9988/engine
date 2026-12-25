# android scanner bridge

the [host preparation command](../../bridge/README.md) copies this module to `src/plugin-guard` in a disposable Android build checkout. only the loader and isolated service ship in the APK. the [analyzer](../) downloads separately. [scanner.properties](scanner.properties) pins the ruleset version and SHA-256 for each ABI.

opening Plugins checks the signed scanner index and installs a newer version in the background. the index carries its own kind, so an engine catalog signed with the same key is not accepted. the app only moves to a higher version and verifies the saved index again on every start. without a valid index it uses the pinned version.

scanning is on by default. the first manual install downloads the scanner if needed. a missing module or invalid report prevents installation. turning off scanning removes the module after a ten-second confirmation. turning it on downloads the module again. manual installs then show a separate warning and keep permission review. developer installs still require a scanner.

the app passes a verified read-only file descriptor to the isolated worker. the worker copies the module into a sealed memory file and loads it with `android_dlopen_ext`. approvals stay bound to the original plugin bytes. removing the module leaves installed plugins intact.
