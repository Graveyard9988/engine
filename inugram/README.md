# inugram plugin SDK

build one JavaScript file with the [CLI](cli/README.md). the [type definitions](types/) describe the runtime API. start with the [authoring guide](docs/getting-started.md) or browse the [plugin documentation](docs/README.md).

## develop the SDK

run these commands from this directory with Bun 1.4.2 and Node.js 22 or later.

```sh
bun install --frozen-lockfile --ignore-scripts
bun run typecheck
bun run build
node cli/dist/inu.js --help
```

the generated CLI, templates and declarations go into `cli/dist/`. the SDK includes the Telegram types and method vocabulary so plugin authors can use it without an Android checkout.

## refresh the Android contract

place this repository at `engine/` in a prepared [entinyGram Android](https://github.com/entinyGram/android) checkout. run `cargo entiny generate-tl` and `cargo entiny generate-grants` from the Android root. review changes to `types/android.tl.d.ts`, `types/tl-names.txt` and the generated Android sources together. edit permissions in [types/grants.json](types/grants.json).

adapted from [inugram](https://github.com/teidesu/inugram). the [CLI license](cli/LICENSE) and [type definitions license](types/LICENSE) apply to their respective packages.
