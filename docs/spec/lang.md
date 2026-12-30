# Clave language

## Values and text

r[value.variants]
Clave values are binary64 numbers, symbols, strings, lists, maps, eight-byte blob IDs, external queries, external mutations, natives and pending calls. Lisp functions and macros are lists tagged with the symbol `proc` or `macro-proc`.

r[value.persistence]
Changing a binding or collection in one scope leaves earlier versions available with their original contents.

r[value.order]
Any value can be a map key. Kinds sort in the order listed in `value.variants`. Text, lists and blob IDs compare lexicographically. Maps compare ordered entries, then lock owners. Two keys are equal when their ordering is equal.

r[value.number-order]
Positive and negative zero compare equal. Negative infinity precedes every finite number. Positive infinity follows them. All NaNs compare equal and sort last.

r[value.callable-order]
Externals sort by service key within each external kind, natives by name and pending calls by invocation ID. Lisp procedures compare element by element as lists, including when used as map keys.

r[reader.form]
A source string contains exactly one form. Unicode whitespace and semicolon comments may surround or separate tokens. A comment ends at CR, LF or end of input. A syntax error identifies a zero-based UTF-8 byte offset.

r[reader.collection]
Parentheses delimit lists. Braces delimit maps with alternating key and value forms. The last value for an equal key wins. Mismatched delimiters, unclosed collections and keys without values are syntax errors.

r[reader.atoms]
Numeric tokens denote binary64 numbers. A blob literal starts with `#blob:` and requires exactly 16 hexadecimal digits. Double quotes delimit strings and vertical bars delimit symbols. Other bare tokens denote symbols.

r[reader.escapes]
Strings and delimited symbols accept `\\`, `\"`, `\|`, `\n`, `\r`, `\t`, `\0` and `\u{hex}`. A Unicode escape names one scalar in one to six hex digits. An unknown or incomplete escape is a syntax error.

r[reader.quote]
Apostrophe, grave accent, comma and comma-at abbreviate `quote`, `quasiquote`, `unquote` and `unquote-splicing`. Each abbreviation takes the next form as its sole operand.

r[reader.depth]
Source accepts up to 256 levels of nested collections and quote abbreviations around a datum. Deeper nesting produces a reader error.

r[reader.roundtrip]
Reading printed plain data recovers the same value. Maps print in key order. Ambiguous symbols use vertical bars, control characters use escapes, and blobs print as `#blob:` followed by 16 lowercase hex digits.

r[reader.generated-symbol]
A source symbol cannot start with U+0000. An internal symbol with this prefix prints as `(generated-symbol "name")`, with the prefix omitted from the name.

r[reader.host-repr]
A printed native identifies its name, and a printed external identifies its kind and peer. Pending calls print as `(volatile)`. Procedures print their list elements, using the ordinary representation of each embedded value.

## Evaluation and bindings

r[error.abort]
Hosts receive typed reader and evaluator errors. Lookup errors identify the missing symbol, lock errors identify the owner, and read-only and host errors preserve the reason. Each error has a printable description.

r[eval.transaction]
Successful evaluation returns a value and the resulting scope. On failure the caller receives an error and can continue from the original scope.

r[limits.evaluation-depth]
With sufficient host stack, evaluation and quasiquote expansion report a nesting error at depth 128. Embedded callers supply the stack for direct evaluation. A default-sized host thread can overflow before the debug evaluator reaches the guard.

r[eval.namespace]
Every lookup selects a single binding by name within its scope. A reserved operator name denotes its built-in primitive in both value and operator position, including when used through an alias. Other names resolve to their nearest local binding, then their global binding, even when the selected value cannot be called. Each primitive declares its operand count and any raw syntax requirements. Direct calls validate these after lookup. An approved eager primitive rejects the wrong operand count before evaluating any operand. A malformed reserved call such as `(if)` faults even when a same-named local or global callable accepts those operands. Variadic calls and partial application use the selected callable's parameter rules. Effect inspection uses the same resolution as evaluation. Numbers, strings, blobs, maps and the empty list evaluate to themselves. A well-formed `(proc parameters body …)` or `(macro-proc parameters body …)` evaluates to itself and can be called. Malformed tagged lists fault on evaluation or invocation. Quoting preserves them as ordinary data.

r[value.boolean]
The booleans are the self-evaluating symbols `true` and `false`. Every value except `false` selects the true branch.

r[form.quote]
`(quote x)` yields the original form `x` as data.

r[form.if]
`if` evaluates its condition and runs exactly one branch. Effects and errors in the other branch stay dormant.

r[scope.root]
Names bound directly at the top level remain visible to later evaluations against the resulting root.

r[scope.let-value]
`let` binds alternating names and initializers in source order. An initializer sees the bindings before it. The result is a map of the bindings introduced by that `let`.

r[scope.shadow]
A later `let` may rebind an existing name. Two occurrences of a name in one binding group cause an error.

r[form.do]
`do` runs its forms left to right in the current scope. Its value is the last result, or the empty list when there are no forms. A zero-argument function call `((fn () …))` gives its bindings a local frame.

r[eval.eval]
`eval` takes one operand. Its resulting value is evaluated as code with the caller’s bindings and authority.

r[eval.uneval]
`uneval` returns Lisp data describing a value. For a Lisp procedure it returns the procedure unchanged. For example, `(uneval (fn (x) x))` returns `(proc (x) x)`, which can be printed, read and called. Inspecting an external handle or volatile value never calls or waits for its provider.

r[eval.fresh]
Each `eval` runs its code anew. Two evaluations of `(fn (x) x)` produce equal lists. Procedures with different bodies or different embedded values compare by their resulting source.

r[eval.apply]
`apply` calls its first argument with the intervening arguments followed by the elements of its final list. A final argument of any other kind faults. A primitive target validates the combined prefix and spread before its handler runs.

## Functions and macros

r[form.bindings]
A function made with `fn` can be named with `let`, passed as an argument and called under another name.

r[function.arguments]
A function accepts required, optional and rest parameters. Supplying only some required arguments yields a callable for the rest.

r[function.parameters]
A parameter list starts with required names, then optional `(name default)` pairs. A final `& name` receives surplus operands as a list in source order, including the empty list.

r[eval.parameter-validation]
A function or macro needs a parameter list and at least one body form. Duplicate names, malformed defaults, required parameters after defaults and misplaced rest parameters are errors.

r[function.defaults]
An omitted optional argument takes its default in the callee’s scope. Defaults run left to right and see earlier bindings. A supplied argument skips its default.

r[function.partial]
A partial call removes the supplied parameters and substitutes their values where referenced. For example, `((fn (x y) (+ x y)) 7)` yields `(proc (y) (+ 7 y))`. Defaults and the body wait for the remaining required arguments. A partial macro continues to accept unevaluated forms.

r[function.excess]
Calling a function or macro with excess operands and no rest parameter faults.

r[function.operands]
In an ordinary call, operands run left to right in the caller’s scope. A binding made by one operand is visible to the next.

r[function.body]
A call runs its body forms in order and returns the last result. Parameters and body-local bindings leave scope when the call returns.

r[function.capture]
Creating a procedure substitutes its referenced lexical values into defaults and body forms, respecting local binders and quotation. Only visible source carries captures into later calls. For example, `(((fn (secret) (fn () (eval 'secret))) 7))` faults if there is no global `secret`. The same rule applies to supplied parameters after partial application. An active call can use `eval` to resolve its current parameters and body-local bindings.

r[function.late]
Rebinding a global changes what an existing closure sees on its next call, unless the name resolves to a captured local.

r[form.macro]
A macro receives the original operand forms. Its return value supplies the expansion.

r[eval.macro-scope]
A macro body sees its defining locals and current globals. Names in the resulting expansion resolve in the caller’s scope.

r[form.quasiquote]
A quasiquoted list or map preserves literal forms. At the matching level, unquote inserts an evaluated value and unquote-splicing inserts the elements of a list in order.

r[eval.quasiquote]
Each nested quasiquote adds one level for a matching unquote. Wrong arity, splicing outside a list element or splicing a non-list faults.

## Effects and observation

r[host.native]
Native functions, forms and expanders use the same Rust primitive descriptor. A native function receives evaluated arguments in source order. A native form receives raw operands and controls their evaluation. A native expander receives raw operands and returns syntax evaluated once in the caller’s frame on a direct call. Handlers read the caller’s bindings and can evaluate a form under the caller’s depth and preview rules. A host binding used in read-only evaluation requires a pure handler declaration and host approval before operands are evaluated; reached binding changes fault. The effects of a macro expansion are unknown to static inspection.

r[value.predicate-inspection]
Inspection leaves the operand unevaluated. Data predicates recognize literals, quoted values and bound symbols. An operand that would require running a call yields `false`.

r[value.predicates]
`clave/is-external` recognizes an external query or mutation. `clave/is-plain` recognizes recursively plain data, including a call that has settled successfully to a plain value.

r[value.plain]
Numbers, symbols, strings and blobs are plain. A list is plain when every element is plain. This includes procedures, for which `type-of` returns `list`. Procedure source preserves embedded handles even after settlement; a procedure containing such a handle does not qualify as plain. A map requires plain keys and values. An external invocation demands its arguments and faults before dispatch if any is non-plain.

r[value.volatile]
`clave/is-volatile` finds an unfinished call in the value itself, a list element, a map key or value, or a value embedded in procedure source. Invoking or inspecting a procedure does not demand pending values embedded in unexecuted code.

r[inspect.effects]
`clave/is-pure` and `clave/is-unwindable` follow current bindings. Binding and locking are impure but unwindable. Unknown calls, external mutations and unapproved natives satisfy neither predicate. External queries and unary `peek` are pure. Calls that violate their primitive’s declared operand requirements satisfy neither effect predicate. Inspection can check an `apply` spread or traversal elements when their values are statically available.

r[peek.dependencies]
`peek` follows the selected branch. On reaching an impure call, binding or lock change, it returns that form with its operands untouched. The enclosing scope keeps its bindings.

r[volatile.binding]
A binding can hold an external call that is still running. Other evaluations can inspect the binding before the provider supplies its final result.

r[peek.observation]
Peeking a pending value returns its latest sample. With no sample yet, the peek waits for the first sample or terminal outcome. After settlement, peeking yields that outcome.

r[volatile.alias]
Aliases of a pending value observe the same invocation and outcome. Rebinding an alias leaves the others attached to the original invocation.

r[volatile.demand]
Ordinary evaluation waits for a demanded call to settle. A preview uses its current sample. Demanding a collection also demands its elements, including map keys and values.

r[query.read-only]
A read-only evaluation faults on reaching a binding, lock change, external mutation or unapproved native, before its operands run. The same forms in an unselected branch have no effect.

r[interpreter.readers]
Each read sees the root published when the read began. Other reads and subsequent publications can proceed while it waits. Dropping the read handle cancels the suspended read.

## Authority

r[locks.entries]
A lock protects a map entry at a literal path from the root. Its owner or a current admin can change or unlock it. Copies retain locks. Replacing an ancestor preserves entries protected from the caller.

r[locks.for]
An admin may use `(lock-for "OWNER_KEY" root key ...)` to assign an existing entry to an iroh public key. The owner string and path are literal. Assigning the registry lock preserves its membership and permanent protection. Trusted offline archive replay can assign owners before a registry exists. Network requests derive admin rights from authenticated registry membership.

r[locks.owner]
`clave/locked-by` follows literal keys from the root. It yields the first protecting owner’s hex public key or `false` when no entry on the path is locked. An empty path or a path through a non-map faults.

r[locks.admin]
The first authenticated writer creates and locks `clave/admin-keys`, a list of distinct hex public keys. Only current members may replace the list. The lock is permanent. Empty membership freezes the registry. An invalid saved registry prevents startup.

r[eval.list-traversal]
`map` and the ordinary eager Lisp function `filter` apply a callable to each list element in order. The stock Lisp macro `find` stops at the first accepted element and returns it unchanged. On a miss its fallback evaluates once in the caller’s frame. Only `false` rejects an element. Each invocation validates the target with one argument. An empty traversal makes no invocation. `map` and `filter` use bounded evaluation depth. `find` searches left to right with logarithmic nesting.
