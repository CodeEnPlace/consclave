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

The kernel starts with arithmetic, comparison, list, object, source-text and external-constructor natives. See the [primitive registry](../clave-lang/src/registry.rs) and the [language definition](../clave-lang/README.md). A common way to install a function is `(do (let f (fn (x) (+ x 1))) 'ok)`. This returns a plain acknowledgement. A normal evaluation publishes bindings before waiting for the final external sample. If a suspended writer observes a concurrent root change, its commit fails and its effects are never automatically replayed.

## External providers

The [echo process](examples/echo.rs) identifies one service with its own iroh key. It sends `(register)` to the kernel on a unidirectional external-protocol stream and waits for the readiness acknowledgement. A separate caller key publishes `(do (let echo (clave/external-query "SERVICE_KEY")) true)` on the kernel. Use `clave/external-mutation` for services with effects.

A direct request on `clave-kernel/4` carries `(query form)`, `(mutation form)` or `(subscription form)`. The authenticated sender is its caller. The kernel opens an external invocation on the provider’s registered `clave-external/1` connection. Each invocation begins with the initiating caller’s 32-byte key followed by `(query arguments)` or `(mutation arguments)`. For example, calling `(echo 42 "hello")` sends `(query (42 "hello"))` after that key. Each independent request has its own bidirectional stream.

The kernel and providers use the same reply envelopes. For example, `(ok (sample (error "data")))` immediately delivers a successful sample whose value is `(error "data")`. `(ok (final value))` completes the call and `(error reason)` faults it. A preview can prompt `(ping)` on the live invocation. Each control form is self-delimiting and bounded to 64 MiB. Blobs travel as raw bytes on the dedicated binary protocol `clave-kernel/1`. See the [wire contract](../../docs/spec/iroh.md).

## Blobs

```sh
cargo run -p clave-kernel-bin -- blob-put PEER ./image.png
cargo run -p clave-kernel-bin -- blob-get PEER '#blob:0123456789abcdef' ./copy.png
```

Use the handle printed by the upload in the second command. It contains the first eight bytes of the BLAKE3 digest. Plain messages and snapshots carry the handle. A kernel records which peers supplied each handle, fetches missing bytes on first read, verifies the digest, and caches them under `blobs/`. Duplicate bytes reuse the existing file. A different payload with the same ID cannot replace it.

## State format

`state.clave` is UTF-8 containing one S-expression. The kernel atomically replaces it in the background, checking for changes every two seconds, and writes an independent hourly copy. A crash can lose changes since the last completed save. No other process can open the same kernel directory for writing while it is serving.

The archive is a pretty-printed `(do …)` program in ordinary Clave. To recover, stop the kernel, place the chosen archive at `state.clave` and start it with the matching `blobs/` directory. Restart evaluates this trusted local program on fresh stock bindings. The explicit `lock-for` operations restore the original owners. Failed and interrupted calls return as error data. The archive preserves multiline strings literally and free procedure symbols remain late bound.

See the [archive contract](../../docs/spec/engine.md#executable-archives).
