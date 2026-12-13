# the engine

this page explains some lower-level details of the plugin's engine
and lifecycle.

## one engine per plugin

each plugin runs in its own QuickJS engine, with its own globals. plugins share nothing.

your bundle runs as a classic script in strict mode, not as a module. this means:

- there is (currently) no top-level `await`. wrap async start-up work in an async function
- there is no `import` at runtime. use CLI to bundle everything into one file

the engine is recent QuickJS, so modern syntax works, including `using` declarations and
`DisposableStack`.

## threads

all plugin engines share one dedicated thread. your top-level code, timers, event callbacks,
promise continuations and API responses all run there, one JavaScript turn at a time. it is
never the Android UI thread, so a slow plugin does not freeze the app. it does delay every other
plugin, though, so keep each turn short.

APIs that need the UI thread or the network hop there themselves and hand the result back to
your thread. that is why most of them return promises.

there are exceptions though. A JVM callback or an Xposed hook can (and probably will) run on
whatever thread the app calls it from. see [jvm.md](jvm.md), [xposed.md](xposed.md) and
[routines.md](routines.md) for how that works.

you can think of this as Python's GIL - the engine can only run one thing at a time.

## lifecycle

### start

most of the plugins will only start when the app is opened. however,
in some cases the plugni needs to be started early, e.g. to process a push notification.
if your plugin requests one of these grants, the app will run it before any UI is shown:

- `interceptRpc`
- `interceptUpdate`
- `interceptSendMessage`
- `onUpdate`
- `unsafe.notificationCenter`

the app waits up to 500 ms for these to register before it processes updates. that wait counts
against every push notification, so do cheap work at the top level and register your interceptors
first.

top-level evaluation has 10 seconds. if it throws, the plugin fails to load and is disabled.

### stop

A plugin stops when the user disables, reloads, updates or removes it, and when the engine is
turned off.

when the plugin is stopped, the plugin engine automatically releases all its listeners,
handlers, resources and disposers.

note that in some cases you might need to release resources yourself, e.g.
when heavily relying on `inu.jvm` reflection, in which case you can use `inu.onUnload` to
register a cleanup handler:

```ts
inu.onUnload(() => {
  // release resources here
})
```

### disposers

every API that registers something returns a `Disposer`: call it to undo the registration.
calling it twice is safe. it is also a `Disposable`, so it works with `using` and
`DisposableStack`:

```ts
const subscriptions = new DisposableStack()
subscriptions.use(inu.onNewMessage(message => console.log(message.text)))
subscriptions.use(inu.onAppVisibilityChange(mode => console.log(mode)))

inu.registerSettings(inu.ui.settingsPage({
  title: 'Listener',
  items: () => [
    inu.ui.button({ text: 'Stop listening', onClick: () => subscriptions.dispose() }),
  ],
}))
```

### reloading

when a plugin is reloaded (e.g. updated, restarted or re-enabled), only the code re-runs.
its storage and data is preserved, including:
- `localStorage`
- the scoped `inu.fs` directory
- files `inu.jvm` staged, such as loaded dex

uninstalling, however, wipes everything the install owned.

## errors

sometimes a plugin can crash. crashed plugins are automatically disabled, and the user
sees an error in the plugins page, as well as a "plugin crashed" notice.

A plugin can crash in a few ways:
- top-level code throws
- A callback the engine calls throws and nothing catches it
- an unhandled promise rejection
- A turn runs out of time (see below).

to avoid unhandled rejection crashes, attach `.catch` to every promise you do not `await`:

```ts
void inu.account().sendMessage('me', 'hi').catch((error) => {
  console.warn('send failed', error)
})
```

the error text goes to the plugin's log, visible via `inu dev`

### `inu.PluginError`

the error most `inu.*` APIs throw is `inu.PluginError`. most of the time, they are unrecoverable.
an argument of the wrong type or value is a plain `TypeError` instead.

| code | Meaning |
| --- | --- |
| `not-granted` | The plugin is missing a grant |
| `forbidden` | The resource is protected (e.g. takeover protection) |
| `quota-exceeded` | You hit a quota limit (storage/memory/etc). `usage` and `quota` are set where they apply |
| `handle-expired` | You are trying to access an expired handle (a disposed blob, a stale cursor, a dead TL view) |
| `unknown-constructor` | You are trying to use an unknown TL constructor |
| `not-found` | Something you're trying to access does not exist |
| `unsupported` | This feature is not available in this app build or in this situation (this normally shouldnt happen) |
| `timed-out`, `aborted`, `network` | Network issues |
| `internal` | An engine bug. please report it |

### `inu.RpcError`

when an RPC call fails, an `inu.RpcError` is thrown.
it contains the server's `code` and `text` for a failed Telegram API call.

```ts
try {
  await inu.invokeRpc({ _: 'help.getConfig' })
} catch (error) {
  if (error instanceof inu.RpcError) {
    console.warn(`server said ${error.code} ${error.text}`)
  } else {
    throw error
  }
}
```

### `DOMException`

to match the Web APIs, some of the web-shaped APIs throw `DOMException`s.

this includes `localStorage`, `fetch`, `inu.canvas` and some other APIs.

most of the time, those are also unrecoverable, so there isn't much point in catching them.

## limits

| limit | Value | When you hit it |
| --- | --- | --- |
| one turn (callback, timer, promise job) | 2 s of uninterrupted work | The plugin gets disabled |
| top-level evaluation | 10 s | The plugin gets disabled |
| JavaScript heap | 32 MB | The allocation throws. uncaught, that stops the plugin like any error |
| native memory (blobs, canvas, buffers) | 64 MB | `PluginError` `quota-exceeded`, and nothing is allocated |
| elements in one array passed to an API | 65536 | `TypeError` |
| active timers | 512 | `quota-exceeded` |
| log lines | 200 per 10 s | Further lines are dropped, with one warning |

the time limit is intentionally unrecoverable. the limit resets each time control returns to the
engine, so long work is fine if you split it with `await` or timers.

deep recursion throws a normal, catchable `RangeError: Maximum call stack size exceeded`.

per-API limits are listed in the typings as **Limits:** notes.

## web-like globals

the engine provides a small, web-shaped standard library. most of it behaves as you expect.
the differences:

| global | Difference from browsers |
| --- | --- |
| `setTimeout`, `setInterval` | 4 ms minimum interval. while the app is in the background, timers fire at most once a second, and after 5 minutes at most once a minute |
| `fetch` | Needs the `fetch` grant. no `Request`, `FormData` or streaming bodies. has a `timeout` option. **bypasses the app's proxy.** See [io.md](io.md) |
| `localStorage` | Synchronous, private, 1 MB. has an extra `setItems` for atomic batches. see [io.md](io.md) |
| `Blob`, `File` | Can be backed by a file on disk. have `dispose()` to free memory early |
| `TextEncoder`, `TextDecoder` | UTF-8 only |
| `crypto` | Only `getRandomValues` and `randomUUID` |
| `console` | Formats like Node's `util.inspect`. `%s %d %i %f %j %o %O %c` work |

there is no `window`, `document`, `navigator`, `process`, `require` or `Buffer`. use `globalThis`.
