# Clave kernel

Start a kernel in its own directory. The first stdout line gives its iroh public key and a direct address. Use that line as PEER. A bare public key uses iroh discovery.

To use a private home relay, start the kernel with `clave-kernel-bin serve ./kernel-data --relay-url https://relay.example.org/`. Hands and clients can dial the kernel by public key using iroh discovery. To connect through the kernel’s relay, they must be able to reach it and its access policy must admit them. Set their home relay only if they need one of their own. On the kernel, hand and REPL, `--relay-url` takes precedence over `CLAVE_RELAY_URL`. With both unset, iroh uses its default public relays. Endpoints still try direct UDP.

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

The reply is `(42 "hello")`. Use `--identity FILE` to keep a client's key across runs. The server keeps its own identity in `identity.key`. Ctrl-C flushes the current root and closes the endpoint.

Administrators are the public keys in the global `clave/admin-keys` list. To initialize it, send a mutation such as `(let clave/admin-keys '("PUBLIC_KEY_HEX"))`, replacing the placeholder with a full iroh public key. The first authenticated caller to bind it creates its lock. Members can override ordinary locks and replace the registry with a list of distinct hex public keys. Removing a key revokes its membership immediately. An empty list freezes registry updates. The original writer remains visible through `clave/locked-by`; registry edits require current membership.

Snapshots persist the registry and its lock. A saved root without the registry starts with no administrators. If an older snapshot has an unlocked binding named `clave/admin-keys`, startup rejects it. Rename that binding in the offline snapshot before initializing the registry.

The kernel starts with arithmetic, comparison, list, object, source-text and external-constructor natives. See the [primitive registry](../clave-lang/src/registry.rs) and the [language definition](../clave-lang/README.md). A common way to install a function is `(begin (let f (fn (x) (+ x 1))) 'ok)`. This returns a plain acknowledgement. A normal evaluation publishes bindings before waiting for the final external sample. If a suspended writer observes a concurrent root change, its commit fails and its effects are never automatically replayed.

## External providers

The [echo process](examples/echo.rs) opens one authenticated connection to the kernel and runs an ordinary mutation to bind its external. For example, `(begin (let echo (clave/external-query "PUBLIC_KEY" '("echo"))) true)` registers a query. Use `clave/external-mutation` for a provider with effects. The kernel remembers the authenticated peer’s return connection and opens a fresh bidirectional stream per call. A call addressed to the kernel's own key resolves through its root.

The control ALPN is `clave-kernel/3`. Each stream begins with one mode byte. Client requests use 0 for mutation, 1 for subscription and 8 for query. External invocations have two modes, 128 for mutation and 136 for query. Every following message is one LF-terminated UTF-8 S-expression. Use the Clave printer to escape embedded newlines. A forward request contains its Lisp expression. A reverse invocation contains `(path arguments)`, e.g. `(("echo") ("hello"))`. No FIN is required to start processing. The caller may continue sending the advisory symbol `ping` on its send half to request an updated sample.

A client mutation or query receives one reply, `(ok value)` on success or `(error payload)` on failure. A subscription receives the initial value and each changed value as a bare S-expression on its own line. A literal `(error payload)` sample leaves the stream open. On failure, the kernel sends `(error payload)` followed by FIN. A client may defer an error-shaped sample until the next form confirms it was data or FIN identifies it as a fault.

For a reverse invocation, provider replies are `(volatile value)`, `(final value)` or `(error "reason")`. A provider sends an initial sample or terminal reply, may publish further samples asynchronously, and finishes a live call with a terminal reply. Aliases observe the same stream. Preview requests can prompt a ping; providers can ignore it. A close before the terminal reply faults that invocation without retrying it. Queries and subscriptions reject reached mutations. Returned lists remain plain data. Each control message has a 64 MiB limit.

Blob requests retain their binary framing and streaming limits. Blob-only clients may still dial ALPN `clave-kernel/1`.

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
