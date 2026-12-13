# routines

the routine APIs and their source-language semantics are [experimental](README.md#api-stability).

A routine is a small function, written in a subset of JS, that runs **on the Java thread that
calls it, without entering the JS engine**.

`@inugram/cli` compiles it to bytecode when you build the plugin,
and the app runs that bytecode directly against Java objects.

> note: since the CLI compiles routines, you generally can't use them without using the CLI.
> you *can* write the IR yourself, but it is not recommended as it is internal and not stable.

```ts
const isNumeric = inu.jvm.routine((s) => {
  return s !== null && s.matches('[0-9]+')
})
```

routines need `unsafe.jvm` (and `unsafe.xposed` for hook routines) grants.

## why routines exist

long story short - because JS is single-threaded, and because JNI is slow.

your plugin's JS runs in one engine, owned by one thread, but Java (well, ART) is multi-threaded,
and thus can ask your code to run at any point in time, on any thread.

this is explained better in [engine.md](./engine.md#threads), but what that means for the interop
is that the calling thread needs to borrow your engine. and to do that, it has to wait for
any pending work on the plugin thread to finish.

and the second problem is that JNI is slow. well, it's not *that* slow, but every crossing
requires us to a) marshal all the data, b) forward everything to the ART (or back), c) unmarshal it to process.
when done a bunch of times in a row, it can become a bottleneck.

and since a routine is compiled to bytecode interpreted by the app directly, it avoids all that JNI overhead.
however, since it's interpreted (and beyond that, interpreted **in ART**) it *is* slower than just running
JS directly for CPU-intensive tasks.

so the routines are very much a tradeoff to make hooking hot paths viable at all.

### when to use one

| situation | Use |
| --- | --- |
| hook on a hot method (layout, drawing, message binding, list items) | `inu.xposed.routine` |
| hook that must apply on every call (privacy, security) | `inu.xposed.routine` |
| hook where JS is needed, but only for a few calls | a `filter` routine plus JS phases |
| `defineClass` method called often or off the plugin thread | `inu.jvm.routine` body |
| A `Runnable` that must always run | `inu.jvm.routine` |
| rare callbacks that need plugin APIs (storage, network, UI) | plain JS |

## routine body

the body *looks* like a plain JS function (arrow or regular), with a few quirks explained below

**all** the values inside the routine are Java values (**not** `JavaObject`!), so think of them as if
they were regular JS values, not handles. see [below](#supported-subset) for more details.

> currently the CLI doesn't type them at all, so pretty much everything is `any`. this might change in the future.

### method routines

```ts
inu.jvm.routine(function (a, b) {
  const foo = this.getFoo()
  return foo + a + b
})
```

- `this` is the receiver (Java's `this`, in other words). using `this` requires a `function` expression,
  due to the way JS works (duh).
- the parameters are the actual call's arguments.
- `return`, well, returns the result.

### hook routines

```ts
inu.xposed.routine((ctx) => {
  const foo = ctx.thisObject.getFoo()
  return foo + ctx.args[0] + ctx.args[1]
})
```

conceptually the same thing, but you don't have `this`, and instead have the hook context,
with `thisObject` and `args` members.

operations with the hook context are compiled to their own instructions

## how it builds

the CLI finds routine calls **syntactically**: `inu.jvm.routine(` or `inu.xposed.routine(`
followed by a function expression or arrow. it compiles the body and replaces the call in the
bundle with the compiled program.

so you need write the call exactly like that, these won't compile:
- `const r = inu.jvm.routine; r(() => {...})`
- `const fn = () => {...}; inu.jvm.routine(fn)`

TypeScript syntax is fine, and the CLI will fail to compile the plugin if you use unsupported constructs.

for example, the snippet above compiles to roughly:

```js
const isNumeric = inu.jvm.routine({
  v: 1,
  source: `function (s) {
    return s !== null && s.matches('[0-9]+')
  }`,
  captures: [],
  slots: 1,
  code: [
    ['arg', [0]],
    ['ne', 0, [null]],
    ['setSlot', 0, 1],
    ['jumpIfFalsy', 1, 6],
    ['call', 0, ['matches'], [['[0-9]+']]],
    ['setSlot', 0, 4],
    ['getSlot', 0],
    ['return', 6]
  ],
  tries: []
})
```

the `source` field records the original body. the app ignores it, but it is preserved so that
users can audit the source code more easily (and verify the bytecode matches using `inu verify`).

## supported subset

- `const` and `let`, block scoping, inc. shadowing.
- `if`/`else`, `switch` (with fallthrough)
- `while`, `do`/`while`, `for`, `for (const x of y)`, `break`, `continue`, labels.
- `try`/`catch`/`finally`, `throw`.
- `return` (method routines only).
- member access and calls on Java values: `a.b`, `a[k]`, `a.m(...)`, `a?.b`, `a?.m()`.
- `new C(...)` on a captured class or constructor.
- arithmetic `+ - * / %`, unary `-`, bitwise `& | ^ ~ << >> >>>`.
- comparison `=== !== < <= > >=`, `!`, `&&`, `||`, `??`, `?:`, `instanceof`.
- assignment `=`, compound `+=` etc., `++`, `--`.
- template literals, array literals (they become `Object[]`), `undefined`.
- `inu.jvm.callSuper(cls, self, name, ...args)`
- `inu.jvm.getSuper(this).name(...args)`.
  - pretty much the same as above, it also compiles to basically `super.name(...args)`,
    but callSuper may not be available in some cases on the captured `cls`

### (currently) not supported

- functions of any kind inside a routine: nested functions, arrows, callbacks
  (`list.forEach(x => ...)`), classes.
- bare calls: `helper(x)`. only members can be called: `obj.helper(x)`.
- `==`, `!=` (use `===`), `typeof`, `in`, `delete`, `void`, `**`, unary `+`.
- object literals, destructuring, spread, regex literals, tagged templates.
- `var`, `for in`, `with`, `arguments`, `super` (use `callSuper`/`getSuper`), `await`, `yield`.
- async and generator functions
- globals: `console`, `Math`, `JSON`, `inu.ui`, etc.

### semantics that differ from JS

values in a routine are Java values, and members are Java members.

1. **Java members, not JS ones.** For example, `java.lang.String` has `s.length()`, not `s.length`.
  - arrays have some JS-compatible sugar though: `.length` and `[i]` are valid on Java arrays,
    and `for..of` is valid over arrays/`Iterable`-s.
2. **numbers.**
  - arithmetic on two integers is 64-bit and throws on overflow.
  - `/` on integers truncates
  - Вividing by zero throws
  - A floating result that is not finite throws.
  - bitwise operators work on 32 bits when both sides are `int` or narrower, otherwise 64.
3. **`===` compares values** for numbers, strings and booleans (`1 === 1.0` is true), and
   **identity** for everything else. use `.equals()` for Java equality.
4. **`+` concatenates** only when one side is a `String`. `CharSequence` is not a `String` and won't concatenate, call `.toString()` first.
5. **`null` and `undefined` are the same value.** Missing arguments read as `null`.
6. **no coercion.** `<` needs two numbers or two strings.
7. **truthiness is JS-like:** `null`, `false`, `0`, `NaN` and `""` are falsy
8. **overloads resolve at runtime**, the same way `inu.jvm` calls do. the compiler has no Java type information.
9. **captures are snapshots** (see below).

## captures

A routine can use names declared outside it. these are **captures**:

```ts
const LIMIT = 3
const WORDS = ['foo', 'bar']
const countHits = inu.jvm.routine((text) => {
  let hits = 0
  for (let i = 0; i < WORDS.length; i++) {
    if (text.contains(WORDS[i])) hits++
    if (hits >= LIMIT) break
  }
  return `hits: ${hits}`
})
```

- A capture is taken **by value, once**, when the routine is created. later changes in JS are never seen.
- supperted types: scalars (`null`, boolean, number, bigint, string), `Uint8Array`, a Java handle,
  or an array of the them.
- an array capture becomes one `Object[]` shared by every run on every thread. if your routine
  writes into it, that is shared mutable state.
- A captured name must be `const`, an import, or a `let`/parameter that is never reassigned.
- A global (anything not declared in the file) cannot be captured.
- only the bare name is captured. `Foo.BAR` is a live Java static read on the captured `Foo`,
  done on every run. to capture a plain value, bind it first: `const BAR = Foo.getStaticField('BAR')`.

### typing captures

the typings describe JS handles, so TypeScript does not know about Java members on a captured
class. two common fixes:

```ts
const UNDERLINE: number = inu.jvm.cls('android.graphics.Paint').getStaticField('UNDERLINE_TEXT_FLAG')
const Log: any = inu.jvm.cls('android.util.Log')

const task = inu.jvm.routine(() => {
  Log.d('inu', `flag is ${UNDERLINE}`)
})
```

reading a constant once outside is also cheaper than a static read on every run.

## hook routines

in `inu.xposed.routine`, the context parameter (whatever you name it) compiles to direct
operations:

| you write | Meaning |
| --- | --- |
| `ctx.args[i]` | read argument `i` |
| `ctx.args[i] = v` | replace argument `i` (only available in `before`) |
| `ctx.args.length` | argument count |
| `ctx.thisObject`, `ctx.method` | receiver, hooked method |
| `ctx.returnValue`, `ctx.throwable` | the outcome (only available in `after`) |
| `ctx.setReturnValue(v)`, `ctx.setThrowable(t)` | set the result, same rules as [JS hooks](./xposed.md#phases-and-the-context) |

`ctx.extra` does not exist in routines, use a Java object if you need to pass state between phases.

```ts
const TextView = inu.jvm.cls('android.widget.TextView')
const LABEL = 'Inu'
inu.xposed.hookAllOverloads(TextView, 'getText', {
  after: inu.xposed.routine((ctx) => {
    const text = ctx.returnValue
    if (text !== null && text.toString() === 'Telegram') ctx.setReturnValue(LABEL)
  }),
})
```

## `defineClass` bodies and `super`

A method routine can be a `defineClass` body. `this` is the object (or the class, for a static
method). A routine cannot capture the class it is defining, because the class does not exist
yet when the routine is built. so call `super` with `getSuper`:

```ts
const RedUnderlineSpan = inu.jvm.defineClass({
  superclass: inu.jvm.cls('android.text.style.UnderlineSpan'),
  methods: {
    updateDrawState: {
      params: ['android.text.TextPaint'],
      body: inu.jvm.routine(function (paint) {
        inu.jvm.getSuper(this).updateDrawState(paint)
        paint.setColor(0xFFFF0000 | 0)
      }),
    },
  },
})
```

`getSuper` needs `this`, so the body is a `function`, not an arrow.

- `inu.jvm.getSuper(this).method(...args)` calls the superclass implementation of the class the
  routine is bound to. it only works as a direct call like that, only in method routines, and
  only when the routine runs as a `defineClass` body; anywhere else it throws.
- `inu.jvm.callSuper(SomeClass, obj, 'method', ...args)` works in any routine, with a class you
  captured.

## loops, time and limits

loops are allowed, but a routine runs on an app thread, so it is bounded:

- **250 ms per run.** The clock is checked before each Java operation and periodically in loops.
- an abort cannot be caught by your `try`/`catch`, and `finally` does not run for it.
- A Java call already in progress cannot be interrupted. A routine calling something slow is
  only stopped after that call returns.

size limits: 1024 instructions, 256 slots (`let` variables and temporaries), 256 captures
(4096 values once arrays are flattened), 64 `try` regions, 256 call arguments, 1 MB of captures,
512 live routines per plugin. going over a compile-time limit is a build error.

## failure

| where the routine runs | If it throws |
| --- | --- |
| `defineClass` body | the exception reaches the Java caller |
| xposed `filter` | logged, and the hook runs anyway |
| xposed `before`/`after` | logged; the call continues with changes already made |
| plain `Runnable` | the exception reaches whoever called `run()` |

A `Runnable` routine handed to a `Thread` or `Handler` that throws will crash that thread like any
Java code would. wrap its body in `try`/`catch` if it can fail.

`try`/`catch` in a routine catches any Java `Throwable`, including `Error`s, and `catch` gets the
original throwable, not a wrapper.

## verifying a built plugin

anyone can check that a built `.inu.js` really contains what its source says:

```bash
inu verify dist/my-plugin.inu.js
```

for each compiled routine, `inu verify` takes the recorded `source`, compiles it again with the
same compiler, and compares the result with the bytecode in the file. it also checks that the
number of captured values passed matches.

it verifies the routine **body**. it cannot check what the captured values are at runtime: those
come from the surrounding JS, which you still review as normal code.

## troubleshooting

| build error | Fix |
| --- | --- |
| `` `console` is not declared in this file, so it is a global, which a routine cannot capture `` | Routines have no console or other globals. log from JS, or call `android.util.Log` through a captured class. |
| ``a routine can only call a member, such as `object.method(...)` `` | Inline the helper, or make it a Java method (`defineClass`). |
| `a routine cannot hold another function` | No callbacks inside. replace `forEach`/`map` with `for of`. |
| `` `x` is assigned after it is declared ... `` | Captures are snapshots. make it `const`, or pass the value as an argument. |
| ``the hook context is read-only, use `ctx.setReturnValue(...)` `` | Use the setter methods. |
| ``a hook routine cannot return a value, use `ctx.setReturnValue(...)` `` | Hook routines set results through `ctx`. |
| `` `==` is not supported, use `===` `` | There is no coercion; use `===`. |
| `object literals are not supported`, `destructuring is not supported` | Use Java objects and plain variables. |

at runtime:

- `routine: a routine body is compiled by @inugram/cli` means the call was not found at build
  time. write `inu.jvm.routine(function ...)` literally, and build with the CLI.
- `routine: execution budget exceeded` means a run took over 250 ms.
- A value "does not match" or "does not take these arguments" error comes from overload
  resolution; see [jvm.md](./jvm.md#overloads).

## more examples

counting with a loop over an `Iterable`:

```ts
const countEmpty = inu.jvm.routine((list) => {
  let n = 0
  for (const s of list) {
    if (s.isEmpty()) n++
  }
  return n
})
```

A hook that clamps an argument and fixes up the object after:

```ts
const View = inu.jvm.cls('android.view.View')
inu.xposed.hookAllOverloads(View, 'setAlpha', {
  before: inu.xposed.routine((ctx) => {
    if (ctx.args[0] < 0.5) ctx.args[0] = 0.5
  }),
  after: inu.xposed.routine((ctx) => {
    try {
      ctx.thisObject.invalidate()
    } catch (e) {
      ctx.setThrowable(e)
    }
  }),
})
```

A `Runnable` that runs on any thread:

```ts
const Log: any = inu.jvm.cls('android.util.Log')
const task = inu.jvm.routine(() => {
  Log.d('inu', 'ran on whatever thread called run()')
})
new (inu.jvm.cls('java.lang.Thread'))(task).call('start')
```
