<!-- SPDX-License-Identifier: MIT -->
# bathys-runtime

The plugin runtime of SPEC §5.2: QuickJS (rquickjs 0.9, quickjs-ng) running one plugin's bundled
`main.js`, talking to hostd over stdin/stdout, one JSON object per line (≤ 1 MiB).

```
cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm   # shipping: runtime.wasm
cargo test  -p bathys-runtime                                                   # native tests (+ wasm tests if the artifact exists)
```

The wasm artifact is `target/wasm32-wasip1/release-wasm/bathys-runtime.wasm`; install it as
`$prefix/share/bathysphere/runtime.wasm`. The C toolchain for wasm32-wasip1 comes from
`.cargo/config.toml` (`CC_wasm32_wasip1` etc.).

## For hosts (hostd, bathys-sandbox, fake hosts)

- Args: `--plugin-dir <dir>` (default `/plugin`). No environment is read.
- First line must be `init`. Optional extra field `memoryLimitMb` (16..=4096, default 64): the sandbox's
  linear-memory cap; the QuickJS heap gets that minus 8 MiB. `steamLanguage` (v1.1) is passed to
  `__bathys.steamLanguage` when present.
- Calls made while `main.js` evaluates (top-level code, top-level `await`) arrive before `ready`:
  answer calls from the first line on. Invokes sent before `ready` are queued and run after it.
- (Phase D, §5.5) `part` lines for a pending call join in order into the value of the `result` that follows
  (with `"v":null`): a `backend.call` result over the inline rule, up to 16 MiB (`MAX_PARTS_BYTES`). A part for
  no pending call is logged and dropped; one that takes the joined text over 16 MiB fails the call with
  `EQUOTA` (the rest of it is dropped), and joined text that would nest the result line past 128 levels fails it
  with `EINVAL`.
- After `ready` the runtime writes one `debug` log line with start-up time and heap use.
- Unknown host message types and malformed lines are logged and skipped; over-long lines likewise.
- Exit codes: 0 shutdown/EOF, 2 usage, 3 bad init, 4 `main.js` failed to load, 5 out of memory,
  6 internal. Every crash writes a final `{"t":"log","level":"error","msg":"runtime: <kind>: …"}` and
  `BATHYS-CRASH <kind> <message>` on stderr: one line (line breaks become ` | `, other control
  characters spaces) of at most 4 KiB, since a thrown message is plugin text. A wasm trap is the
  sandbox's `BATHYS-TRAP`, exit 70.
- Recursion is a catchable `RangeError` on wasm32 too. QuickJS-ng turns its stack check off on WASI,
  so runaway recursion used to run the 512 KiB shadow stack out and trap the whole sandbox;
  `src/stack.rs` locates `JSRuntime.stack_limit` (rquickjs pinned to 0.9.0, verified with two
  sentinels at start) and sets it 96 KiB above the bottom of the shadow stack. If the check fails the
  runtime logs a warning and recursion still traps.
- `JSON.parse` nests at most 1,000 levels (`JSON_PARSE_MAX_DEPTH`) and throws a `SyntaxError` for
  deeper texts. QuickJS's JSON parser recurses on the wasm stack, out of reach of the stack check,
  so a deep body from a server would otherwise trap the sandbox. A structure the plugin builds
  itself deeper than about 10,000 levels still traps in `JSON.stringify`.
- A protocol line nests at most 128 arrays and objects, envelope included (§5.2,
  `bathys_proto::rpc::MAX_JSON_DEPTH`), in both directions. The runtime never writes a deeper one:
  a `call` rejects with `EINVAL` and nothing is sent, a `reply` becomes an `EPLUGIN` error reply, and
  a `tree` is dropped with a `warn` log line and `pushTree` throws a `RangeError` with code `EINVAL`,
  as for a line over 1 MiB. A deeper host line
  settles its call with `EINVAL`, gets an `EINVAL` reply when it is an invoke, ends the runtime when
  it is `init` (exit 3), and is otherwise logged and ignored.
- At most 1,000 active timers (§5.2): the 1,001st `setTimeout`/`setInterval` throws a `RangeError`
  with code `EQUOTA` instead of sending a protocol violation.
- Memory: every QuickJS allocation is counted with 16 bytes of allocator overhead, and
  `TextEncoder.encode` results are copies in the QuickJS heap, so heaps of small objects and retained
  encoder buffers end in the clean out-of-memory exit 5, not an allocation abort. The buffers the
  natives build outside the QuickJS heap (`atob`, `btoa`, `TextEncoder`, `TextDecoder`, `URL`,
  `URLSearchParams`) are reserved with `try_reserve_exact`; when one cannot be allocated the runtime
  ends with the same exit 5. The `url` crate allocates infallibly, and how much it needs depends on
  the input (a percent-encoded path grows by doubling, an IDNA host takes four bytes per character),
  so the runtime binary's global allocator ends the runtime with exit 5 (`BATHYS-CRASH oom`) when an
  allocation fails inside a call into it, instead of letting the instance abort.

## Inside the plugin

`__bathys` (frozen: `version`, `api`, `manifest`, `layers`, `locale`, `steamLanguage?`, `call`,
`onInvoke`, `pushTree(surface, id, tree, inst?)`, `log`), `console`, timers, `queueMicrotask`,
`TextEncoder`/`TextDecoder`, `atob`/`btoa`, `structuredClone`, `URL`/`URLSearchParams` (the `url`
crate, WHATWG). `pushTree` needs the surface instance from `render` for panels, game-page sections and
Quick Access tabs, and takes none for `modal` (§5.2 v1.1). No `Intl`, `eval`, `Function`
constructors, `import()` or module loader: the plugin's context has no parser at all (code is compiled
to bytecode in a separate context first). Rejected invokes reply with `err.code` when it is a §5.2
code, else `EPLUGIN`; invokes that return nothing reply `{}`.

What plugin code cannot do (tests/hostile.rs):
- change an envelope: every value that goes into a line (ids, `ms`, surfaces, codes) is computed
  with intrinsics the prelude captured before `main.js` ran, so replacing `Math.trunc`, `Number`,
  `Map`/`Set`/`String` methods, `JSON.stringify` or `Reflect.apply` changes nothing on the wire; and
  `native.write` refuses a line holding a raw control character, so one write is one line;
- see the prelude's closures: quickjs-ng's `Error.prepareStackTrace` call sites returned strict-mode
  functions, so the hook is replaced by an inert property (readable and writable, never called);
- reach `native` or the event-loop hooks by walking the object graph from `globalThis`.

## Tests

- `tests/protocol.rs`, `tests/confinement.rs`, `tests/globals.rs`: a Rust fake host
  (`tests/common`) drives the binary and decodes every line with bathys-proto.
- `tests/sdk.rs`: plugins built with `@bathysphere/sdk` (bundles in `tests/fixtures/*/main.js`, made by
  `node crates/bathys-runtime/tests/fixtures/build.mjs`; `--check` verifies them) against the SDK's own
  expectations and its Node-rendered fixtures in `schemas/fixtures/`.
- `tests/wasm.rs`: the same flows on `runtime.wasm` under Node's WASI (`tests/wasm-host.mjs`).
- `tests/fixtures/wpt/url-cases.json`: WPT URL cases (`extract.py` documents the source).
