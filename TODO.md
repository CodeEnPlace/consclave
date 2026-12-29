# Kernel decisions before freeze

1. [ ] Define one primitive registry. Move derived operations into Lisp.
   - [ ] Specify evaluated arguments, raw syntax and effects. Which forms expand as native macros? Which require evaluator control?
   - [ ] Sequence in the current scope with `do`. Remove `begin`; migrate disposable scopes to `((fn () …))`.
   - [ ] Remove `first` and `last`; use `get` at 0 and -1. Default missing keys and indexes to `()`. Add native `len` for maps and lists.
   - [ ] Rename `assoc` to `set`. Add `get-deep` and `set-deep` over key/index paths; preserve list-valued keys and entry locks.
   - [ ] Move `filter` into Lisp. Check long lists, predicate effects and evaluation order.
   - [ ] Keep `read`. Store every successful Lisp tool result as its original value in the inference transcript. Render it directly in the TUI; print at the provider API boundary when text is required.
     - [ ] Design a general result-size limit before transcript insertion. Test a call returning `minds` with several full transcripts.
     - [ ] Explore a printed-byte budget and replacing oversized subtrees with lookup forms such as `(get-deep minds '(ID index))`. Define recovery of the original value after root changes, for computed values without paths, and for literal lists resembling lookups.
2. [ ] Define functions as Lisp source plus lexical captures.
   - [ ] Decide what `uneval` returns. Test equal source with different captures, identity, partial application and late-bound globals.
3. [ ] Choose a performance escape hatch.
   - [ ] Profile numeric and string workloads. Accelerate stock Lisp functions only while their definitions match. Compare externals with pure user-supplied WASM identified by blob and export.
   - [ ] For WASM, settle the value ABI, determinism, imports, fuel, memory limits and traps.
4. [ ] Standardize wire envelopes across clients and externals.
   - [ ] Distinguish samples, final values and faults immediately. Decide whose identity reaches a remote callee.
5. [ ] Define the portable snapshot as data.
   - [ ] Replace snapshot-only forms such as `ref`, or justify each. Restore captures, sharing, locks and interrupted calls without executing Lisp.
6. [ ] Choose durable storage independently of the in-memory root.
   - [ ] Compare full checkpoints, an append-only log with checkpoints, and SQLite transactions. Define crash boundaries and recover without replaying external effects.
7. [ ] Set runtime invariants. Compatibility can break until freeze.
   - [ ] Keep cheap root copies for [isolated reads](crates/clave-lang/tests/threads.rs#L52) and tentative writes. Reject stale writes. Pending aliases share live samples.
8. [ ] Freeze the agreed kernel as the reference model.
   - [ ] Differential state-machine PBT against the optimized kernel. Generate calls, conflicts, samples and restarts. Compare observable results, state and effects.
9. [ ] Extend model tests and optimize the kernel.
   - [ ] Make model reader/writer stack bytes and evaluation depth configurable for larger PBT cases.
   - [ ] Fast-path list and map equality in the optimized kernel.
   - [ ] Reuse `im::Vector::ptr_eq` and `im::OrdMap::ptr_eq`. Maps require shared entries and owners. Otherwise retain structural comparison.
   - [ ] PBT against model equality and ordering with shared, separately allocated, edited and differently locked values.
