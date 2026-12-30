# Rust WASM guests

`(wasm/call module "export" args)` calls a pure function in a WebAssembly blob. Upload the compiled module to the kernel, bind its returned blob handle in Lisp, and use the Rust function name to select an export.

```rust
#[clave::export]
fn grep(text: &str, needle: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.contains(needle))
        .map(str::to_owned)
        .collect()
}
```

Make your guest a `cdylib`, add `clave = { package = "clave-wasm", path = "…/crates/clave-wasm" }` under dependencies, and build for `wasm32-unknown-unknown`. To build and upload this repository’s [multi-export guest](examples/guest.rs) with its pinned Rust toolchain, run from the repository root:

```sh
cargo build --locked --release -p clave-wasm --example guest --target wasm32-unknown-unknown
cargo run -p clave-kernel-bin -- blob-put PEER target/wasm32-unknown-unknown/release/examples/guest.wasm
```

Bind the handle printed by `blob-put` to `module`. One blob supplies both functions:

```lisp
(let grep (fn (needle text) (wasm/call module "grep" (list text needle))))
(let ferns (grep "fern"))
(ferns "ash\nfern\nfern")                 ; ("fern" "fern")
(wasm/call module "collatz" (list 27))    ; 111
```

Arity and Rust conversion checks happen in the generated wrapper. A Lisp string can bind to a borrowed `&str`, a list can return from `Vec<T>`, and `clave::Value` accepts arbitrary supported data. Integer arguments must be integral and representable in the chosen Rust type, and integer results must be exactly representable as Lisp numbers. Return `Result<T, E>` with a displayable error to raise a Lisp fault. Returned lists and maps are data. Calling an export never evaluates the returned value as a new form.

## Buffer ABI v1

Guests export a single linear memory named `memory`, an allocator `__clave_alloc_v1(byte_count: i32) -> i32` and each named function with signature `(input_ptr: i32, input_len: i32) -> i64`. The host allocates and fills the request buffer before calling the export. The returned 64-bit word packs the unsigned reply pointer in its high 32 bits and the unsigned length in its low 32 bits. All pointers are byte offsets. Buffers live until the fresh instance is dropped.

The request is one encoded Lisp list. A success reply starts with byte 0 and one encoded Lisp value. A fault reply starts with byte 1 followed by its UTF-8 message. Value encoding is recursive. Lengths and counts use unsigned LEB128. A map entry encodes its key followed by its value.

| Tag byte | Payload |
|---|---|
| 0 | IEEE 754 binary64, little endian |
| 1 | Symbol, byte length followed by UTF-8 |
| 2 | String, byte length followed by UTF-8 |
| 3 | List, element count followed by values |
| 4 | Map, entry count followed by key/value pairs |
| 5 | Eight raw blob-ID bytes |

The module must exist in the local verified blob store. Each call runs in a fresh instance without imports and with bounded fuel and memory. The current kernel caps modules at 2 MiB, linear memory at 64 MiB and execution at 100 million fuel units per call. A value buffer may contain up to 8 MiB, 131,072 nodes and 128 nested levels below its root. Guest state disappears when the call finishes. Compiled code can be reused. [Kernel contract](../../docs/spec/engine.md)
