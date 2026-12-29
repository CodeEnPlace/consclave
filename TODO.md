# Kernel decisions before freeze

1. [ ] Set runtime invariants. Compatibility can break until freeze.
   - [ ] Keep cheap root copies for [isolated reads](crates/clave-lang/tests/threads.rs#L52) and tentative writes. Reject stale writes. Pending aliases share live samples.
2. [ ] Define one primitive registry. Move derived operations into Lisp.
   - [ ] Specify evaluated arguments, raw syntax and effects. Which forms expand as native macros? Which require evaluator control?
3. [ ] Define functions as Lisp source plus lexical captures.
   - [ ] Decide what `uneval` returns. Test equal source with different captures, identity, partial application and late-bound globals.
4. [ ] Choose a performance escape hatch.
   - [ ] Profile numeric and string workloads. Accelerate stock Lisp functions only while their definitions match. Compare externals with pure user-supplied WASM identified by blob and export.
   - [ ] For WASM, settle the value ABI, determinism, imports, fuel, memory limits and traps.
5. [ ] Standardize wire envelopes across clients and externals.
   - [ ] Distinguish samples, final values and faults immediately. Decide whose identity reaches a remote callee.
6. [ ] Define the portable snapshot as data.
   - [ ] Replace snapshot-only forms such as `ref`, or justify each. Restore captures, sharing, locks and interrupted calls without executing Lisp.
7. [ ] Choose durable storage independently of the in-memory root.
   - [ ] Compare full checkpoints, an append-only log with checkpoints, and SQLite transactions. Define crash boundaries and recover without replaying external effects.
8. [ ] Freeze the agreed kernel as the reference model.
   - [ ] Differential state-machine PBT against the optimized kernel. Generate calls, conflicts, samples and restarts. Compare observable results, state and effects.
9. [ ] Fast-path list and map equality in the optimized kernel.
   - [ ] Reuse `im::Vector::ptr_eq` and `im::OrdMap::ptr_eq`. Maps require shared entries and owners. Otherwise retain structural comparison.
   - [ ] PBT against model equality and ordering with shared, separately allocated, edited and differently locked values.
