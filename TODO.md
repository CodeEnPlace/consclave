# Kernel decisions before freeze

1. [x] Define one primitive registry. Move derived operations into Lisp.
   - [x] Implement name-only dispatch per `eval.namespace`. Property-test fixed names and scopes across varying operand counts and shapes, including same-named fallback traps, variadics, partial application and effect inspection.
   - [x] Specify evaluated arguments, raw syntax and effects. Which forms expand as native macros? Which require evaluator control?
   - [x] Sequence in the current scope with `do`. Remove `begin`; migrate disposable scopes to `((fn () …))`.
   - [x] Remove `first` and `last`; use `get` at 0 and -1. Default missing keys and indexes to `()`. Add native `len` for maps and lists.
   - [x] Rename `assoc` to `set`. Add `get-deep` and `set-deep` over key/index paths; preserve list-valued keys and entry locks.
   - [x] Move `filter` and short-circuiting `find` into Lisp. Verify long lists, effects, evaluation order and lazy fallback.
2. [x] Correct inferer tool handling.
   - [x] Keep `read` as the native Lisp parser.
   - [x] Keep settled Lisp tool results as values through transcript insertion and size limiting.
   - [x] Render transcript values directly in the TUI.
   - [x] Print tool results at the provider API boundary when text is required.
3. [x] Limit tool results in the inferer before transcript insertion.
   - [x] Test a call returning `minds` with several full transcripts.
   - [x] Limit printed Unicode characters with `minds/max-lisp-chars`. Replace whole depths with archive lookups.
   - [x] Recover original values after root changes and handle computed values without paths.
   - [x] Distinguish generated lookups from identical literal lists.
4. [x] Represent functions and macros as structural procedure lists with lexical values substituted.
   - [x] Return the procedure itself from `uneval`. Test structural equality, lexical captures, partial application and late-bound globals.
5. [ ] Choose a performance escape hatch.
   - [ ] Profile numeric and string workloads. Accelerate stock Lisp functions only while their definitions match. Compare externals with pure user-supplied WASM identified by blob and export.
   - [ ] For WASM, settle the value ABI, determinism, imports, fuel, memory limits and traps.
6. [ ] Standardize wire envelopes across clients and externals.
   - [ ] Distinguish samples, final values and faults immediately. Decide whose identity reaches a remote callee.
7. [ ] Define the portable snapshot as data.
   - [ ] Replace snapshot-only forms such as `ref`, or justify each. Restore captures, sharing, locks and interrupted calls without executing Lisp.
8. [ ] Choose durable storage independently of the in-memory root.
   - [ ] Compare full checkpoints, an append-only log with checkpoints, and SQLite transactions. Define crash boundaries and recover without replaying external effects.
9. [ ] Set runtime invariants. Until freeze, target the current kernel only. Add deployment migrations only on explicit request.
   - [ ] Keep cheap root copies for [isolated reads](crates/clave-lang/tests/threads.rs#L52) and tentative writes. Reject stale writes. Pending aliases share live samples.
10. [ ] Freeze the agreed kernel as the reference model.
   - [ ] Differential state-machine PBT against the optimized kernel. Generate calls, conflicts, samples and restarts. Compare observable results, state and effects.
11. [ ] Extend model tests and optimize the kernel.
   - [ ] Make model reader/writer stack bytes and evaluation depth configurable for larger PBT cases.
   - [ ] Fast-path list and map equality in the optimized kernel.
   - [ ] Reuse `im::Vector::ptr_eq` and `im::OrdMap::ptr_eq`. Maps require shared entries and owners. Otherwise retain structural comparison.
   - [ ] PBT against model equality and ordering with shared, separately allocated, edited and differently locked values.
12. [ ] Spawn minds through an external mutation served by the inference process.
   - [ ] Accept the child's initial provider, model and thinking level. Before creation, verify the tuple is at or below the requesting mind's effective configuration using the catalog order.
   - [ ] Identify the requesting mind by its authenticated iroh public key. Extend the external invocation envelope from step 6 to carry the kernel-verified caller key if needed.
