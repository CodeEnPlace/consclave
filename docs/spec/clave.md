# Clave language guide

**Draft.** Start with a single script or jump to the quick reference. Rules marked **Review** are pending design review. For host integration and runtime guarantees, see the [engine specification](engine.md).

## Quick reference

| To… | Write | Details |
|---|---|---|
| Use a saved global | `clave probe state.clave '(* price 7)'` | [Run a probe](#run-a-probe) |
| Write a literal symbol, string, list, or map | `'cat`, `"cat"`, `'(1 2)`, `{cat 1}` | [Write data](#write-data) |
| Bind names and sequence local work | `(let x 1 y 2)`, `(do form ...)` | [Bind names](#bind-names) |
| Define a named function | `(let double (fn (x) (* x 2)))` | [Call functions](#call-functions) |
| Inspect or join lists | `(length xs)`, `(member value xs)`, `(append xs ys)`, `(car xs)`, `(cdr xs)` | [Lists, maps, and text](#lists-maps-and-text) |
| Transform, select, or fold a list | `(map f xs)`, `(filter p xs)`, `(reduce f seed xs)` | [Work with values](#work-with-values) |
| Select a branch | `(cond (test expression) (true fallback))` | [Choose a branch](#choose-a-branch) |
| Read or update a collection | `(get m key)`, `(set m key value)`, `(del m key)` | [Work with values](#work-with-values) |
| Continue after a successful lookup | `(? (get m key) (fn (x) (ok x)))` | [Handle results](#handle-results) |
| Build code from a template | `(macro (x) (quasiquote (list (unquote x))))` | [Write macros](#write-macros) |
| Keep globals across a manual collection | Register their symbols in `clave-gc-keep`, then call `(gc)` | [Keep globals](#keep-globals) |

## Run a probe

Save this expression in `price.clave`. The first item in a call names the operation. The remaining items supply its arguments. A line beginning with `;` is a comment.

```lisp
(do
  (// "Multiply the unit price by the order quantity.")
  (let price 6 quantity 7)
  (* price quantity))
; => 42
```

From the repository root, run `./target/release/clave probe state.clave "$(cat price.clave)"`. A missing state file starts with the bundled prelude. To keep a binding across invocations, run `clave probe state.clave '(let price 6)'`, then `clave probe state.clave '(* price 7)'`. The second probe prints `42`. A binding inside `do` stays local.

r[prelude.comment]
**Review.** Write `(// "some string")` as its own form in a function body or `do`. The prelude macro accepts one unevaluated operand and yields the empty list. In quoted data the comment remains an ordinary list.

r[cli.probe]
`clave probe <state-file> <sexp>` reads the named state, evaluates the expression at the top level, and writes the resulting binding state back to the same path. A later process opening that path sees the committed bindings.

r[cli.initial]
**Review.** A missing file starts with the bundled prelude evaluated in the initial scope. Create the state file on its first successful commit. Existing files must contain a valid saved state.

r[cli.form]
Supply exactly one expression in a single command-line argument. Use `(do ...)` to sequence expressions in a local scope. A directly submitted `let` persists its bindings.

r[cli.output]
Print the value as an S-expression followed by a newline after a successful commit and exit zero. A tagged error value is an ordinary result. On failure, report the state path and reason to stderr and exit nonzero.

r[cli.abort]
An unreadable or malformed state, an invalid expression, an evaluation abort before publication, or a failed save must leave the previous state intact.

## Write data

A bare name reads its binding. Quote a name or list to use it as data. A map literal already holds data, so its keys can be bare symbols. Double quotes make a string. To look up a symbol key, quote it at the call site. For example, `(get {cat 1} 'cat)` yields `(ok 1)`. A leading colon is part of a symbol’s name, so `:cat` also needs quoting when used as a key argument.

```lisp
(list (+ 2 3) '(+ 2 3) "cat" 'cat {cat 1})
; => (5 (+ 2 3) "cat" cat {cat 1})
```

r[form.quote]
`quote` must return its operand as data without evaluating it.

r[value.boolean]
The language must represent booleans with the symbols `true` and `false`.

r[reader.form]
**Review.** The reader must parse exactly one form as data. Unicode whitespace and line comments introduced by `;` separate forms. A line comment ends at CR, LF, or end of input. Whitespace and comments may precede or follow the form. Empty input, trailing forms, and malformed syntax must return a reader error with a zero-based UTF-8 byte offset.

r[reader.collection]
**Review.** Parentheses delimit a list. Braces delimit a map whose forms alternate between keys and values. Empty collections are valid. Map keys and values are stored as read. When keys compare equal, the last value wins. An unmatched delimiter or a map key without a value is a reader error.

r[reader.atoms]
**Review.** An unquoted token ends at whitespace, a line comment, a parenthesis, a brace, a double quote, a vertical bar, an apostrophe, a grave accent, or a comma. Decimal numbers accept an optional sign and require digits on at least one side of an optional decimal point. An exponent is optional and starts with `e` or `E` followed by signed or unsigned decimal digits. The reader also accepts the case-insensitive names `inf`, `infinity`, and `NaN` with an optional sign. Other nonempty tokens are symbols. Double quotes delimit strings and vertical bars delimit symbols subject to the reserved symbol prefix.

r[reader.escapes]
**Review.** Strings and vertical-bar symbols accept `\\`, `\"`, `\|`, `\n`, `\r`, `\t`, `\0`, and `\u{digits}`. A Unicode escape must have one to six hexadecimal digits naming a Unicode scalar value. Unknown or incomplete escapes and unterminated strings or vertical-bar symbols are reader errors.

r[reader.quote]
**Review.** The reader expands apostrophe, grave accent, comma, and comma-at prefixes by wrapping the next form in a two-element list headed by `quote`, `quasiquote`, `unquote`, and `unquote-splicing`, respectively. Prefixes can nest and each requires an operand. Evaluation determines the meaning of the resulting lists.

## Bind names

If you know Lisp’s binding-list form `(let ((x 7) (y 3)) (- x y))`, its Clave equivalent is shown below.

```lisp
(do
  (let x 7 y 3)
  (- x y))
; => 4
```

`do` opens the local scope. `let` binds alternating names and initializers in that scope and returns its bindings map. The subtraction is the next form in `do`. With the binding-list spelling, Clave reads `((x 7) (y 3))` where it expects a symbol and reports `let expects a symbol key`.

A direct top-level `let` makes names available to later scripts. A group can refer forward to its own names. Use a second `let` to shadow a name.

```lisp
(do
  (let a b b 7)
  (let b 9)
  (list a b))
; => (7 9)
```

r[scope.root]
The host must keep the top-level scope open across evaluations. Its bindings reside in a Map. Evaluating `(let x 1)` directly in that scope makes `x` available to the next evaluation after commit.

r[scope.let-value]
A successful `let` expression must return the updated innermost scope as a Map. In a function call this is the local frame. At top level it is the updated global bindings Map.

r[scope.recursion]
One `let` must accept multiple key/value pairs. Its bindings must form a recursive group, allowing sibling functions to call each other in either declaration order.

r[scope.forward]
Initializers in a `let` group must support forward references. In `(let a b b 7)`, both names bind to 7, even if an outer scope already binds `b`. An eager dependency cycle such as `(let a b b a)` must abort the transaction.

r[scope.shadow]
Shadowing must occur across distinct `let` forms. A binding group must not use duplicate keys for successive rebindings.

r[form.do]
The prelude must define `do` by wrapping its forms in an immediately invoked zero-argument function. Even at top level, `(do (let x 1) x)` returns 1 and leaves the enclosing binding of `x` as it was on entry.

## Call functions

A function can be passed as a value. Supplying fewer than its required arguments gives you another function. Once the required arguments arrive, omitted optional arguments take their defaults.

```lisp
(do
  (let scale (fn (factor x (offset 0)) (+ (* factor x) offset)))
  (let twice (scale 2))
  (list (twice 6) (twice 6 1)))
; => (12 13)
```

A function remembers locals where it was created. A free global is read when the function runs. For bounded-stack recursion, put the recursive call last in the body or in the selected branch of a final `cond`. See the [countdown example](../../examples/countdown.clave).

r[eval.namespace]
Clave must use one namespace for functions and other values. A symbol bound to a function can designate that function in operator position or be passed as an argument.

r[form.bindings]
Programs must introduce named functions using `let` and `fn`. The language must omit `def` and `defun`.

r[function.arguments]
`fn` must construct a lambda. Functions must support currying and optional parameters. Optional parameters must follow required parameters.

r[function.parameters]
`fn` and `macro` must accept the same parameter syntax. In `(x (y 9) & rest)`, `x` is required, `y` defaults to 9, and the terminal `& rest` binds the remaining operands as a list in source order. With no remaining operands, that list is empty. A macro declared with `(& forms)` receives all operand forms unevaluated.

r[eval.parameter-validation]
**Review.** A `fn` or `macro` takes a parameter list and one or more body forms. Parameter names are distinct symbols. Required names precede optional `(name default)` pairs. A rest marker `&`, if present, is followed by exactly one final name.

r[function.defaults]
When a call runs, it must evaluate each omitted optional parameter’s default in the callee’s scope, from left to right, with earlier parameters already bound. Supplying an optional argument skips its default. Creating a partial defers default evaluation. For parameters `(x (y x) (z y))`, calling with 7 alone binds all three names to 7.

r[function.partial]
A call with too few required arguments must return a partial function retaining the supplied arguments. Once all required arguments are present, the call must run the body using defaults for omitted optional arguments. For a function `f` with required `x` and `y` and optional `z` defaulting to 9, `(f 1)` returns a partial, `((f 1) 2)` and `(f 1 2)` run with `z = 9`, and `(f 1 2 3)` runs with `z = 3`.

r[function.excess]
A call exceeding the function’s accepted arity must abort the enclosing top-level evaluation. If `f` takes one argument and returns a unary function, `(f 1 2)` aborts. Write `((f 1) 2)` to invoke the returned function.

r[function.operands]
An ordinary function call must evaluate its operands left to right in the caller’s scope, threading each resulting scope into the next operand. If the caller binds `x` to 1, then in `(f (let x 7) x)` the second argument is 7 and the caller retains that binding after a successful call.

r[function.body]
A function call must open a local scope, evaluate its body forms in source order, and return the last form’s value. Each form sees bindings introduced earlier in that body. When the call returns, its local bindings leave scope. An escaping closure retains access to locals it captured.

r[function.capture]
A closure must capture locals from its lexical environment. If it captures `x = 1`, calling it where local `x = 2` and global `x = 3` must still read 1. With no lexical binding for `x`, the same call must read the current global value, 3.

r[function.late]
A function that refers to a free global `bar` must use its binding at call time. Rebinding `bar` must affect existing functions that refer to it.

## Choose a branch

Write booleans as `true` and `false`. Only the symbol `false` is false in a condition. A final `true` clause supplies a fallback. The unselected expression can even refer to an unbound name.

```lisp
(cond ((<= 3 2) missing) (true "ready"))
; => "ready"
```

r[prelude.if]
**Review.** For two branches, use the prelude’s `(if condition consequent alternative)`. It evaluates the condition once and runs only the selected branch, using the same truth rule as `cond`.

r[form.cond]
`cond` must evaluate conditions in order and select the first matching branch. Unselected branch bodies must remain unevaluated.

r[eval.conditions]
**Review.** `cond` takes any number of `(condition expression)` pairs. Only `false` is false in a condition. If no clause matches, `cond` returns the empty list. Condition evaluation threads binding changes into each subsequent condition and the selected expression.

## Work with values

Updates return a collection. Keep the result of `set` or `del` in a binding to use that version.

```lisp
(do
  (let old {name "Ada"} updated (set old 'name "Jo"))
  (list (get old 'name) (get updated 'name)))
; => ((ok "Ada") (ok "Jo"))
```

To sum just the squares above 8, pass a function to each list operation. The last argument is always the input list.

```lisp
(do
  (let squares (map (fn (x) (* x x)) '(1 2 3 4 5)))
  (reduce + 0 (filter (fn (x) (> x 8)) squares)))
; => 50
```

r[prelude.sequences]
**Review.** `(map f xs)` transforms each element in order. `(filter p xs)` keeps elements whose predicate result is truthy, preserving their order. Both call their function once per element, from left to right. `(reduce step seed xs)` visits elements left to right, calling `(step accumulator element)`, and returns the seed on an empty list. `(reverse xs)` returns the elements in reverse order. `(length xs)` counts the elements in a list, including duplicates, and returns zero for the empty list. `(member value xs)` returns the original-order suffix starting at the first element equal to `value` under `=`, or `false` if no element matches.

### Primitive lookup

| Group | Operations |
|---|---|
| Logic and comparison | `nand`, `<=`, `type-of` |
| Arithmetic | `-`, `*`, `/`, `floor` |
| Lists and maps | `list`, `cons`, `first`, `rest`, `get`, `set`, `del`, `keys` |
| Text | `string->list`, `list->string`, `string->symbol`, `symbol->string` |
| Code and data | `read`, `print`, `eval`, `apply`, `macroexpand`, `gensym` |

### Logic, numbers, and ordering

r[builtin.logic]
Provide native `nand`, `<=`, and `type-of`. Comparison with `<=` must implement a total order over values.

r[value.predicates]
**Review.** Use the one-argument natives `clave/is-number`, `clave/is-symbol`, `clave/is-string`, `clave/is-list`, `clave/is-map`, `clave/is-native`, `clave/is-function`, `clave/is-macro`, `clave/is-external`, and `clave/is-volatile` as the primary value predicates. They return the symbols `true` or `false`. Macros also satisfy `clave/is-function`. Both native variants satisfy `clave/is-native`. Ordinary and settling host Externals satisfy `clave/is-external`. A pending invocation satisfies `clave/is-volatile`; once it settles successfully, the predicates classify its final value. A terminal fault satisfies none. A settling External reports its current sample’s volatility and retains its external type. A plain External returns false for `clave/is-volatile` and is sampled independently at each normal read.

Inspect the value itself: `(clave/is-external hands)` returns `true`, while `(clave/is-symbol 'hands)` returns `true`. Use `(clave/is-volatile (first (rest (get payload 'result))))` on a present tool result to test its liveness. The surrounding payload still satisfies `clave/is-map`. `type-of` remains available for the type of an ordinarily evaluated operand.

r[primitive.logic]
**Review.** `(nand a b)` accepts two boolean symbols and returns the negation of their conjunction. `(<= a b)` compares two values using the language's total value order. `(type-of value)` returns one of the symbols `number`, `symbol`, `string`, `list`, `map`, `external`, `native`, or `function`. Booleans have type `symbol` and macros have type `function`.

r[builtin.number]
Provide native arithmetic operations `-`, `*`, `/`, and `floor`.

r[primitive.number]
**Review.** `(- a b)`, `(* a b)`, and `(/ a b)` take two numbers in operand order. `(floor number)` rounds a number down. Operations use the IEEE 754 behavior of 64-bit floats. Division by either signed zero returns `(error "division by zero")`. Other quotients return `(ok quotient)`.

r[value.order]
**Review.** Any value may serve as a map key. Value equality means two values compare equal. Across kinds the total order is number, symbol, string, list, map, external, native, function. Symbols and strings compare lexicographically by Unicode scalar value. Lists compare their members lexicographically. Maps compare their key-value entries lexicographically in ascending key order, comparing each entry's key and then its value.

r[value.number-order]
**Review.** Numbers are IEEE 754 binary64. Finite values and infinities compare numerically. Positive and negative zero compare equal. All NaNs compare equal and follow positive infinity.

r[value.callable-order]
**Review.** Natives with the same name compare equal. Externals with the same name compare equal. Each of these kinds compares unequal names lexicographically. Copies of the same user function compare equal. Distinct user functions compare by creation order.

### Lists, maps, and text

r[builtin.collection]
Provide native `list`, `cons`, `first`, `rest`, `get`, `set`, `del`, and `keys`. **Review.** On successful lookup, `get` yields `(ok value)` with the selected value. Successful `set` and `del` yield updated collections. All three preserve the input collection.

r[primitive.collection]
**Review.** `(get collection key)`, `(set collection key value)`, `(del collection key)`, and `(keys collection)` accept maps and lists. Map keys are values. List keys must be numbers, with integer indices starting at zero. `get` returns `(ok value)` when present or a tagged error with a string reason for an absent key or invalid numeric index. `set` inserts or replaces a map entry or replaces a list element. `del` removes a map entry if present or removes a list element and shifts all subsequent elements left. Both return the updated collection directly and fault on invalid list indices. `keys` returns keys in total value order for maps and ascending index order for lists.

r[primitive.list]
**Review.** `(list values ...)` collects its values in order and may be empty. `(cons value list)` prepends to a list. `(first list)` returns the first element and faults on an empty list. `(rest list)` drops the first element, with an empty list yielding an empty list.

r[prelude.append]
**Review.** `(append lists ...)` concatenates proper lists in argument order. Zero arguments yield an empty list. A non-list argument is a type fault.

r[prelude.list-aliases]
**Review.** `car` and `cdr` alias `first` and `rest` on proper lists.

r[builtin.text]
Provide native `string->list` and `list->string` converting between strings and lists of Unicode code points. Provide `string->symbol` and `symbol->string`.

To make a settings label, give the lookup a default and join the string parts.

```lisp
(do
  (let settings {theme "夜"})
  (string-append "Theme: " (get-or settings 'theme "default") "!"))
; => "Theme: 夜!"
```

r[prelude.get-or]
**Review.** `(get-or collection key fallback)` evaluates its collection and key once. A successful lookup yields the stored value, including `false` or a list. A tagged lookup error selects the fallback form in the caller’s scope. Argument faults still abort evaluation.

r[prelude.string-append]
**Review.** `(string-append parts ...)` joins strings in argument order, preserving their Unicode scalar sequence. With zero arguments it returns `""`. A non-string argument is a type fault.

r[primitive.text]
**Review.** All four text primitives are unary. `string->list` yields the string's Unicode scalar values as numbers. `list->string` yields `(ok string)` when every element represents a Unicode scalar value, or `(error "invalid Unicode scalar value")` otherwise. `string->symbol` uses the string verbatim as the symbol name and faults if it starts with U+0000, the prefix reserved for generated symbols. `symbol->string` returns the symbol name.

r[prelude.library]
**Review.** The supplied prelude exports `do`, `if`, `//`, `?`, `ok`, `error`, `not`, `and`, `or`, `=`, `<`, `>`, `>=`, `+`, `map`, `filter`, `reduce`, `reverse`, `get-or`, `string-append`, `length`, `member`, `append`, `car`, and `cdr`. Its GC registry retains those names and the initial public primitives. Programs can extend the registry by rebinding `clave-gc-keep` to a persistent update.

## Handle results

A tagged pair is ordinary list data. Use `?` to pass its successful payload to a continuation. An error skips that continuation. A bad call such as `(nand "yes" true)` aborts the whole script and rolls back its bindings.

```lisp
(list (? (/ 8 2) (fn (n) (ok (* n n))))
      (? (/ 8 0) missing))
; => ((ok 16) (error "division by zero"))
```

r[error.result]
Operations with ordinary recoverable failures must return a two-element result, `(ok value)` on success or `(error reason)` on failure.

r[error.chain]
The prelude must provide a chaining macro that extracts a successful value and propagates an error without evaluating dependent steps.

r[prelude.chain-syntax]
**Review.** `(? result continuation)` evaluates the result expression once. Given `(ok value)`, it calls the continuation with the unwrapped value and yields its result. Given `(error reason)`, it returns that pair and skips the continuation expression entirely.

r[error.control]
The language must omit `try` and `throw`.

## Write macros

A macro receives operand forms. Inside a backquoted template, a comma inserts a value and `,@` inserts the elements of a list. Here `unless` expands into a `cond` in the caller, so its body can see the caller’s `answer`.

```lisp
(do
  (let unless (macro (test body) `(cond (,test false) (true ,body))))
  (let answer 42)
  (unless false answer))
; => 42
```

r[form.macro]
`macro` must construct a Function flagged as a macro. A macro call must receive unevaluated operands and evaluate its expansion.

r[form.quasiquote]
`quasiquote` must construct a quoted template with designated subforms evaluated.

r[eval.quasiquote]
**Review.** `(quasiquote template)` preserves its template except at the matching `(unquote form)` and `(unquote-splicing form)` positions. A nested `quasiquote` adds one level of quoting, and a nested unquote or splice removes one level. Splicing at the matching level requires a list result and a position within a template list. Template lists are visited left to right. Template maps are visited in key order, keys before their values. If transformed map keys collide, the later visited entry wins. Each interpolation receives the scope returned by the preceding interpolation.

r[eval.macro-scope]
**Review.** Macro bodies use their captured locals and the current root, with raw operand forms bound as parameters. A completed macro expansion is evaluated in the caller's scope. A partial macro retains raw forms and defers expansion until it receives all required operands.

## Read and evaluate code

Use `read` to parse text into a form and `eval` to run it in the current scope. Use `apply` when the arguments are already in a list.

```lisp
(list (? (read "(+ 2 3)") (fn (form) (eval form)))
      (apply * '(6 7)))
; => (5 42)
```

r[builtin.meta]
Provide `eval`, `apply`, `read`, `print`, `macroexpand`, and `gensym` as native operations.

r[primitive.serialization]
**Review.** `(read string)` uses the language reader to parse exactly one form and returns `(ok form)` or `(error reason)` with a string diagnostic. `(print value)` uses the language printer and returns its output as a string.

r[reader.roundtrip]
**Review.** Printing numbers, ordinary symbols, strings, and collections made of those values must produce a form that reads back as an equal value within the reader's nesting limit. Print maps in ascending key order. Use a vertical-bar symbol when bare syntax would split the symbol or read it as a number.

r[reader.host-repr]
**Review.** Print a native as `(native "name")`, an external as `(external "name")`, and a user function or macro as `(function)`. The name uses ordinary string escaping. Reading these representations yields list data.

r[eval.eval]
**Review.** `(eval form)` evaluates one operand, then evaluates the resulting form in the scope returned by the operand evaluation.

r[eval.apply]
**Review.** `(apply operator operands)` evaluates its two operands in order. The second produces a list. An ordinary function receives its elements as argument values. A macro receives them as forms. Other natives receive each element wrapped as a `quote` form, preserving their raw-form calling convention. The native `eval` and `apply` operations can be aliased and retain their tail behavior.

r[eval.macroexpand]
**Review.** `(macroexpand form)` evaluates one operand, then repeatedly expands its outermost macro call without evaluating the resulting form. Recognition uses a leading literal symbol bound directly to a macro, and respects the reserved operator positions of the special forms. A partial macro is returned as a function. The evaluator and `macroexpand` abort after exceeding 256 expansions in one expansion chain. Entering an ordinary function resets the evaluator's expansion count.

r[eval.gensym]
**Review.** `(gensym)` creates a symbol with prefix `g`. `(gensym prefix)` takes a string prefix. Each generated symbol has a fresh opaque process-local identity, including when independent or divergent roots use the same prefix. Identity allocation has no effect on the root and its numeric sequence has no language-level meaning. Generated names use a reserved leading U+0000, which the reader and `string->symbol` reject. Printing a generated symbol produces diagnostic data.

r[reader.generated-symbol]
**Review.** A leading U+0000 is reserved for the runtime's generated symbol names. The reader must reject bare and vertical-bar symbols with this prefix. Print a generated symbol as `(generated-symbol "name")`, with the internal name following U+0000 encoded as a string. Reading this representation yields list data.

## Keep globals

The collector starts from the global map named `clave-gc-keep`. To keep a global named `score`, evaluate `(let next-registry (set clave-gc-keep 'score 'score))` in one file, then `(let clave-gc-keep next-registry)` in the next. The first file reads the old registry before the second installs its replacement. After `(gc)`, the registered name still resolves to its current binding.

r[gc.root]
`(gc)` must invoke mark and sweep manually. It must locate the registry by the fixed name `clave-gc-keep` in the top-level scope and start marking from that Map. Programs use ordinary persistent Map operations to register entries. A binding reachable through a manually added entry must survive collection.

r[gc.map]
Marking must visit both keys and values of every reachable Map, including the registry. If a registry entry has symbol key `foo` and symbol value `bar`, the collector must retain both current global bindings and trace their contents. Rebinding either name before collection changes which value the collector traces.

## Running a mind

r[minds.commands]
Use `(mind/new)` to create a mind and return its eight-character ID. The CLI defaults to provider `"test"`, model `"echo"`, and thinking level `none`. Supply a model with `(mind/new "pause-once")`. An optional second argument selects the provider, for example `(mind/new "claude-haiku-4-5-20251001" "anthropic")`. The server also accepts `"openai"` (alias `"oai"`) and `"moonshot"`. Send text with `(mind/send id "hello")`. It appends one user statement and returns `(ok event-id)`. An unknown mind returns `(error "unknown mind")`. Both operations update the global registry within the current transaction.

r[minds.set-model]
Use `(mind/set-model id 'test 'echo 'low)` to change an existing mind. The tuple must belong to the Rust provider catalog. Its default Lisp projection, `clave/models/options`, maps provider symbols to model maps whose values are lists of supported thinking levels. Editing the projection customizes the menu and leaves the sandbox ranks fixed. Success returns `(ok ())` and records a configuration event. An unknown mind or unsupported tuple returns an error pair.

`(with-mind id (set-model 'test 'echo 'low))` gives the body a local three-argument function bound to that mind. Pass this function to other functions when they need the same capability. In a mind tool, the global function targets the calling mind. Outside a mind tool or lexical context, the global function returns `(error "no current mind")`. The selected mind never occupies a temporary global binding.

### Selecting models and starting children

In a mind's tool call, use `(set-model 'test 'tool 'low)` to change its own configuration. Use `(mind/spawn 'test 'echo 'none "Summarize the request")` to create a child with a first user message. Omit the message to start the child idle. A successful spawn returns `(ok "child-id")`. A human can promote a mind with `mind/set-model`. A mind can move sideways or down the table, and can only give a child that same or lower authority.

Inspect available versions with `(keys (get-or clave/models/options 'anthropic {}))`. Inspect one version’s thinking levels with `(get-or (get-or clave/models/options 'anthropic {}) 'claude-opus-5 ())`. Both `set-model` and `mind/spawn` complete these exact IDs. A new mind starts at the first listed thinking level. A human can select a different level before sending the first message.

**Review.** Rank bands ascend from Test through Legacy mini, Haiku without thinking, Haiku, Sonnet, Opus and Frontier. Within a band, the strongest available effort is the ceiling and each lower setting steps down once. TestProvider settings remain peers. For example, Sonnet 4.6 at `max` can spawn GPT-5.4 mini at `xhigh`. Existing unranked histories require a human to select a ranked tuple before an autonomous change.

r[minds.skills]
The global `skills` map stores entries by symbol. Each entry has string fields `description` and `body`. The bundled `clave` entry contains this language guide verbatim. The default `(mind/on-startup mind-id)` tells the mind its own ID, then renders a Markdown `## Skills` heading and one `- name: description` bullet per entry in key order. A new mind saves that index as startup context. Skill bodies are available separately in the map.

r[prelude.skill]
Use `(skill clave)` to read the full language guide. The form takes a literal skill name and returns its body as a string. An unknown name returns `(error "unknown skill")`.

Set the defaults for new minds by rebinding the system prompt and project instructions. The hook takes the newly allocated mind ID and must return a string. Both texts are captured at creation, so existing minds keep their original instructions. The bundled system prompt is `"minimal system prompt"`.

```lisp
(let SYSTEM.md "You help maintain this codebase."
     mind/on-startup (fn (id) (string-append "Your mind ID is " id ". Run the integration tests.")))
```

r[minds.halt]
The server calls `(on-halt mind-id)` after a provider finishes a turn with a normal stop. Its default does nothing. The hook can inspect the completed history, append a user message with `(mind/send mind-id message)`, or replace its own history with `(mind/replace-history mind-id history)`. The scheduler checks the edited history again. To continue once, append a message only when your condition holds. An unconditional send continues after every normal stop. For example, this hook asks for a review after the first completed turn and leaves later turns alone.

```lisp
(let on-halt
  (fn (id)
    (let history (get-or minds id ()))
    (let stops (filter (fn (event)
                         (= (get-or (get-or event 3 {}) 'reason false) 'end_turn))
                       history))
    (cond ((= (length stops) 1) (mind/send id "Review your answer once."))
          (true ()))))
```

Run the following expressions as separate `clave run` calls to create a mind, send a message, and inspect the completed turn.

```lisp
(let demo (mind/new))
(mind/send demo "hello")
(get minds demo)
```

During inference, the history is an ordinary list. You can count its events or read an earlier statement immediately. The active `stream` event’s payload has a `parts` map keyed by channel and index. Given that map as `parts`, `(peek (get parts '(text 0)))` returns the current assistant text, for example `(ok "hel")`. An ordinary `(get parts '(text 0))` reply waits for the final string. Tool arguments use keys such as `(tool_arguments 0)`. A key appears with its first fragment.

To construct the same input by hand on a fresh server, submit this form with `clave run`. The map contains one mind with a configuration and an unanswered user statement. Each event begins with its ID and UTC timestamp.

```lisp
(let minds
  '{"k7p4m2qx"
    (("b4p8x2kw" "2026-12-15T10:00:00Z" configure
      {provider "test" model "echo" thinking_level none})
     ("v3x7m9qa" "2026-12-15T10:00:01Z" statement
      {role user text "hello"}))})
```

Read the log with `clave run 'minds'`. The server appends an assistant statement containing `"hello"`, a usage record with zero cost, and a finish record with `reason end_turn`. All three share a request ID. To continue the conversation, append another user statement to the existing list. Use the two forms below as separate submissions. The temporary binding lets the first form read the current map before the second rebinds it.

```lisp
(let next-minds
  (set minds "k7p4m2qx"
    (append (get-or minds "k7p4m2qx" '())
      '(("w7d2x5mk" "2026-12-15T10:01:00Z" statement
         {role user text "hello again"})))))
(let minds next-minds)
```

r[minds.history-edit]
A mind can use its `clave` tool to revise its own entry in `minds`. Its next inference uses the revised conversation. A tool write to another mind fails even if that mind is idle. From `clave run`, you can edit any mind, including one with an active stream or a pending tool call.

### Evaluating Clave inside a mind

A mind can call the `clave` tool with one S-expression as its `source`. It reads and writes the shared globals. Inspect the mind history to see the original source and the saved result of each invocation. With the local test provider, choose model `"tool"` to send source directly. Its `(calls "source" ...)` message format requests a batch.

```lisp
(let demo (mind/new "tool"))
(mind/send demo (print '(calls "(cond ((let x 1) x))" "x"
                               "(cond ((let saved x) (cond ((let x (+ saved 1)) x))))" "x")))
(get minds demo)
```

r[minds.tool-entry]
Each new invocation occupies one `tool_call` entry. Its payload’s `status` changes from `queued` to `running`, then to `ok` or `error`. Once the call suspends, `(peek (get payload 'result))` samples its progress. When the call finishes, `result` holds the settled Lisp value or the fault reason. Earlier successful results retain the value they had when the call completed.

Submit the forms separately. The four calls return `1 1 2 2`. Each `cond` selects `x` after its binding has been installed. The temporary `saved` binding reads the earlier value of `x` before rebinding it.

## Observing an evaluation with `peek`

r[peek.source]
`(peek expression)` observes an expression using the available values of its dependencies. A registered source occurrence, such as one stored in a mind tool-call entry, selects that recorded call. Keeping an alias preserves the association. Parsing or constructing another equal expression creates a different occurrence. Peeking ordinary data returns its current value. Each function call gets its own frame, even when another call uses identical arguments. For `(let id (fn (n) n))`, the same body occurrence of `n` gives `1` in `(id 1)` and `2` in `(id 2)`. Aliasing the function with `(let alias id)` preserves its identity, so `(= alias id)` yields `true`. Evaluating another `(fn (n) n)` creates a distinct function.

r[eval.fresh]
Every explicit `eval` starts a fresh invocation in its caller’s scope, including when the same stored expression is evaluated twice in that scope. Each invocation of `gensym` produces a fresh symbol. Binding its result once lets aliases share that symbol.

```lisp
(do
  (let form '(gensym) saved (eval form) alias saved)
  (list (= (eval form) (eval form))
        (= saved alias)))
; (false true)
```

r[peek.observation]
Consider `(list clock (list output))`, where the host supplies a clock and the progress of one running command. If the clock reads 100, successive peeks can return `(100 ("h"))`, `(100 ("hel"))`, and finally `(100 ("hello"))`. A fresh invocation samples its own clock. Ordinary evaluation waits at the output read and returns the final list even when nobody peeks. The source signals completion explicitly and can settle without changing its last sample.

r[peek.dependencies]
A preview follows the forms evaluation actually selects. A changing condition can change which branch appears. Preview bindings are private. When a preview needs an effect that ordinary evaluation has yet to start, it leaves that call as source in the surrounding expression. For example, observing `(list output (start-job))` can yield the data `(list "hel" (start-job))`. Ordinary evaluation starts the job only after the preceding output settles.

To inspect the first tool call from the preceding example, submit the following expression. It returns the saved observation `1` even after the later call binds `x` to `2`.

```lisp
(do
  (let history (get-or minds demo '())
       calls (filter (fn (event) (= (get-or event 2 ()) 'tool_call)) history)
       payload (get-or (first calls) 3 {}))
  (peek (get-or payload 'source ())))
```

### Watching a binding

r[volatile.binding]
A `let` can bind an in-progress value. For a host supplying `slow-print`, submit `(let x (string-append (slow-print 500 "hello, ") (slow-print 500 "world!")))`. While it runs, a second client can submit `(peek x)`. The first call's partial output and the second call's source can appear together. Once the second starts, the preview can produce strings such as `"hello, wo"`. At completion, both `x` and `(peek x)` yield `"hello, world!"`.

r[volatile.alias]
Binding `y` to pending `x` shares its invocation. Rebinding `x` to 42 leaves `y` observing the original work. A terminal fault stays with that invocation and subsequent ordinary reads and peeks report the same fault. A successful terminal value can be read directly.

r[volatile.demand]
Only dependencies of the requested result delay its delivery. For example `(do (let x (slow-print 500 "hello")) 42)` can return 42 while the work continues. Ordinary code needs no explicit await. Calls preserve left-to-right demand and each effect starts once. If `x` is 1 and another client binds it to 2 while `(list x output x)` waits for `output` to finish with 7, the result is `(1 7 2)`. A local binding made before the wait keeps the value it captured.

With a demo host supplying `slow-print`, run the producer in one shell and inspect it from another connected to the same peer. Redirecting the producer’s output hides the complete scope map returned by a top-level `let`.

```sh
clave run '(let x (slow-print 500 "hello"))' >/dev/null
# In the second shell, while the producer is running
clave run '(peek x)'
```

By comparison, `(do (let local-output (slow-print 500 "hello")) 42)` returns 42 and the local binding expires. Another client can observe a binding published at top level.

r[peek.private-initializer]
Peeking a forward reference in a recursive `let` keeps the preview’s initializer state private. In `(do (let a (peek b) b (gensym)) (type-of b))`, the result is `symbol`. The ordinary initializer still runs once even if a preview previously reached it.

## Discovering hands

r[hands.discovery]
Read `hands` to get a fresh map of connected iroh hand IDs to descriptions of the form `"user@hostname:path"`. Use `(keys hands)` to list the IDs. The path is the hand process's working directory. With no connected hands the map is empty. A previously sampled map retains its original entries.

r[hands.bash]
Call `(bash hand-id command)` for a 10-second budget, or supply a whole number of seconds from 1 to 28,800 as the third argument. Calls on the same hand can overlap. The underlying native is `(run-bash-on-hand hand-id timeout command)`. Ordinary demand waits for completion. A preview of an active invocation returns `{status running output "..."}`. Terminal statuses are `exited`, `timeout`, and `disconnected`. **Review.** A command refused by the hand or a local launch failure returns `status error` with its reason in `output`. An exited result also contains `exit_code`, including nonzero exits. An alias or preview shares the existing invocation.

r[hands.spill]
The native returns the full result. The `bash` wrapper checks the UTF-8 byte length of the settled `output` string against the configurable global `bash/output-limit` (default 131072 bytes). At or below the limit, return the result map. Above it, bind the full map to a fresh random, collision-checked global symbol and return `(error <symbol>)` as ordinary Lisp data. Given a saved reply named `reply`, use `(eval (first (rest reply)))` to retrieve the spilled result map. Previewing a running job exposes partial output without creating spill bindings.

A mind’s `clave` tool has a separate 300-second deadline. For longer work, publish a binding and return an independent value in the same invocation, for example `(cond ((let job (bash hand-id "sleep 600" 900)) 'started))`. A later invocation can inspect `(peek job)` or read the settled binding.

### Watching state

Use `clave query 'score' '(length (keys minds))'` to print the current values and watch them as the server publishes new state. Each output line is one value. Use `(peek job)` to sample a pending job. Submit changes with `clave run`; a write attempted by a query closes that subscription.
