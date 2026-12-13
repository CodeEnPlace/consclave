# Evaluator contracts

Rules marked **Review** resolve evaluator decisions from the language specification.

## Transactions and binding groups

r[eval.transaction]
**Review.** `evaluate` returns the next scope and value on success, or a `Fault` carrying the reason on abort. The host can retain its entry scope, which keeps the same root object on abort. Host bindings are installed at the root through `Scope::with_binding` with the same lock checks as `let`. External reads can have host side effects, and an abort rolls back Clave bindings only.

r[eval.forward-context]
**Review.** `let` reserves all group names in the innermost frame before evaluating initializers in declaration order. A reference to an unevaluated initializer forces it once. When the force crosses into the group from a function frame, it evaluates with the group's declaration locals, recursive bindings and current root. A map returned while another group is initializing includes the bindings available at that point, with pending names included once initialized.

r[eval.recursive-storage]
**Review.** Captured recursive bindings remain available to an escaping closure or a collection that contains one. A dead local recursive group releases its captured values and preserves structural sharing while storing and returning collections.

r[eval.lock-frame]
**Review.** `(lock key)` takes an unevaluated symbol, returns it, and protects that name in the innermost frame. A lock can reserve an absent name. A local lock expires with its frame. A root lock survives collection, even if the protected binding is removed.

r[eval.external-fault]
**Review.** A resolver failure aborts evaluation using the resolver's fault reason. Reading an externally supplied value does not commit binding updates by a nested resolver evaluation.

## Function and form semantics

r[eval.parameter-validation]
**Review.** A `fn` or `macro` takes a parameter list and one or more body forms. Parameter names are distinct symbols. Required names precede optional `(name default)` pairs. A rest marker `&`, if present, is followed by exactly one final name.

r[eval.conditions]
**Review.** `cond` takes any number of `(condition expression)` pairs. Only `false` is false in a condition. If no clause matches, `cond` returns the empty list. Condition evaluation threads binding changes into each subsequent condition and the selected expression.

r[eval.quasiquote]
**Review.** `(quasiquote template)` preserves its template except at the matching `(unquote form)` and `(unquote-splicing form)` positions. A nested `quasiquote` adds one level of quoting, and a nested unquote or splice removes one level. Splicing at the matching level requires a list result and a position within a template list. Template lists are visited left to right. Template maps are visited in key order, keys before their values. If transformed map keys collide, the later visited entry wins. Each interpolation receives the scope returned by the preceding interpolation.

r[eval.macro-scope]
**Review.** Macro bodies use their captured locals and the current root, with raw operand forms bound as parameters. A completed macro expansion is evaluated in the caller's scope. A partial macro retains raw forms and defers expansion until it receives all required operands.

r[eval.tail-positions]
**Review.** The final body form, a selected `cond` expression, a macro's expansion, the form executed by `eval`, and the call made by `apply` preserve tail position. The trampoline replaces the active function frame on a tail call and retains the original caller's return scope. Mutual calls have the same bounded host stack usage as self calls. Operand evaluation, default evaluation and preceding body forms need their own continuations.

## Metaprogramming

r[eval.eval]
**Review.** `(eval form)` evaluates one operand, then evaluates the resulting form in the scope returned by the operand evaluation.

r[eval.apply]
**Review.** `(apply operator operands)` evaluates its two operands in order. The second produces a list. An ordinary function receives its elements as argument values. A macro receives them as forms. Other natives receive each element wrapped as a `quote` form, preserving their raw-form calling convention. The native `eval` and `apply` operations can be aliased and retain their tail behavior.

r[eval.macroexpand]
**Review.** `(macroexpand form)` evaluates one operand, then repeatedly expands its outermost macro call without evaluating the resulting form. Recognition uses a leading literal symbol bound directly to a macro, and respects the reserved operator positions of the special forms. A partial macro is returned as a function. The evaluator and `macroexpand` abort after exceeding 256 expansions in one expansion chain. Entering an ordinary function resets the evaluator's expansion count.

r[eval.gensym]
**Review.** `(gensym)` creates a symbol with prefix `g`. `(gensym prefix)` takes a string prefix. Each generated symbol has a fresh opaque process-local identity, including when independent or divergent roots use the same prefix. Identity allocation has no effect on the root and its numeric sequence has no language-level meaning. Generated names use a reserved leading U+0000, which the reader and `string->symbol` reject. Printing a generated symbol produces diagnostic data.

## Global collection

r[eval.gc-registry]
**Review.** The initial root binds `prelude` to an empty map. `(gc)` is intrinsic and returns the empty list. It requires a map in the root's `prelude` binding and aborts otherwise. Collection retains the registry and traces symbol names in its reachable values, including code, defaults, captured data, and both map keys and values. In-progress global binding groups are protected during their initialization. Active function frames and host objects are outside the registry's reachability roots. An earlier retained root keeps all its original bindings.
