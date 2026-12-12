# inugram plugin SDK

Build one JavaScript file with the [CLI](cli/README.md). The [type definitions](types/) describe the runtime API. Start with the [authoring guide](docs/getting-started.md) or browse the [plugin documentation](docs/README.md).

## Develop the SDK

Run these commands from this directory with Bun 1.4.2 and Node.js 22 or later.

```sh
bun install --frozen-lockfile --ignore-scripts
bun run typecheck
bun run build
node cli/dist/inu.js --help
```

The generated CLI, templates and declarations go into `cli/dist/`. The SDK includes the Telegram types and method vocabulary so plugin authors can use it without an Android checkout.

## Refresh the Android contract

Place this repository at `engine/` in a prepared [entinyGram Android](https://github.com/entinyGram/android) checkout. Run `cargo entiny generate-tl` and `cargo entiny generate-grants` from the Android root. Review changes to `types/android.tl.d.ts`, `types/tl-names.txt` and the generated Android sources together. Edit permissions in [types/grants.json](types/grants.json).

Adapted from [inugram](https://github.com/teidesu/inugram). The [CLI license](cli/LICENSE) and [type definitions license](types/LICENSE) apply to their respective packages.
