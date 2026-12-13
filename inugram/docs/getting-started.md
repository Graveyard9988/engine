# getting started

A plugin is one `.inu.js` file - plain JS + userscript-style metadata header.
you *can* write it by hand, but we highly recommend using `@inugram/cli`, which does all the tedious parts for you.

## create a project

```bash
pnpm dlx @inugram/cli init my-plugins
cd my-plugins
pnpm install
```

this scaffolds a project in `./my-plugins` with a starter plugin and a basic config.

## configure plugins

```ts
// inu.config.ts
import { defineConfig } from '@inugram/cli'

export default defineConfig({
  outDir: 'dist',
  plugins: {
    dog: {
      entry: 'src/dog/index.ts',
      manifest: {
        // the only required field
        name: 'Dog',
        // unique identifier of the plugin, used to preserve state and data across plugin updates
        // it is compared as-is and can be almost anything, but we recommend using reverse domain notation
        // !! avoid changing this once you publish, this identifies the plugin across updates
        id: 'com.github.you.dog',
        // author display name for the plugin list page, `@username` is shown as a Telegram username
        author: '@monk',
        // user-visible version of the plugin
        version: '1.0.0',
        // description of the plugin. either a string, or a lang->text mapping.
        // supports telegram markdown: **bold**, __italic__, [text](url), etc.
        description: { en: 'Shows a dog', ru: 'показывает СОБАКУ' },
        // icon for the plugin. can be one of:
        // - `inu://{name}`, where `{name}` is one of the pre-defined icons from `inu.icons.common`
        // - `tg://emoji?id={id}`, where `{id}` is a Telegram custom emoji ID
        // - `tg://addstickers?set={slug}`, where `{slug}` is a stickerset slug. The thumb of the set is used
        // - `tg://addstickers?set={slug}&idx={idx}`, where `{slug}` is a stickerset slug,
        //   and `{idx}` is the 0-based index of the sticker to use from the pack
        // - `tg://addstickers?set={slug}&id={id}`, where `{slug}` is a stickerset slug,
        //   and `{id}` is the sticker document ID
        icon: 'inu://mute',
        // list of grants the plugin requests
        grants: ['onUpdate(new_message)', 'account.read(peers)'],
      },
    },
  },
})
```

### the header

the CLI turns the manifest from the config into a userscript-style header, something like this:

```js
// ==InuPlugin==
// @name         Dog
// @id           com.github.you.dog
// @author       @you
// @version      1.0.0
// @description  Shows a dog
// @description:ru показывает собаку
// @icon         inu://mute
// @grant        onUpdate(new_message)
// @grant        account.read(peers)
// @plugin-api   1
// @platform     android
// ==/InuPlugin==
```

`@plugin-api` is currently `1`.

it is bumped only for major breaking changes to the API. pure additions
(new methods, options, events) don't bump it, so check that a newer api exists before using it.

apps are expected to only support the latest `@plugin-api`, i.e. plugins written for the old API **will not** work under the new versions.

note that `@experimental` APIs are not covered by this number, and may change at any time.

### build options

`esbuild` on a plugin or on the whole config lets you change esbuild options:

```ts
export default defineConfig({
  plugins: { /* ... */ },
  esbuild: (options, plugin) => {
    options.define = { DEBUG: 'false' }
  },
})
```

## developer mode

to simplify the development, Inugram has a "Developer mode", which enables
the use of the `inu dev` sub-command, which automatically pushes and reloads
the plugin on every save, allowing for fast iteration.

1. launch the app and turn on "Developer mode" in Settings > Plugins > ⋮.
2. run `inu dev [name]`
3. start building!

A few notes:

- the CLI currently talks to the app over `adb`. this means that your phone must have "USB debugging" enabled,
  and your computer must be connected to the phone over `adb`. to check see `adb devices`.
  - use `-s <serial>` to select a device when several are connected.
- the app must already be running. the CLI warns if plugins are disabled or in safe mode.
- A pushed plugin skips the permission sheet. users who install the built file see it.
- logs from the plugin are forwarded to your terminal (`--no-logs` to turn off)

## best practices

- avoid `minify: true`, as this makes it a lot harder for users to audit the plugin's code.
- prefer multiple small plugins doing one thing ,over one combined plugin doing many things with toggles
  in its settings. small plugins are easier to audit and manage for the end users, and can also be more performant as a result.
- use [routines](./routines.md) to reduce the number of JNI crossings. do not use it for CPU-heavy tasks,
  QuickJS is faster than our custom interpreter, its main point is reducing the number of JNI back and forth
  on hot paths like xposed hooks.
- in message interceptors, instead of `drop`-ping the message and sending a new one separately,
  just replace the content in the passed context.

## eval

`inu eval <name> <code>` runs code inside the plugin's running engine, with its grants, storage and
globals, and prints the result the way `console.log` prints it:

```sh
inu eval dog 'await tg.invoke({ _: "help.getConfig" })'
inu eval dog -f probe.ts
echo 'localStorage.length' | inu eval dog -
```

- the code answers with its last expression, awaited, like a REPL. an earlier `return` answers instead.
- TypeScript is stripped before sending. the code runs as a global script, so it sees the plugin's
  top-level bindings (as bundled, so possibly renamed), but nothing inside its closures.
- only plugins pushed from the CLI can be evaluated in, and only while running.
- A thrown error or rejection is printed with its stack, and exits with 1.
- what the plugin logs meanwhile is printed before the result (`--no-logs` to turn off).

`inu eval --scratch <code>` (`-x`) needs no plugin or project: the code runs in a scratch plugin the app
creates on demand, with every grant. it is never listed or stored, and keeps its globals, timers, hooks
and storage between runs until `--reset` restarts it with its storage wiped, developer mode is turned
off, or the app restarts.

```sh
inu eval -x 'globalThis.seen = (globalThis.seen ?? 0) + 1'
inu eval --reset
```

## commands

| command | What it does |
| --- | --- |
| `inu build [names...]` | Bundle every plugin, or the named ones. `-w` watches |
| `inu check [names...]` | Validate manifests and routines, then typecheck, without writing files. use `--no-typecheck` to skips `tsc` type checking |
| `inu dev [names...]` | Run the watcher |
| `inu push [names...]` | Build, push and reload once, then print the log for `--logs <seconds>` (default 3). exits with 1 on a build, install or load failure, or any error logged. useful for scripts and agents |
| `inu eval <name> [code]` | Run code inside a running dev plugin and print the result. see [below](#eval) |
| `inu list` | List installed plugins on the connected device |
| `inu remove <file>` | Uninstall a dev plugin |
| `inu verify <files...>` | Check that each compiled routine in a built file matches its recorded source |

### typechecking

the project's `tsconfig.json` extends `@inugram/plugin-types/tsconfig.json`, which declares every
engine global (`inu`, `console`, `fetch`, `localStorage` and so on). you need no imports for them.

this is neither a browser nor Node. there is no DOM, no `process`, no `Buffer` and no Node
built-ins, so do not add DOM or Node types to plugin code. an npm dependency you bundle must work
without them.

for a JavaScript plugin, extend `@inugram/plugin-types/tsconfig.js.json` instead. it turns on
`checkJs` with looser annotation rules but still flags unknown API members.
