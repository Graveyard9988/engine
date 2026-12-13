# @inugram/plugin-types

TypeScript typings for the [Inugram](https://github.com/teidesu/inugram) plugin API.
guides are in the [plugin docs](https://github.com/entinyGram/engine/tree/main/inugram/docs).

package versions follow app releases, keeping the types, TL layer, and grant catalogue in sync.

APIs tagged `@experimental` may change signatures or documented behavior, or be removed,
between releases. breaking changes will be called out in release notes; plugins using them
may need updates. see the [API stability policy](https://github.com/entinyGram/engine/blob/main/inugram/docs/README.md#api-stability) for the scope.

```bash
pnpm add -D @inugram/plugin-types
```

`tsconfig.json`:

```json
{
  "extends": "@inugram/plugin-types/tsconfig.json",
  "include": ["src"]
}
```

this adds types for all engine globals, including `inu`, `console`, `atob`, and `performance`.
no imports are needed.

for JavaScript plugins, extend `@inugram/plugin-types/tsconfig.js.json`. it enables `checkJs`
with fewer annotation requirements while still checking for unknown API members.

## what's inside

| | |
| --- | --- |
| `common.d.ts` | the contract: `inu.*`, lifecycle, grants, limits |
| `dom.d.ts` | web API-shaped globals: `console`, timers, URLs, blobs, and `fetch` |
| `canvas.d.ts` | `inu.canvas`, the rasterizer |
| `sqlite.d.ts` | `inu.sqlite`, the plugin's own database |
| `android.d.ts`, `android.jvm.d.ts`, `android.xposed.d.ts`, `android.notification-center.d.ts` | the unsafe android-specific surfaces |
| `android.tl.d.ts` | every TL class and method, generated from the app's own sources |
| `grants.json` | the grant catalogue: what each permission accepts, and what it is called |
| `tl-names.txt` | the rpc method and update vocabularies `inu check` validates scopes against |

these declarations define the API contract. any mismatch with the app is a bug in one of them.

## license

this repo is licensed under the MIT license
