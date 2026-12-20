# python sdk for entinyGram

the Python provider builds directly from [src](src/). plugin entry points use [BasePlugin](src/base_plugin.py). the SDK also includes the [hook helpers](src/hook_utils.py), [client helpers](src/client_utils.py), [settings](src/plugin_settings.py) and [Elyx adapter](src/elyxcore/_plugin_engine.py).

run `cargo run --locked --manifest-path ../../Cargo.toml --features python -- extera check-sdk` in this directory. the check compiles the sources without importing them and checks the required modules and the two version declarations in [_sdk_version.py](src/_sdk_version.py). use `--provider ../engine` after preparing the provider to also compare its Java API version.

the [engine build](../../.github/workflows/engines.yml) compiles the SDK for Chaquopy with Python 3.11. the packager checks the required modules inside `assets/chaquopy/app.imy` before signing. the signed engine catalog binds the download to the Android build and CPU architecture. use **Update** in the app to install a new version.

## compatibility

the build checks 274 public names across 12 modules against the [exteraGram 1.4.6.5 source](https://github.com/exteraSquad/exteraGram/tree/b4d852f48f2734a0bee1a74a0939be621612262a/plugins-pysdk). run `cargo run --locked --manifest-path ../../Cargo.toml --features python -- extera check-upstream /path/to/exteraGram/plugins-pysdk/src` to compare the snapshot with that checkout. the check covers declarations and re-exports. device tests still need to exercise method signatures, callbacks and Java class loading.

the [upstream binaries](https://github.com/exteraSquad/plugins-pysdk-builds) depend on exteraGram’s Android classes. this provider keeps the adapter for entinyGram and ships it inside the signed engine. generated proxies must use the provider class loader so they can resolve both app and provider interfaces.

## pill stack

In an entinyGram plugin, register a pill in `on_plugin_load`. Users can enable it under hidden pills in Pill Stack.
Keep the same id across releases to preserve their selection.

```python
def on_plugin_load(self):
    self.count = 0
    self.pill = self.register_pill(
        "counter", title="Counter", text="0", icon="🔢", color="BLUE",
        on_click=self.increment, on_long_click=self.reset,
    )

def increment(self):
    self.count += 1
    self.pill.update(text=str(self.count))

def reset(self):
    self.count = 0
    self.pill.update(text="0")
```

Use 1–64 ASCII letters, digits, dots, underscores or hyphens for the id. Pass only the fields that change to
`update` (`title`, `text`, `icon`, `color`). Icons accept emoji, supported resource names like `pillstack_code`
or `emoji:<document id>`. Colors accept a palette name or `#RRGGBB`. Both callbacks take no arguments.
`self.pill.dispose()` removes the pill early. Unloading the plugin removes it automatically.

## origin

these modules are an independent port for entinyGram, based on the [exteraGram plugin API](https://github.com/exteraSquad/exteraGram/tree/main/plugins-pysdk). the starting sources came from [exteraless](https://github.com/exteraless/exteraless/tree/996db78c7bba8c6fc4e33d85ede9db21141aa12a) with the entinyGram adapter applied. they are maintained here directly. see the [license](../LICENSE) and [provider dependencies](../manifest/sources.json).

## Offline metadata check

With Python 3.11 and `packaging` installed, run the following from `exteragram/sdk`.

```sh
python check_plugin.py example.plugin another.py
```

The checker reads plain Python source without executing it, installing packages or creating a cache beside the input. It prints one JSON record per file and exits with status 1 if any check fails. It reports literal metadata, declared permissions, dependency syntax and import roots. It does not evaluate Android markers, verify plugin safety or test runtime hooks. Elyx archives are outside the scope of this command.

Plain plugins declare literal `__id__` and `__name__` values at module level and normally define a subclass of `BasePlugin` from `base_plugin`. The loader calls `on_plugin_load` when implemented. For dependencies prefer a list such as `__requirements__ = ["demo[one,two]>=1,<3", "other"]` to avoid ambiguous separators. The provider also accepts legacy comma-separated strings.

For offline tests install `packaging` and `PyYAML`, then run `python -m unittest discover -s tests`.

## Shared dependency resolution

The Android loader checks markers before combining constraints for each normalized package name. It installs compatible pure-Python wheels from PyPI. Active direct URL requirements are unsupported and fail before any package is installed. The offline checker validates syntax only, so a valid URL requirement can still fail at load time.

For new installs, version ranges and wildcard pins skip yanked wheels. An exact pin can still select a yanked wheel if no matching non-yanked file is available. If a shared installation directory disappears, the loader requests the recorded version to preserve other plugins' constraints. Removing one plugin keeps packages still owned by another.
