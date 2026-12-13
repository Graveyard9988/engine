# interception

interceptors allow plugins to modify the data the app sends or receives, enabling various fun stuff.

currently there are three interceptor methods:

- `inu.interceptRpc`: intercept RPC requests, allowing to rewrite them or modify/replace responses
- `inu.interceptSendMessage`: intercept messages sent by the user before they're actually sent
- `inu.interceptUpdate`: intercept updates sent by the server before they're applied by the app

avoid using interceptors to listen for events, as they slightly slow down the app.
to change only how messages look in chats, use [message filters](telegram.md#message-filters) instead of intercepting and dropping an update.

## quirks to keep in mind

- **the app waits for you.** While your middleware runs, the app waits for your response.
  avoid heavy computations, keep middleware short, and register for the narrowest set of methods/types you need.

- **your own traffic skips interceptors.** Requests from `invokeRpc` and account write methods skip
  **all** interceptors (not just yours)
- **Plugins run in the user's order.** When several plugins intercept the same thing, they run in
  the order the user arranged plugins in the app.
- **views expire.** The request, response or update you are handed is a view over the app's **live** object,
  and is only valid during the call. once it is over, reading it throws `handle-expired`. copy the
  fields you need before you return.
- **each call has a time budget.** Only time spent in JS counts, not time waiting for the server.

**limits**:

| interceptor | Budget | When it runs out |
| --- | --- | --- |
| `interceptRpc` | 10 s per request | the app gets the real response if it was already sent, otherwise a timeout error |
| `interceptSendMessage` | 60 s per send | the send fails and nothing is sent |
| `interceptUpdate` | 2 s per batch of updates | updates are delivered as-is |

in addition to the object being intercepter, you also get a `context.signal` AbortSignal,
which you can use to determine if the continuing the middleware is still worthwhile.

## interceptRpc

`interceptRpc` is a middleware, inspired by Koa and alike. if you've used mtcute's network middleware,
this is pretty much it. you get the request and a `next` function, which continues the middleware chain.

```ts
inu.interceptRpc('messages.getHistory', async (context, next) => {
  context.request.limit = Math.min(context.request.limit, 20)
  const response = await next()
  if (response !== null && response._ !== 'messages.messagesNotModified') {
    console.log('got', response.messages.length, 'messages')
  }
  return response
})
```

the grant is scoped per method: `interceptRpc(messages.getHistory)`.
API filtering still applies to middlewares

### what you can do

- **rewrite the request.** `context.request` is writable. change fields and call `next()`. you can
  also pass `next` a custom request (but it must be the same method).
- **change the response.** Await `next()`, change the result or build a new one, and return it.
- **answer without the server.** Return a response without calling `next()`. the request is
  never sent.
- **fail the call.** Return or throw an `inu.RpcError`. the app sees it as a server error.

### what you return

| you return | The app gets |
| --- | --- |
| a TL object | that object as the response |
| an `inu.RpcError` (returned or thrown) | that error |
| `undefined`, after calling `next()` | whatever `next()` resolved with |
| `undefined`, without calling `next()` | an error. returning nothing is a bug, not consent |
| `null` | an empty response. most app code does not expect one; fail with an `RpcError` instead |
| a thrown non-`RpcError` | an error, and the throw is logged |

`next()` can only be called once. calling it twice throws.

if you return something that is not a valid TL object, the default is to log it and skip your
middleware, as if you had not been there. pass `{ strict: true }` to fail the app's call instead.
use strict mode when a bad response from you would be worse than no response.

### several methods at once

pass an array of methods to share one middleware between them. the return type is then limited
to what all of them return. for methods with different response types, register them one by one.

## interceptSendMessage

`interceptSendMessage`, its outgoing-message/media types, and `account.createLocalMedia` are [experimental](README.md#api-stability).

`interceptSendMessage` runs when the user sends a message: text, files and albums, stickers, gifs,
locations, contacts and forwards. it hands you an `OutgoingMessage` with the fields you usually care
about, and you answer `'send'` or `'drop'`.

```ts
inu.interceptSendMessage({ text: /^\/shrug\b/ }, ({ message }) => {
  const rest = message.text.text.replace(/^\/shrug\s*/, '')
  message.text = { text: `${rest} ¯\\_(ツ)_/¯`.trim(), entities: [] }
  return 'send'
})
```

it does not see edits, polls, games, invoices, stories, quick replies, scheduled messages sent now,
secret chats, or messages plugins send.

### filter first

use the filter form when you can. the filter runs inside the app, so messages that do not match
never reach JS:

- `text` is a `RegExp`, or `true`/`false` for a send with or without any text. A regex is
  compiled by Java's regex engine, so syntax Java does not support throws when you register.
  it runs on the app's send path with no time limit, so keep it cheap: a nested quantifier
  like `(a+)+` can backtrack for seconds and freeze every send. registering one logs a warning.
  if matching fails, the message goes to your middleware as if it matched.
- `peer` is a marked peer id or a peer type (`'user'`, `'group'`, `'broadcast'`), or an array of
  them: the hook only sees sends to those chats.
- `media` is `true`/`false` for a send with or without media, or one or more `MediaType`s (as
  `Message.mediaType` names them), matched when any item is of one of them. A document a plugin
  added by id has no type, so it matches only `true`.
- `forward` picks sends with (`true`) or without (`false`) a forward.
- `stage` picks when the hook runs, see [Stages](#stages).

every field given must match. for an album, the filter reads its caption. A forward without a
comment has no text, so a `text` filter never matches it. each stage's filter reads the message as
the stages before it left it.

### stages

by default a hook runs at the `compose` stage: as soon as the user sends, before the app draws the
message, processes its files or uploads anything. the app sends nothing until every compose stage
has answered, and later sends to the same chat wait behind it, so they still arrive in order. A text
message held longer than 100 ms is drawn as sending in the meantime, along with the texts sent after
it, and turns into whatever the stages made of it, or goes away if they dropped it. if the user
cancels it while it waits, it is not sent, whatever the stages answer.

`{ stage: 'uploaded' }` runs for messages with media, once it is uploaded, right before the message
goes out, after every compose stage. the message is already drawn by then.

### what you can change

`message` is a plain snapshot of the send. edit it in place or assign to it; your edits are applied
when you return `'send'`. an edit that cannot be applied fails the send, after your middleware has
returned.

at the compose stage:

| field | Notes |
| --- | --- |
| `text` | a string or `TextWithEntities`. for media it is the caption |
| `peer` | a marked peer id. the chat must be one the account knows, or the send fails with `not-found` |
| `reply` | a `PendingReply`: message id, the chat it is in when that is another chat, and a quote |
| `forward` | a `PendingForward`: source chat, message ids and mode. set it to `null` to send no forward. setting `text` or `media` on a forward sent alone adds a comment, which goes first |
| `topicId` | the topic the message goes to |
| `scheduleDate`, `silent` | |
| `media` | a file on the device is a `LocalMedia`: reorder, cut, or add to them with `account.createLocalMedia(file)`. `media.blob()` reads the picked file, and `createLocalMedia(await media.blob(), { fileName })` re-wraps it without copying, for example under another name. A LocalMedia also carries `width`, `height` and `duration` when the file tells them. an edited photo's blob has its edits; an `edited` video's is the original, which the app trims, crops and filters only after the send is decided. media already on the server, such as a sticker or a location, is its `InputMedia`, which you can replace with any other or put in an album with LocalMedia, up to 10 items. with no media left, the text goes alone |

the app sends what you left as if the user had sent it. LocalMedia is drawn and uploaded like a
file the user picked; other `InputMedia` is shown once the server has it.

at the uploaded stage only `text`, `media` and `silent` may change. `media` holds the uploaded `InputMedia`:
reorder, cut, or add to it, and a single file can become an album. with no media left, the text
goes alone. A `LocalMedia` is refused. in a chat that charges per message, the number of items
cannot change.

### verdicts

the interceptor can return one of:

- `'send'` - send the message, with your edits.
- `'drop'` - cancel sending the message.

A throw, a rejection or running out of budget fails the send.

### mixing with interceptRpc

`interceptSendMessage` runs before any `interceptRpc` middleware sees the request the app makes for
the message.

## interceptUpdate

`interceptUpdate` sees updates before the app applies them. the update is writable, you can change it in
place and answer `'deliver'`, or answer `'drop'` to hide it from the app.

```ts
inu.interceptUpdate('updateNewMessage', ({ update }) => {
  const message = update.message
  if (message._ === 'message' && message.message.includes('spoiler')) return 'drop'
  return 'deliver'
})
```

the grant is scoped per update constructor: `interceptUpdate(updateNewMessage)`. an unknown
constructor throws when you register.

### how updates flow

- updates reach interceptors one at a time, in the order they arrived. each passes through every
  interceptor in plugin order. once one plugin drops an update, later plugins do not see it.
- the account's whole update stream waits while an interceptor runs. A slow interceptor delays
  every update behind it, not just the one it is looking at.
- updates from catch-up after a reconnect go through interceptors too.
- compact updates the server sends for short messages arrive as the full update they stand for,
  such as `updateNewMessage`.
- `onUpdate`, `onNewMessage` and the other events see an update after interception. they see
  your changes, and they never see dropped updates.
- A dropped update is not re-fetched later. Telegram's sequence numbers are still accounted for,
  so the app does not notice a gap.

### failures deliver

anything other than `'deliver'` or `'drop'`, a throw, a rejection or running out of budget all
deliver the update and log the problem.

## performance

- register for exact methods and update types. A registration costs nothing for traffic it does not match.
- use the `interceptSendMessage` filter so most messages never enter JS.
- read fields by name. enumerating a view, spreading it or cloning it reads every field.
- do not await slow work, such as network calls, in `interceptUpdate`. it holds the whole
  stream. deliver first and do the work in an `onUpdate` handler instead.
