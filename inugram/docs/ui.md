# UI

most of the time, plugins don't need to manually manage Android views directly.
instead, Inugram provides a declarative UI layer, keeping the plugin UI consistent
with the rest of the app

most of these don't require any grants.

## elements and icons are values

there are three main building blocks for the UI:
- `UIElement` - an opaque descriptor of a widget, such as a button or a switch
- `UIIcon` - an opaque descriptor of an icon, such as a built-in one or a custom SVG
- `UIPage` - an actual custom page

most of these can be built with the `inu.ui.*` and `inu.icons.*` functions respectively.

## settings pages

A settings page is a title plus an `items` function that returns the rows to show:

```ts
let enabled = false
let mode = 0

const page /* UIPage */ = inu.ui.settingsPage({
  title: 'Dog',
  items: () => [
    inu.ui.header('General'), // UIElement
    inu.ui.check({
      id: 'enabled',
      text: 'Show the dog',
      icon: inu.icons.common('check'), // UIIcon
      checked: enabled,
      onChange: (checked) => {
        enabled = checked
      },
    }), // UIElement
    inu.ui.select({
      id: 'mode',
      text: 'Mode',
      items: ['Small', 'Large'],
      selected: mode,
      onChange: (index) => {
        mode = index
      },
    }), // UIElement
    inu.ui.separator('Changes apply right away'), // UIElement
  ],
})

inu.registerSettings(page)
```

### how rendering works

the pages are declarative - `items()` function, returning `UIElement[]`.
you can think of it as a very simplified React.

the `items()` function is called to build the UI when:
- the page opens
- the user interacts with the UI
- you explicitly call `page.invalidate()`

since the UI automatically invalidates after interactions, you only really need `invalidate()`
when the state changes from outside the page, for example after a timer or a network request.

**controls do not hold their own state.** Think of it as "controlled" inputs in React.
for example, a switch value shows whatever `checked` the last `items()` returned.
if `onChange` does not store the new value, the switch flips back on the next render.

> note: a subtle exception to this is `inu.ui.slider`: re-running `items()` on every change
> would be too expensive, so the new value is only reported on release.

if `items()` throws, the error goes to the plugin log and the page keeps its last good render.

### row identity

every row in the page has an `id`, used to identify it across renders.
think of it as a `key` in React.

in simple cases, you don't really need row IDs, and it is automatically derived from other parameters
(namely, row type + text + occurrence index). however, when you have dynamic rows (e.g. a section only visible when a switch is on), it is highly recommended to use explicit `id`-s for them to properly match.

### available elements

| function | Description |
| --- | --- |
| `header(text)` | Section title. |
| `button` | A simple button row, optionally with a subtitle, icon and value (shown on the trailing side) |
| `check` | A `button` with a switch on the trailing side |
| `select` | A `button` with `<select>` semantics - on tap, a selection menu (or a dialog) is shown |
| `slider` | A slider with an optional title, value formatter and reset button. as mentioned above, `onChange` is only fired on release, to avoid too many re-renders |
| `separator(text?)` | A divider with optional footer text. |

see [elements.md](elements.md) for screenshots of every element, menus and dialogs.

### menus

every callback on a row gets a `UIAnchor` as its last argument, allowing you to open a popup menu
next to the row, using `anchor.openMenu(items)`:

```ts
// contrived example, in real code you would use `inu.ui.select`
inu.ui.button({
  id: 'size',
  text: 'Size',
  onClick: (anchor) => {
    anchor.openMenu([
      { text: 'Small', onClick: () => console.log('small') },
      { text: 'Large', onClick: () => console.log('large') },
      'separator',
      { text: 'Reset', danger: true, onClick: () => console.log('reset') },
    ])
  },
})
```

`'separator'` draws a gap between the items.

### opening pages

`inu.ui.openPage(page)` opens one of your pages. `openPage` also takes a stock target:

```ts
inu.ui.openPage({ type: 'chat', dialogId: 777000 })
inu.ui.openPage({ type: 'settings' })
```

- `account` defaults to the active account.
- `chat` and `profile` need the dialog to be known to the app, or they throw `not-found`.
- secret chats are refused with `forbidden`.
- `topicId` is only valid for `chat`.


### page lifetime

A page lives until you call `page.dispose()`, the reference is GC-ed, or the plugin unloads.
as long as the page is live, you can open it using `inu.ui.openPage`.

for pages you rebuild on each open, pass `transient: true`.
this is pretty much a shorthand for `onClose: () => page.dispose()`.

`registerSettings(page)` makes `page` the plugin's settings entry in the plugin list,
showing a "Settings" button next to the plugin's name in the app's list.


## icons

many of the UI rows accept an `icon` parameter, which is an `UIIcon`. you can get one using:

| function | Description |
| --- | --- |
| `common(name)` | A built-in icon from a fixed list |
| `animation(name)` | A built-in animated icon |
| `customEmoji(id, options?)` | A Telegram custom emoji by its ID |
| `sticker(options)` | A Telegram sticker from a specified set |
| `svg(source)` | Custom SVG |
| `avatar(dialogId, options?)` | A user's or chat's profile photo, initials while it loads; `dialogId` is a marked peer id (`-100…` for channels) |

additionally, you can use some of the less-safe APIs:

| function | Description |
| --- | --- |
| `resourceIcon(id)` | An icon from `R.drawable.{name}` |
| `rawAnimation(name)` | A Lottie animation from `R.raw.{name}` |
| `drawableIcon(name, options?)` | A custom "icon" backed by a `Drawable` (needs `unsafe.jvm`) |

## actions

using actions APIs, you can expand the app's built-in menus with custom actions:

| function | Where | Context |
| --- | --- | --- |
| `registerGlobalAction` | Drawer or main activity's ⋮ |
| `registerChatAction` | Chat activity's ⋮ |
| `registerProfileAction` | Profile activity's ⋮ |
| `registerMessageAction` | Message context menu |

```ts
inu.registerMessageAction({
  id: 'count-words',
  text: 'Count words',
  icon: inu.icons.common('info'),
  // bubble = on bubble tap
  // selection = multiple messages selected -> ⋮ menu
  // sharedMedia = files selected in profile's shared media -> ⋮ menu
  placements: ['bubble', 'selection'],
  callback: (ctx) => {
    const words = ctx.messages.reduce((n, m) => n + m.text.split(/\s+/).length, 0)
    inu.ui.toast(`${words} words`)
  },
  // long tap
  secondaryCallback: (ctx) => {
    inu.ui.toast(`${ctx.messages.length} messages`)
  },
})
```

### static and dynamic rows

`text` and `icon` can be plain values or getters. `visible` is always a getter.

prefer static `text` and `icon` values, as they are cheaper to compute,
and if you can't - keep the getters fast.

getters may return promises, e.g. to `await` a cached database read. the whole menu has a 150 ms
budget: rows still pending by then are not shown, and late answers are ignored. network requests
will usually miss it.

### other rules

- `id` must be stable. the ID is used to actually dispatch the event, as well as to keep the
  user's hide/pin/order settings for the row.
- at most 8 rows per menu per plugin. registering past that throws `quota-exceeded`.
- users can hide, pin and reorder chat and message actions in the app's menu settings. that
  screen calls your `text` and `icon` getters with `null` instead of a context, and never calls
  `visible`. the typings reflect this: those getters take `Ctx | null`.
- unpinned rows go into an "Actions" submenu, unless only one row is visible: then it shows inline.
- actions never show in secret chats.
- `callback` handles taps. optional `secondaryCallback` handles long taps.

## pill stack

Register a pill once when the plugin loads. It appears under hidden pills in Pill Stack.
The user can enable it and choose a stack. Keep the same `id` across releases to retain their selection.

```js
let count = 0
const pill = inu.ui.registerPill({
  id: 'counter',
  title: 'Counter',
  text: '0',
  icon: '🔢',
  color: 'BLUE',
  onClick() {
    pill.update({ text: String(++count) })
  },
  onSecondaryClick() {
    count = 0
    pill.update({ text: '0' })
  },
})
```

Use 1–64 ASCII letters, digits, dots, underscores or hyphens for the id. The id is scoped to your plugin.
`update` changes only the supplied fields (`title`, `text`, `icon`, `color`). Icons accept emoji, a supported
resource name such as `pillstack_code`, or `emoji:<document id>`. Colors accept a palette name or `#RRGGBB`.
Tap and long press callbacks take no arguments. Call `pill.dispose()` to remove it early.
Unloading the plugin removes the pill automatically. Pills and dialog entries share a limit of 20 per plugin.

## dialogs

| function | Decsription |
| --- | --- |
| `toast(text)` | Shows a native Android toast |
| `bulletin(options)` | Shows a customizable bulletin, resolves with `'button'`, `'clicked'` or `'dismissed'` |
| `dialog(options)` | Shows a customizable dialog, resolves with `'positive'`, `'negative'`, `'neutral'` or `'dismissed'` |
| `chooser(options)` | Shows a select-style picked, resolves with the selected index, the list of indices with `multiple`, or `null` |
| `prompt(options)` | Shows a text input dialog, resolves with the entered text, or `null` |

```ts
const answer = await inu.ui.dialog({
  title: 'Delete everything?',
  message: 'This cannot be undone.',
  positive: 'Delete',
  negative: 'Cancel',
})
if (answer === 'positive') {
  // ...
}
```

## files

there are also a few functions to load/save files from a plugin.

`inu.ui.pickFile()` opens the "open" system file picker. the chosen files are copied into the plugin's
private storage, and returned as one or more `File`-s.

`inu.ui.saveFile(content)` opens a "save as" dialog and resolves with `true` if the user saved.
`content` is a `Blob` or `Uint8Array` of up to 32 MB, or `{ path }`grant.

see [io.md](io.md) for more info on blobs and paths.

## chat history

`openChatHistory` and its data-source and controller types are [experimental](README.md#api-stability).

`inu.ui.openChatHistory(options)` allows plugins to open a chat
history view, with the data fully supplied by the plugin.

```ts
const history = inu.ui.openChatHistory({
  title: 'Edit history',
  synthetic: true,
  loadAround: async (target) => {
    if (typeof target === 'object') return null
    const page = await store.page(null, 'older')
    return {
      entries: page.versions.map(v => ({ key: v.key, message: v.message })),
      older: page.next,
    }
  },
  loadMore: async (cursor, direction) => {
    const page = await store.page(cursor, direction)
    return {
      entries: page.versions.map(v => ({ key: v.key, message: v.message })),
      next: page.next,
    }
  },
})
history.closed.then(() => console.log('left'))
```

the full API is described in the `d.ts` files, but a quick overview:

- `loadAround(target)` loads the page that replaces the screen's content: `'initial'` when it opens, `'newest'` on "jump to bottom",
  or an entry that is not loaded (reply taps, `scrollTo`). it returns `older`/`newer` cursors and the `focus` key
  (the first unread entry for `'initial'`), or `null` for an entry that does not exist.
- `loadMore(cursor, direction)` loads the next page in a direction, returning its `next` cursor.
- messages are addressed by a string key, which is by default `${dialogId}:${id}` (marked peer id)
- `replyTo` can be used to link a reply to another entry by key, or by an entry (`{ key?, message }`) to draw the header while the target is not loaded
  (regular `reply_to` *usually* works too, if the default key is used).
- messages can be "synthetic", i.e. not backed by a real server message.
- `onHeaderTap` handles taps on the chat header.
- `button: { text, onClick }` can be used to add a button on the bottom of the screen
- `append`, `replace`, `remove` and `scrollTo` on the handle allow imperative updates to the page

## current screen

`getCurrentScreen`, `onScreenChanged`, and their screen/event types are [experimental](README.md#api-stability).

`inu.ui.getCurrentScreen()` returns what the user is looking at, and `onScreenChanged` reports
navigation with the whole back stack.
