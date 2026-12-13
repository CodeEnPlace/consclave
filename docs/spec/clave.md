# Clave language specification

Draft for design review. Requirement markers identify requested behavior. Questions below record decisions still needed for implementation.

## Execution

r[cli.files]
The `clave` executable must support `clave --prelude prelude.clave --script a.clave --script b.clave`. It must evaluate the prelude first, then the scripts in command-line order. Each file starts with the binding state committed by the preceding file. For example, if separate scripts bind `x` to 1, rebind it to 2, then evaluate `x`, the third script must evaluate to 2.

r[cli.abort]
The CLI must stop at the first aborted evaluation, report its error, and exit nonzero. If A commits and B aborts, the in-memory root at the abort is the one A committed. The CLI must skip C.

r[cli.prelude]
The prelude file must contain exactly one top-level form, evaluated directly in the open top-level scope. A single recursive `let` can install multiple prelude bindings for subsequent scripts.

r[cli.script]
A script must contain exactly one top-level form. The host must reject an empty script or a second form before evaluating the script. To sequence operations, supply one `(do ...)` form. If a step aborts, every binding change made by that script rolls back to the root at script entry.

r[eval.namespace]
Clave must use one namespace for functions and other values. A symbol bound to a function can designate that function in operator position or be passed as an argument.

r[value.variants]
The value model must distinguish numbers, symbols, strings, lists, maps, externals, natives, and user functions. User functions must distinguish macros from ordinary functions. The Rust enum sketch illustrates these distinctions and leaves the concrete layout open.

r[value.boolean]
The language must represent booleans with the symbols `true` and `false`.

r[value.persistence]
Evaluation must preserve its input scope and values. External reads supply host inputs to evaluation. Container updates must produce persistent versions that share unchanged structure with their predecessors. A host retaining an earlier root must observe its original bindings.

r[host.native]
Native builtins must receive a scope and unevaluated argument forms and return a new scope and output.

r[host.binding]
An External must resolve a host-managed binding asynchronously, taking a scope and yielding a value.

r[host.dereference]
Every dereference of an External must invoke its resolver anew with the scope at that dereference, including repeated reads during one top-level evaluation. For example, if the resolver for `x` yields 1 on its first call and 2 on its second, `(list x x)` must call it twice and produce `(1 2)`. Quoting the symbol with `(quote x)` performs zero reads.

r[host.names]
Both Native and External must carry a `name` used when converting the value to a serializable S-expression.

## Bindings and control

r[scope.root]
The host must keep the top-level scope open across evaluations. Its bindings reside in a Map. Evaluating `(let x 1)` directly in that scope makes `x` available to the next evaluation after commit.

r[scope.let-value]
A successful `let` expression must return the updated innermost scope as a Map. In a function call this is the local frame. At top level it is the updated global bindings Map.

r[function.operands]
An ordinary function call must evaluate its operands left to right in the caller’s scope, threading each resulting scope into the next operand. If the caller binds `x` to 1, then in `(f (let x 7) x)` the second argument is 7 and the caller retains that binding after a successful call.

r[scope.recursion]
One `let` must accept multiple key/value pairs. Its bindings must form a recursive group, allowing sibling functions to call each other in either declaration order.

r[scope.forward]
Initializers in a `let` group must support forward references. In `(let a b b 7)`, both names bind to 7, even if an outer scope already binds `b`. An eager dependency cycle such as `(let a b b a)` must abort the transaction.

r[scope.shadow]
Shadowing must occur across distinct `let` forms. A binding group must not use duplicate keys for successive rebindings.

r[scope.lock]
The `(lock key)` special form must prevent subsequent rebinding of the protected key.

r[function.late]
A function that refers to a free global `bar` must use its binding at call time. Rebinding `bar` must affect existing functions that refer to it.

r[function.capture]
A closure must capture locals from its lexical environment. If it captures `x = 1`, calling it where local `x = 2` and global `x = 3` must still read 1. With no lexical binding for `x`, the same call must read the current global value, 3.

r[function.arguments]
`fn` must construct a lambda. Functions must support currying and optional parameters. Optional parameters must follow required parameters.

r[function.parameters]
`fn` and `macro` must accept the same parameter syntax. In `(x (y 9) & rest)`, `x` is required, `y` defaults to 9, and the terminal `& rest` binds the remaining operands as a list in source order. With no remaining operands, that list is empty. A macro declared with `(& forms)` receives all operand forms unevaluated.

r[function.defaults]
When a call runs, it must evaluate each omitted optional parameter’s default in the callee’s scope, from left to right, with earlier parameters already bound. Supplying an optional argument skips its default. Creating a partial defers default evaluation. For parameters `(x (y x) (z y))`, calling with 7 alone binds all three names to 7.

r[function.partial]
A call with too few required arguments must return a partial function retaining the supplied arguments. Once all required arguments are present, the call must run the body using defaults for omitted optional arguments. For a function `f` with required `x` and `y` and optional `z` defaulting to 9, `(f 1)` returns a partial, `((f 1) 2)` and `(f 1 2)` run with `z = 9`, and `(f 1 2 3)` runs with `z = 3`.

r[function.excess]
A call exceeding the function’s accepted arity must abort the enclosing top-level evaluation. If `f` takes one argument and returns a unary function, `(f 1 2)` aborts. Write `((f 1) 2)` to invoke the returned function.

r[function.tail]
Tail-recursive calls must execute with bounded host call-stack usage as the number of tail calls grows.

r[form.quote]
`quote` must return its operand as data without evaluating it.

r[form.quasiquote]
`quasiquote` must construct a quoted template with designated subforms evaluated.

r[form.cond]
`cond` must evaluate conditions in order and select the first matching branch. Unselected branch bodies must remain unevaluated.

r[form.do]
The prelude must define `do` by wrapping its forms in an immediately invoked zero-argument function. Even at top level, `(do (let x 1) x)` returns 1 and leaves the enclosing binding of `x` as it was on entry.

r[function.body]
A function call must open a local scope, evaluate its body forms in source order, and return the last form’s value. Each form sees bindings introduced earlier in that body. When the call returns, its local bindings leave scope. An escaping closure retains access to locals it captured.

r[form.macro]
`macro` must construct a Function flagged as a macro. A macro call must receive unevaluated operands and evaluate its expansion.

r[form.bindings]
Programs must introduce named functions using `let` and `fn`. The language must omit `def` and `defun`.

## Failure and collection

r[error.result]
Operations with ordinary recoverable failures must return a two-element result, `(ok value)` on success or `(error reason)` on failure.

r[error.chain]
The prelude must provide a chaining macro that extracts a successful value and propagates an error without evaluating dependent steps.

r[error.abort]
Programmer errors, including invalid argument counts and `nand` applied to a string, must abort the enclosing top-level evaluation. The host must return `(error reason)` and retain the identical pre-evaluation root pointer.

r[error.control]
The language must omit `try` and `throw`.

r[gc.root]
`(gc)` must invoke mark and sweep manually. It must locate the registry by the fixed name `prelude` in the top-level scope and start marking from that Map. Programs use ordinary persistent Map operations to register entries. A binding reachable through a manually added entry must survive collection.

r[gc.trace]
Marking must follow symbol references in both code and data transitively. Sweeping must drop unreachable global bindings from the next root.

r[gc.map]
Marking must visit both keys and values of every reachable Map, including the registry. If a registry entry has symbol key `foo` and symbol value `bar`, the collector must retain both current global bindings and trace their contents. Rebinding either name before collection changes which value the collector traces.

## Primitive vocabulary

r[builtin.logic]
Provide native `nand`, `<=`, and `type-of`. Comparison with `<=` must implement a total order over values.

r[builtin.number]
Provide native arithmetic operations `-`, `*`, `/`, and `floor`.

r[builtin.collection]
Provide native `list`, `cons`, `first`, `rest`, `get`, `set`, `del`, and `keys`. On successful lookup, `get` yields the selected value. Successful `set` and `del` yield updated collections. All three preserve the input collection.

r[builtin.text]
Provide native `string->list` and `list->string` converting between strings and lists of Unicode code points. Provide `string->symbol` and `symbol->string`.

r[builtin.meta]
Provide `eval`, `apply`, `read`, `print`, `macroexpand`, and `gensym` as native operations.

r[prelude.derived]
Build derived language operations in Clave in the prelude, using the special forms and native primitives.

## Open decisions

- Host. Specify how asynchronous resolution failures are reported.
- Scope. Specify the scope used to evaluate a macro expansion.
- Reader and macros. Specify literals, maps, comments, escaping, quasiquote nesting and splicing, macro hygiene, expansion depth, `gensym` identity and `read`/`print` round trips.
- Values. Choose number representation, arithmetic edge cases, map key domain, equality, type names, cross-type precedence and comparison of functions and host values.
- Primitive contracts. Specify arities, operand order, indexing, absent keys, invalid code points, empty collections, `cond` without a match, `apply` on raw-argument callables, and which operations return tagged pairs.
- Results. Specify reason values and chaining syntax, including which enclosing expression receives a propagated error.
- Roots. Specify registry initialization, missing or invalid registries, active frames during GC, lock lifetime and whether locks prevent collection.
- Tail calls. Specify tail positions and guarantees for mutual calls, macro expansions and calls through `apply`.
- CLI. Specify successful output, script result and diagnostic format.
