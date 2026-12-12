# Python SDK for entinyGram

The Python provider builds directly from [src](src/). Plugin entry points use [BasePlugin](src/base_plugin.py). The SDK also includes the [hook helpers](src/hook_utils.py), [client helpers](src/client_utils.py), [settings](src/plugin_settings.py) and [Elyx adapter](src/elyxcore/_plugin_engine.py).

Run `python3.11 -B check.py` in this directory. The check compiles the sources without importing them and checks the required modules and the two version declarations in [_sdk_version.py](src/_sdk_version.py). Use `--provider ../engine` after preparing the provider to also compare its Java API version.

The [engine build](../../.github/workflows/engines.yml) compiles the SDK for Chaquopy with Python 3.11. The packager checks the required modules inside `assets/chaquopy/app.imy` before signing. The signed engine catalog binds the download to the Android build and CPU architecture. Use **Update** in the app to install a new version.

## Origin

These modules are an independent port for entinyGram, based on the [exteraGram plugin API](https://github.com/exteraSquad/exteraGram/tree/main/plugins-pysdk). The starting sources came from [exteraless](https://github.com/exteraless/exteraless/tree/996db78c7bba8c6fc4e33d85ede9db21141aa12a) with the entinyGram adapter applied. They are maintained here directly. See the [license](../LICENSE) and [provider dependencies](../manifest/sources.json).
