# grants

A grant is a permission a plugin declares in its manifest. the user sees the list before
installing, and the plugin gets exactly that. there is no runtime permission prompt: a plugin
cannot ask for more later, only ship an update that asks for more, which the user must approve.

each API's typings name the grant it needs with a `@needs-grant` JSDOC tag. everything without that
tag, such as `localStorage`, timers or `inu.account()` itself, needs no grant.

## syntax

```ts
grants: [
  'onUpdate(new_message, edit_message)',
  'account.read(peers, messages)',
  'fetch(api.example.com)',
  'fs(200mb)',
  'clipboard.write',
]
```

A grant is a name, optionally followed by scopes in parentheses, separated by commas.

the same name may appear more than once; the scopes add up. A grant without scopes covers every scope.

## scope kinds

the catalogue (`grants.json`) says which kind of scope each grant takes:

| kind | Grants | A scope is | Matching |
| --- | --- | --- | --- |
| none | `clipboard.*`, `openUrl`, `interceptSendMessage`, `filterMessages`, `takeout`, `unsafe.*`, ... | n/a | |
| list | `account.read`, `account.write` | pre-defined list of scopes | exact |
| domain | `fetch` | a host name | the host or any subdomain of it, case-insensitive |
| size | `fs` | a quota such as `200mb` (`kb`, `mb`, `gb`) | the default is 50 MB |
| RPC method | `invokeRpc`, `interceptRpc` | a TL method name such as `messages.getHistory` | exact, one scope per method |
| update type | `onUpdate`, `interceptUpdate` | a TL update constructor such as `updateNewMessage` | exact |

`onUpdate` also accepts `new_message`, `edit_message` and `delete_message`, which map to
higher-level `inu.onNewMessage`, `inu.onMessageEdited` and `inu.onMessageDeleted` respectively

## how checks work

- **checks fail closed.** A call your grants do not cover throws or rejects with
  `inu.PluginError` code `not-granted`. `error.grant` holds the exact token to add to your
  manifest.
- **namespaces exist without their grant.** Without `fs` or `unsafe.fs`, reading any member of
  `inu.fs` throws `not-granted`. the same holds for `inu.jvm` without `unsafe.jvm`, and
  `inu.xposed` without `unsafe.xposed`.
- **`unsafe.xposed` also needs `unsafe.jvm`.** Hooks work in terms of JVM handles.
- **an unknown grant name is ignored.** The app installs the plugin and the name gives no access.
  this keeps a plugin written for a newer app installable on an older one. `inu check` warns
  about it, because a typo silently costs you the API.
- **an unknown or malformed scope is refused.** A known grant with a bad scope, such as
  `account.read(peer)` or `fetch(foo)`, blocks installation. A typo there would otherwise narrow
  the grant to nothing. `inu check` reports the same errors the app would.

## takeover protection

to prevent account takeover, some of the APIs are protected by a "takeover filter".
you can read more about it in [telegram.md](telegram.md).

`unsafe.disableApiFiltering` lifts the takeover filter. it is marked dangerous, and it exists for
plugins whose whole purpose is account management.

## the `unsafe.*` grants

some grants are "unsafe", because granting them is a potential security risk, as they bypas any
JS sandboxing:

| grant | Gives |
| --- | --- |
| `unsafe.jvm` | access to `inu.jvm`, i.e. [Java reflection](jvm.md) |
| `unsafe.xposed` | access to `inu.xposed`, i.e. [xposed-style hooking](xposed.md), requires `unsafe.jvm` |
| `unsafe.fs` | unscoped `inu.fs` file system access, with no quota |
| `unsafe.invokeRaw` | access to `inu.invokeRaw` |
| `unsafe.notificationCenter` | access to Android app's NotificationCenter, requires `unsafe.jvm` |
| `unsafe.disableApiFiltering` | bypass the takeover filter |
