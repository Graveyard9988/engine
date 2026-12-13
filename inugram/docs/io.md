# network, files and storage

the engine offers web-shaped I/O: `fetch`, `Blob`, `File`, `localStorage`, timers. it also has
`inu.fs` for a private directory. they look like their web counterparts, but each one has
limits and rules the web does not. this page covers those.

## fetch

to make HTTP requests, you can use the `fetch` function, which is largely similar to the WHATWG Fetch.

you need the `fetch` grant, which can be scoped to a host (and all its subdomains): `fetch(api.example.com)`.

```ts
const res = await fetch('https://api.example.com/v1/dogs', {
  headers: { accept: 'application/json' },
  timeout: 10_000,
})
if (!res.ok) throw new Error(`HTTP ${res.status}`)
const dogs = await res.json()
```

### what differs

- HTTP auth is currently not supported
- redirects are checked for grants, hop by hop.
- no `credentials` and similar options, since the app does not store credentials.
- the app proxy is currently not used.
- A non-standard `timeout` option which rejects with `timed-out`
- `fetch` resolves once the headers are in. the body downloads into a temporary file, and every
  body read waits for it and then reads from a `Blob` over that file. `signal` and `timeout` keep
  covering the download, so aborting after the headers rejects the body reads.
- the file is deleted when that `Blob` is disposed or collected, and counts against the blob data
  on disk until then.

## Blob and File

A `Blob` is immutable content, held in memory or in a file. this allows you to use content
that is larger than the allowed JavaScript heap limit. semantically it is very similar to Web `Blob`.

### disposing

blobs are garbage collected, but a blob can hold a lot of memory or disk.
A non-standard `dispose()` (or `using`) exists to free it right away.

### blobs backed by the app's files

`account.downloadMedia` returns a `File` backed by the app's cached copy of the media.
it costs no quota, but the app owns the file. if the file disappears (e.g. cleared cache/deleted message),
every read of the `File` rejects with `handle-expired`.

if you need the content later, copy it right away:

```ts
async function keepAttachment(account: inu.Account, message: inu.Message) {
  const file = await account.downloadMedia(message)
  inu.fs.write(`media/${message.id}`, file)
}
```

## bundled assets

import images, fonts, audio and other binary files directly. `@inugram/cli` appends them to the
built plugin as a footer, and the import is a `File`:

```ts
import frame from './assets/frame.png'

const bitmap = await inu.canvas.decode(frame)
```

supported extensions: `png`, `jpg`, `jpeg`, `gif`, `webp`, `tgs`, `mp4`, `webm`, `mp3`, `ogg`,
`opus`, `wav`, `m4a`, `ttf`, `otf`, `woff`, `woff2`, `bin`, `dex` (for `inu.jvm.loadDex`).

the app strips the footer before running the code, so assets cost no JS heap and are not
shown as code in the source viewer. each asset is read from disk only when its content is read.
`inu.assets.get(name)` returns the same file by its name: the URL-encoded file name with a content hash, e.g. `frame-1a2b3c4d.png`.

prefer this over inlining base64 strings: those are parsed and kept in memory as code.

## inu.fs

`inu.fs` needs the `fs` grant and works in a private directory for your plugin. all calls are
synchronous.

```ts
inu.fs.mkdir('cache')
inu.fs.write('cache/state.json', new TextEncoder().encode(JSON.stringify({ n: 1 })))
const state = JSON.parse(new TextDecoder().decode(inu.fs.read('cache/state.json')))
```

### paths

- paths are relative to the private directory. `.`, `..` and doubled slashes are resolved first,
  and the result must stay inside the directory.
- you can only access files outside the scoped directory if you have the `unsafe.fs` grant.

### quota

the directory holds 50 MB by default, but can be raised via a scope: `fs(200mb)`.

`usage()` and `quota()` report the effective numbers.

## localStorage

for simple key-value storage, use `localStorage`, which is pretty much the same as Web Storage.

`localStorage` is limited to 1 MB, counted as UTF-8.

A non-standard `setItems({...})` exists for batch insertions

## timers

`setTimeout`, `setInterval`, `queueMicrotask` and their `clear*` functions work as on the web,
with these limits:

- at most 512 timeouts and intervals live at once,
- an interval runs at most every 4 ms,
- while the app is in the background, timers are throttled

timers stop when the plugin starts unloading.

## clipboard

to access the clipboard, the API provides `inu.clipboard.write(text)` and `inu.clipboard.read()`.

both require the respective `clipboard.write` and `clipboard.read` grants.

## openUrl

`inu.openUrl(url)` needs the `openUrl` grant. it takes an `http`, `https` or `tg:` link:

- `tg:` and `t.me` links open inside the app, as if the user tapped them,
- `telegram.org` links open in the in-app browser,
- anything else goes to the system browser.

A URL with whitespace, control characters, a backslash or a username is refused. when the app
has no visible screen, nothing opens, since Android blocks starting activities from the
background.
