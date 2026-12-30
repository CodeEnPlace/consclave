# Clave kernel

## Endpoint and state

r[server.session]
Clients connected to one kernel share a Lisp root. Each acts under its authenticated iroh endpoint ID. Evaluation and subscriptions work with no inference process connected. While the kernel serves a state directory, a second kernel cannot open it for writing.

r[kernel.evaluation-stack]
The serving kernel gives mutation evaluation and each reader thread a 32 MiB stack. A request that reaches the language nesting limit returns a fault, and the kernel remains available for subsequent requests.

r[kernel.initial]
A fresh kernel starts with its native primitives and stock Lisp bindings for `filter` and `find`. On restart, clients see the bindings in the saved root, including any library they installed.

r[server.durability]
The kernel checks for changed state, external samples or a new UTC hour every two seconds. Each completed save atomically replaces `state.clave`. Shutdown attempts one final save. A failed dump leaves the previous checkpoint available and the running kernel retries at the next tick. After a crash, changes since the last save can be lost.

r[server.retention]
The first snapshot saved in each UTC hour remains available at `hourly/<epoch-hour>.clave`. Subsequent saves in that hour leave it intact.

r[server.recovery]
A kernel with invalid saved state refuses to serve it. An invalid archive or a replay error leaves the file in place.

r[volatile.publication]
Other clients can read a published binding while its mutation awaits a pending result. A suspended writer whose changes depend on a superseded root fails to commit. Its effects do not repeat.

## Primitive bindings

r[wasm.call]
`(wasm/call module export args)` is a pure primitive. The kernel evaluates its three operands, loads the locally stored, verified WebAssembly blob, calls the named string export with the supplied list, and returns a Lisp value. Each call gets a fresh, import-free instance with bounded compilation input, memory, tables and fuel. A module may expose multiple functions. Unknown exports, invalid signatures, guest errors, traps, resource exhaustion and invalid arguments or results raise Lisp faults. The Rust guest attribute `#[clave::export]` uses the function name as the export name and converts arguments and results at the guest boundary. The ABI carries numbers, symbols, strings, lists, unlocked maps and blob IDs, preserving arbitrary map key types. Runtime-only values and protected map entries cannot cross. [Guest API and buffer format](../../crates/clave-wasm/README.md)

r[primitive.number]
`+` sums its numeric arguments and `*` multiplies them. Their empty results compare equal to zero and one respectively. With one number, `-` negates it. With more, it subtracts the rest from the first in order. Nonnumeric arguments fault.

r[builtin.logic]
`=` tests equality and `<` tests strict ordering. Both take exactly two values of any kinds and return a boolean according to Clave’s total value order.

r[primitive.list]
`list` returns its arguments in order. `cons` prepends an element. `rest` returns the tail, including an empty list for empty input. `concat` joins lists in order without demanding their elements.

r[primitive.collection]
`get` returns the value at an object key, including a list-valued key. A missing key returns the optional fallback or `()`. `set` produces a new object with the requested binding. `len` counts list elements or map entries. `keys` returns map keys in ascending order. `get-deep` walks a list of keys or indexes; any missing step returns its optional fallback or `()`. `set-deep` replaces the leaf via `set` and requires existing intermediate collections. An empty path selects or replaces the root. Replacement preserves locked descendants, and updating a path requires authority over all its locked ancestors.

r[primitive.list-access]
On lists, `get` reads and `set` replaces an element by integer index. Zero selects the first and −1 the last. Out-of-range reads return the optional fallback or `()`; out-of-range writes and noninteger indexes fault. `append` adds one element at the end. Collection operations leave unrelated elements undemanded.

r[primitive.serialization]
`read` turns a string containing one form into data and faults on invalid input. `print` returns a value’s printed representation as a string.

## Executable archives

r[archive.dump]
A dump is a pretty-printed UTF-8 `(do …)` program written using ordinary Clave forms. Replaying on a fresh stock root reconstructs the bindings, including procedure bodies, locked entries, their owners and native overrides. Replay evaluates the program locally with offline administrative authority and no external host. Structural equality is the round-trip contract for the recoverable root. Object identity may change.

r[writer.source]
The writer indents nested expressions and writes literal newlines within multiline strings, preserving every character. Repeated structures can be named using ordinary Lisp bindings. For example:

```lisp
(do
  (let rate 2)
  (let scale (proc (x) (* x rate))))
```

r[snapshot.values]
Quoted symbols and lists retain their data interpretation, including map keys. Ordinary external constructors rebuild handles by service key. Blob literals identify bytes held separately in the blob store. An archive that cannot represent its input faithfully fails before replacing the previous dump. The writer permits 256 levels below a binding value; projected map keys must remain distinct and the resulting program must fit the ordinary reader’s nesting limit.

r[writer.host-symbol]
Evaluation on fresh stock bindings can recover a native under its original name. The dump recreates native aliases even when the original name was rebound in the saved root.

r[writer.closures]
Procedures, macros and partial applications retain their stored source and captured values. Free global references stay symbolic and track subsequent changes to those bindings.

r[writer.identity]
Procedure equality and ordering after restart follow their list contents. Equal procedures address the same map key.

r[volatile.snapshot]
A settled invocation is represented by its final value. A failed invocation becomes ordinary `(error "diagnostic")` data, and a still-sampling one becomes `(error "interrupted by archive")` data. Replay never invokes the provider.

## Blob storage and transfer

r[blob.store]
A blob’s ID is the first eight bytes of its BLAKE3 digest. Equal content has the same ID. Reads and uploads reject mismatched bytes. Subsequent uploads cannot replace stored content at an existing ID.

r[blob.sources]
A kernel missing a blob can fetch it from a known authenticated source other than itself or the requester. Once a verified fetch completes, the blob remains available after the source disconnects.

r[primitive.fresh-id]
A mutation can call (fresh-id) to generate a random eight-character lowercase alphanumeric string. Read-only evaluation cannot generate IDs.

r[primitive.clock]
A mutation can read the current Unix timestamp in milliseconds with (now-ms). Read-only evaluation cannot sample the clock.

r[primitive.text]
`string->list` returns a string’s Unicode scalar values as integers in order. `list->string` performs the inverse. Fractions, surrogates, out-of-range numbers and nonnumeric elements fault. `type-of` returns a value’s kind without inspecting its children.
