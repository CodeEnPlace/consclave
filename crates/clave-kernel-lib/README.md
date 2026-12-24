# Clave kernel

Start a kernel in its own directory. The first stdout line gives its iroh public key and a direct address. Use that line as PEER. A bare public key uses iroh discovery.

```sh
cargo run -p clave-kernel-bin -- serve ./kernel-data
cargo run -p clave-kernel-bin -- --identity ./alice.key eval PEER '(let count 7)'
cargo run -p clave-kernel-bin -- watch PEER 'count'
```

For the three Lisp request modes, build `cargo build --bin clave-repl` and export `CLAVE_PEER` with the kernel's printed address. Set `CLAVE_IDENTITY` to a private key file to keep the same authenticated caller across commands.

```sh
clave-repl mutation '(let count 1)'
clave-repl query '(+ count 1)'
clave-repl subscription 'count'
```

A query returns once. A subscription prints the initial value and each changed result until interrupted. Both reject reached mutations, including local bindings. Errors go to stderr with a nonzero exit status.

Launch the echo provider in a separate terminal.

```sh
cargo run -p clave-kernel-lib --example echo -- PEER ./echo.key
cargo run -p clave-kernel-bin -- eval PEER '(echo 42 "hello")'
```

The reply is `(42 "hello")`. Use `--identity FILE` to keep a client's key across runs. The server keeps its own identity in `identity.key`. Set the admin explicitly with `serve DIRECTORY --admin PUBLIC_KEY`. Ctrl-C flushes the current root and closes the endpoint.

The kernel starts with arithmetic, comparison, list, object, source-text and external-constructor natives. See the [binding table](src/natives.rs) and the [language definition](../clave-lang/README.md). A common way to install a function is `(begin (let f (fn (x) (+ x 1))) 'ok)`. This returns a plain acknowledgement. A normal evaluation publishes bindings before waiting for the final external sample. If a suspended writer observes a concurrent root change, its commit fails and its effects are never automatically replayed.

## External providers

The [echo process](examples/echo.rs) is a complete attachable query. Register on an authenticated connection with `AttachQuery` or `AttachMutation` and a plain list such as `(echo "tools" "echo")`. The kernel binds the name to the authenticated peer key and path. It opens reverse streams on that connection. A provider accepting direct connections can also serve the same ALPN at its persistent identity. Explicit handles use `(external-query "PUBLIC_KEY" '("tools" "echo"))` and `external-mutation`. A path on the kernel’s own identity resolves through its root.

The wire ALPN is `clave-kernel/1`. One bidirectional stream carries one request. Its first byte selects the [operation](src/wire.rs), followed by payload bytes through FIN. An evaluation carries one UTF-8 S-expression. A call carries `(path arguments)`, both lists. The provider receives distinct query and mutation operation codes. Each response frame starts with a tag (0 sample, 1 final, 2 fault), a four-byte big-endian length and payload bytes. Samples and successful Lisp results are plain S-expressions. Faults are UTF-8 text. S-expression requests and individual frames have a 64 MiB limit. Blob uploads stream raw bytes through FIN; downloads stream binary chunks followed by a final frame. Blob size is independent of the form limit.

A provider can send any number of samples, then a terminal value or fault. Aliases share the pending call. A subscription emits changed samples. Subscriptions reject mutations even when reached through a closure. An explicit `peek` stops at the first impure callable and returns the call syntax. The provider is responsible for honoring a query's promise. Plain list replies remain data.

## Blobs

```sh
cargo run -p clave-kernel-bin -- blob-put PEER ./image.png
cargo run -p clave-kernel-bin -- blob-get PEER '#blob:0123456789abcdef' ./copy.png
```

Use the handle printed by the upload in the second command. It contains the first eight bytes of the BLAKE3 digest. Plain messages and snapshots carry the handle. A kernel records which peers supplied each handle, fetches missing bytes on first read, verifies the digest, and caches them under `blobs/`. Duplicate bytes reuse the existing file. A different payload with the same ID cannot replace it.

## State format

`state.clave` is UTF-8 containing one S-expression. The kernel atomically replaces it in the background, checking for changes every two seconds, and writes an independent hourly copy. A crash can lose changes since the last completed save. No other process can open the same kernel directory for writing while it is serving.

A plain root object can be written directly. The portable shared-object form is `(restore-value (definition...) root-expression)`. `(ref n)` names zero-based table entry `n`; references may point forward or backward. Each reference reconstructs the same value. The loader resolves dependencies and rejects cycles and missing references. It interprets snapshot tags without executing callbacks or Lisp.

| Definition | Contents |
| --- | --- |
| `(list expr...)` | Ordered elements. |
| `(map key value ...)` | Alternating key and value expressions. |
| `(locked-map (map ...) (key "owner" ...))` | An object plus entry ownership, with full iroh public keys. |
| `(closure rank code frames ())` | Function ordering identity, an expression containing function or macro source, and captured binding frames. Partial applications use ordinary closures. |
| `(external-query "peer" ("path" ...))`, `external-mutation` | Persisted remote handle. |
| `(fault "reason")` | Terminal failure. An unfinished external saves as an interruption fault. Restart never reissues the call. |

Expressions include literal data, quoted symbols or forms, native names and references. Blob literals use `#blob:` followed by sixteen hexadecimal digits. A symbol resembling a blob literal prints between vertical bars. The saved root contains the installed library and its bindings, including native references. Restart restores that root exactly.
