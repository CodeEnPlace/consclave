# Clave

Clave is a Lisp-1 with persistent collections, late-bound globals, macros, and an asynchronous Rust host interface.

```sh
cargo build --release --bin clave
./target/release/clave --prelude prelude.clave --script examples/countdown.clave
# 50005000
```

Each file contains one expression. Repeat `--script` to run files in order with a shared top-level scope. The CLI prints the last result. A direct top-level `let` binds names for the next file. Use `do` for multiple expressions in a local scope.

```lisp
(do
  (let points (string->list "猫"))
  (? (get points 0) (fn (codepoint) (ok codepoint))))
; (ok 29483)
```

Use `clave_core::Session::submit` to evaluate one form at a time from Rust. It commits scope changes on success and returns a tagged Clave error on abort. To load the supplied prelude, submit `clave_core::PRELUDE` first.

To round-trip a value from Rust, call `clave_core::write_source(&value)` and pass the text to `clave_core::load_source(&destination_scope, &text)`. Register the same host binding names in the destination. The writer can save an External without sampling it.

Use the [language guide and quick reference](docs/spec/clave.md) for syntax, examples, and primitive contracts. The [engine specification](docs/spec/engine.md) covers embedding, transactions, tail calls, and garbage collection. Both retain Tracey rule IDs and mark draft decisions with **Review**.

To retain a global named `score` when you call `(gc)`, evaluate `(let next-registry (set prelude 'score 'score))`, then `(let prelude next-registry)` as the next top-level form. The separate forms let the first expression read the existing registry before the second rebinds its name.
