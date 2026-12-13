# Java reflection (`inu.jvm`)

in some advanced cases, a plugin might need to reach the app's Java objects at runtime.

for those cases, `inu.jvm` exists, exposing the engine's Java reflection API.

since this is a low-level and dangerous API, it needs the `unsafe.jvm` grant.
avoid using it if safer alternatives exist.

## classes, objects and members

```ts
const ArrayList = inu.jvm.cls('java.util.ArrayList')
const list = new ArrayList()
list.call('add', 'hello')
const size: number = list.call('size')

const Integer = inu.jvm.cls('java.lang.Integer')
const max: number = Integer.getStaticField('MAX_VALUE')
const parsed: number = Integer.callStatic('parseInt', '42')
```

- `inu.jvm.cls(name)` expects a FQN, as seen by the ART. use jadx if unsure.
  nested classes use `$`: `org.telegram.tgnet.TLRPC$TL_messageEntityBold`.
- `inu.jvm.cls` merely resolves a class name, it does not run any static initializers.
- A class handle is callable with `new`. it also has a few accessors to get methods, fields, etc.
- currently most of the `inu.jvm` APIs are untyped, so take extra care when using them.

## handles

every Java object you get back is a **handle**: a JS object backed by a Java object,
for as long as it is not GC-ed

- each call that returns an object gives you a new handle, even for the same Java object. do not
  compare handles with `===`. ask Java instead: `a.call('equals', b)`, or `System.identityHashCode`.
- A handle is only released with GC
- all handles die when the plugin unloads
- handles do not survive a reload. store data, not handles.

## values crossing the bridge

scalars and strings cross as values. everything else crosses as a handle.

| JS | Java |
| --- | --- |
| `null`, `undefined` | `null` |
| `boolean` | `boolean` / `Boolean` |
| integral `number` (including `2.0`) | any integer or float type it fits exactly |
| fractional `number` | `double`, or `float` if in range |
| `bigint` | any integer type it fits (must fit a `long`) |
| `string` | `String`, or `char` / `Character` if exactly one UTF-16 unit |
| `Uint8Array` | `byte[]` (copied) |
| handle | the object, if it is an instance of the parameter type |

going back:

| Java | JS |
| --- | --- |
| `byte`, `short`, `int`, `float`, `double` and their boxes | `number` |
| `long` / `Long` | `number` when within 2^53, otherwise `bigint` |
| `char` / `Character`, `String` | `string` |
| `byte[]` | `Uint8Array` (copied) |
| anything else | a handle |

rules to keep in mind:

- A number is never truncated. passing `300` where a `byte` is expected does not match that
  parameter, and passing `1.5` to an `int` does not either.
- plain objects, JS arrays, functions and symbols cannot be passed. they throw
  a `TypeError`. build a Java collection, or use `inu.android.bundle` for a `Bundle`.
- A string or `byte[]` over 1 MB is refused with `quota-exceeded`, in either direction.
- because `long` comes back as a `number` when small, check with `typeof x === 'bigint'` only
  if the value can really be large, or normalize with `BigInt(x)`.

## overloads

normally a call picks an overload from the **runtime** values you pass.
there is no static type information.

the overload is resolved using the number of passed arguments, and their types.
if zero or multiple overloads match, the call throws a `TypeError` and lists a few descriptors.

to use an exact overload, use the Dalvik descriptor:

```ts
const StringBuilder = inu.jvm.cls('java.lang.StringBuilder')
const sb = new StringBuilder()
sb.call('append(C)Ljava/lang/StringBuilder;', 'a')

const ArrayList = inu.jvm.cls('java.util.ArrayList')
const sized = ArrayList.getDeclaredConstructor('(I)V').newInstance(16)
const add = ArrayList.getDeclaredMethod('add(Ljava/lang/Object;)Z')
add.invoke(sized, 'x')
```

- `getDeclaredMethod(name)` works without a descriptor only when the name is not overloaded.
- `getDeclaredConstructor` always takes a descriptor, such as `(I)V`.
- A pinned member still checks your arguments. it throws a `TypeError` if they do not fit.
- lookups are cached per class, so repeated calls are cheap.

## errors

three kinds of errors reach your code:

- arguments that do not fit, or an ambiguous overload, throw a `TypeError`.
- A bridge refusal is an `inu.PluginError` with a `code`:
  - `not-found` (no such class or member)
  - `forbidden` (trying to access plugin engine internals)
  - `handle-expired`
  - `quota-exceeded`.
- an exception thrown by the Java code is a plain `Error`. its message starts with the Java
  exception class, for example `java.lang.NumberFormatException: ...`.

```ts
const Integer = inu.jvm.cls('java.lang.Integer')
try {
  Integer.callStatic('parseInt', 'nope')
} catch (e) {
  if (e instanceof inu.PluginError) console.log('bridge refused:', e.code)
  else console.log('java threw:', (e as Error).message)
}
```

## TL objects

as discussed in [telegram.md](./telegram.md), the app's TL objects are often backed by real Java objects.

to convert a JS-land `TLObject` into a `JavaObject` reference, use `inu.jvm.fromTl`:

```ts
const bold = inu.jvm.fromTl({ _: 'messageEntityBold', offset: 0, length: 4 })
bold.setField('length', 5)
```

it works for both live and detached `TLObject`-s, creating a new `TLObject` for the latter.

the opposite operation also exists, letting you convert a `JavaObject` reference into a readable `TLObject`:

```ts
const view = inu.jvm.toTl(bold)
```

## callbacks into JS

`inu.jvm.runnable` and JS bodies in `defineClass` have [experimental](README.md#api-stability)
callback contracts, including threading and reentrancy behavior.

Java code often wants a callback: a `Runnable`, a listener, an overridden method.

the API provides two ways to declare one:

- **JS callbacks** (`inu.jvm.runnable`, and JS bodies in `defineClass`) run your JS function in QuickJS.
- **routines** (`inu.jvm.routine`) run a compiled program without entering JS. see [routines.md](./routines.md).

A JS callback runs on **whatever thread Java calls it on**.
to run JS there, the thread has to borrow your plugin's engine (see [engine.md](./engine.md)).
since only one thread can hold it at a time, there are a few quirks:

- if another thread holds the engine, the caller waits. the plugin thread holds it only while
  its JS runs: during any Java call it makes through `inu.jvm`, it hands the engine over. so the
  wait is at most one JS turn of the plugin thread (2 s at worst, usually far less).
- if another app thread holds the engine for over 2 s (its own callback is stuck in a slow Java
  call), the callback is skipped (a runnable) or fails with `IllegalStateException` (a `defineClass` body).
- A Java call your plugin-thread JS makes can call back into your callbacks on that thread. they
  run nested, like a normal function call.
- A callback that re-enters its own plugin from inside another callback on the same thread is refused
- after the plugin unloads, runnables do nothing, `void` bodies do nothing, and other bodies throw `IllegalStateException`.
- Promise continuations and timers you start in a callback run later, on the plugin thread.
- many APIs only work on the plugin thread and throw inside a callback

### `inu.jvm.runnable`

wraps a JS function (and its closure) in a `java.lang.Runnable`

```ts
const Handler = inu.jvm.cls('android.os.Handler')
const Looper = inu.jvm.cls('android.os.Looper')
const handler = new Handler(Looper.callStatic('getMainLooper'))
handler.call('post', inu.jvm.runnable(() => {
  inu.ui.toast('hello from the main thread')
}))
```

A runnable only skips when another app thread sits on your engine for over 2 s, or the plugin is
stopping. for hot paths, and for anything that must hold even then, use a routine.

## defining classes

`defineClass`, its specification types, `callSuper`, and `getSuper` are [experimental](README.md#api-stability).

`inu.jvm.defineClass` generates a real Java class at runtime. use it to implement an interface,
subclass something, or pass Java a listener.

```ts
const OnClickListener = inu.jvm.cls('android.view.View$OnClickListener')
const Listener = inu.jvm.defineClass({
  interfaces: [OnClickListener],
  methods: {
    onClick: (self, view) => {
      inu.ui.toast('clicked')
    },
  },
})
const listener = new Listener()
```

A fuller example with a field, a typed override, `super` and a constructor:

```ts
const ArrayList = inu.jvm.cls('java.util.ArrayList')
const Counting = inu.jvm.defineClass({
  superclass: ArrayList,
  fields: { adds: 'int' },
  methods: {
    add: {
      params: ['java.lang.Object'],
      returns: 'boolean',
      body: (self, item) => {
        self.setField('adds', self.getField('adds') + 1)
        return inu.jvm.callSuper(Counting, self, 'add', item)
      },
    },
  },
  constructors: [
    { params: ['int'], super: [{ arg: 0 }] },
  ],
})
new Counting(8).add(1)
```

how it works:

- types are written like Java (`int`, `float[]`, `java.lang.String`) or as JVM descriptors
- if you omit `params` / `returns`, the signature is inferred from inherited method
  - if there is none, the method is `()void`
  - you can also pass an array of specs to define overloads, each will need explicit `params`
- A body is a JS function or a routine. JS bodies receive `self` and the arguments.
  A JS body may return an array of scalars and handles, which Java gets as an `Object[]`
- the return value is converted to the declared return type by the rules above
- A thrown JS error becomes an `IllegalStateException` in the Java caller.
- due to Dalvik limitations, we need to generate `super()` in the constructor as one of the first instructions.
  thus, it is a separate fixed list or a function that computes the arguments, ran before the constructor function.
- JS bodies follow all the callback rules above. for bodies called often or from other threads prefer using a routine.

### class names and unloading

ART cannot unload a class. A defined class lives until the app process dies, even after your
plugin unloads (its bodies stop running JS; see above).

so by default every class gets a random name, available as `DefinedClass.name`. each reload
defines a fresh class and there is no clash. if you pass an explicit name, the first definition
wins until the app restarts, and later reloads see the old class.

limits: 128 classes per engine, 256 fields and 256 methods per class, 64 interfaces, 64
parameters, 1 MB of definition. nested calls into bodies are limited to 64 levels sharing a
250 ms budget.

## loading DEX

> ‼️ Avoid this API. DEX files are hard to audit and are usually not needed.
> if you find yourself needing to load a custom DEX, please reach out!

`inu.jvm.loadDex(source)` loads a DEX file (up to 8 MB) from an absolute path, a `Blob` or bytes.
classes in it become reachable through `inu.jvm.cls`. A bundled `.dex` import is a `File`, so it
can be passed directly:

```ts
import hooks from './hooks.dex'

inu.jvm.loadDex(hooks)
```

## related `inu.android` helpers

- `inu.android.getCurrentActivity()`, `inu.android.getCurrentFragment()`: the visible screen, or `null`.
- `inu.android.bundle(values)`: build a `Bundle` from a JS object.
- `inu.android.nativeView(view)`: convert a custom `View` into a `UIElement`
- `inu.android.drawableIcon(drawable)`: convert a `Drawable` into a `UIIcon`
- `inu.ui.openPage(fragment)`: open a custom `Fragment` via a `JavaObject`
