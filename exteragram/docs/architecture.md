# архітектура

## SDK

Модулі з `sdk/src/` збираються разом із Python-рушієм. `cargo run --locked --manifest-path ../Cargo.toml --features python -- extera check-sdk --provider engine` перевіряє обов’язкові модулі й версію API після підготовки файлів. Для оновлення скористайся кнопкою «Оновити» у списку рушіїв. Застосунок перевіряє підпис каталогу й хеш архіву.

## потік

```text
manifest/ + overlay/ + pinned upstream (var/cache)
  └─ extera apply: preflight усіх змін → транзакція з бекапами (var/standalone)
       ├─ engine/          vendor exteraless + chaquopy runtime + overlay/engine
       ├─ src/, src/res/   наші kotlin-файли, drawables, рядки (merge за name)
       └─ worktree/        anchored-правки stock java і gradle
  └─ extera build: apply → cargo entiny generate-grants → gradle assemble → verify → revert
```

## модулі

```text
TMessagesProj (library): stock + src/fork
  InuHooks / stock hooks / PluginsActivity
    └─ PythonEngineBridge (reflection)
TMessagesProj_App (app): src/fork-app + engine/java + sdk/src + chaquopy
  PythonPluginUi / PythonMenuBridge / Python*Activity
    └─ app.exteraless.plugins.PluginsController
         └─ PythonPluginsEngine → extera_utils.plugin_loader → base_plugin / elyx_runtime
```

library не бачить app, тому `PythonEngineBridge.kt` лежить у `src/fork/helpers/plugins/` і ходить у рушій через reflection. екрани й адаптери лежать у `src/fork-app/`.

## частини

| частина | де | роль |
| --- | --- | --- |
| bridge | `overlay/src/fork/helpers/plugins/PythonEngineBridge.kt` | вхід з library: install, intent/file hooks, меню, rpc/send/updates, db gate. винятки йдуть у `FileLog`, назовні повертається `false` або `null` |
| hooks | `manifest/edits-stock.json`, `edits-fork.json` | точки виклику bridge у stock і fork, див. [hooks](hooks.md) |
| gate | `InuConfig.PYTHON_PLUGINS`, за замовчуванням off | `PluginsController.isEngineEnabled()` вимагає і gate, і внутрішній стан exteraless |
| vendor | `manifest/vendor.json` → `engine/` | 123 шляхи з exteraless і 4 з chaquopy fork, pinned commit, плюс 40 точкових `vendor_edits` |
| overlay | `overlay/`, `manifest/overlay.json` | 31 файл і 10 resource-merge. `overlay/engine/*` перекриває vendor |
| ui | `overlay/src/fork-app/` | python-екрани на `SettingsPageActivity`/`UItem`. це ще окремі екрани, а не наш `PluginRow`/`PluginInstallSheet` |
| runtime | `overlay/engine/engine.gradle`, `extera build-runtime` | збирає `chaquopy.so` і `libchaquopy_java.so` з fork-джерел і підміняє їх у chaquopy assets/jni |

## runtime

| що | значення |
| --- | --- |
| chaquopy gradle plugin | 16.1.0 |
| python | 3.11, як upstream exteraless. build python теж має бути 3.11: `extera build` шукає `py -3.11`, `python3.11`, поточний python, або бере `CHAQUOPY_BUILD_PYTHON` |
| cython у venv збірки | 3.0.11 |
| abi | `arm64-v8a`, `x86_64` (`ABI_FILTERS`) |
| java deps | Aliuhook 1.1.4, mvel2 2.5.2, dexmaker 2.28.6, hiddenapibypass 6.1, fragment 1.8.5 |
| pip | setuptools, PyYAML, beautifulsoup4, debugpy, lxml, packaging, pillow, requests. **не pinned** |

`engine.gradle` додає `engine/java` і `sdk/src` як source dirs, виключає legacy-пакети з `src/main/java`, бере target python через `Common.PYTHON_VERSIONS`, реєструє `buildEntinyPythonRuntime<abi>` і в `doLast` підміняє бібліотеки.

## tooling

| файл | роль |
| --- | --- |
| `tools/src/prepare_host/mod.rs`, `tools/src/prepare_host/overlay.rs` | ядро: manifest, vendor через `git ls-tree`/`cat-file`, anchored-правки, транзакції, revert, status, map |
| `tools/src/prepare_host/xml.rs` | розбір `<resources>` з точними байтовими межами записів для merge і revert рядків |
| `extera apply`, `extera build`, `extera pack-sdk` | команди Rust CLI |
| `cargo test --locked --all-features` | тести Rust, CPython 3.11 та Java з кореня engine |
| `extera verify` | справжній manifest на ізольованих копіях `HEAD` і поточного checkout: apply, повтор, revert має дати точні байти до apply, конфлікт. `--pinned` бере `host` з manifest і працює за можливістю: `stock_commit` лежить у stgit-стеку, який переписується |


## правила, що тримають накладку цілою

- **без symlink.** `extera apply` відмовляє, якщо джерело в `overlay/` або будь-який його батько є link. `engine/` — звичайні файли. gradle бачить їх через `file('../../engine/exteragram/engine')`
- **все або нічого.** повний preflight перед першим записом. помилка під час запису відкочує транзакцію. бекап лягає в `var/standalone/backups/`
- **ідемпотентність.** повторний apply пропускає вже застосоване. якщо в одному файлі є і `before`, і `after`, apply зупиняється
- **revert.** Команда звіряє хеші змінених файлів із записом транзакції та відновлює попередні байти. Якщо файл змінився після застосування накладки, команда зупиняється до запису.
- **чужі зміни.** невідомий вміст цілі є помилкою, а не перезаписом. дозволені старі версії перелічені в `previous_sha256` і `known_drafts`
