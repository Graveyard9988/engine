# testing plugins over adb

install the engine in **Settings → Plugins**. enable **Developer mode** at the bottom of that page and read the warning. the switch applies to both engines and stays on after a restart. turn it off when you finish. any authorized adb client can send plugins while it is on.

## python

open entinyGram, then run these commands from the repository root. replace SERIAL with the device from `adb devices`.

```sh
cargo run --locked -- extera dev -s SERIAL ping
cargo run --locked -- extera dev -s SERIAL list
cargo run --locked -- extera dev -s SERIAL install example.plugin
cargo run --locked -- extera dev -s SERIAL reload example
```

use the id returned by `list` for `enable`, `disable`, `reload` and `remove`. check both `enabled` and `running` after installation. a load error can leave an enabled plugin stopped.

`install` uses the engine scanner. if it needs a decision, run `review example.plugin` and inspect the prompt on the phone. a review request only opens the dialog. install dependencies first and confirm that each one runs before installing its dependents.

## javascript

use the [inugram cli](../inugram/cli/). existing broadcasts default to JavaScript. Python commands specify `--es engine extera` on the same `desu.inugram.plugins.DEV` action. both paths require Android’s DUMP permission and an enabled developer switch.
