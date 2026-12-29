# Clave language

A form is a value. Numbers, strings, blobs and maps evaluate to themselves. A symbol reads a binding. A nonempty list calls its first element with the remaining elements as arguments. Quote a form to keep it as data.

```lisp
(do
  (let add-offset (fn (x y (offset 10)) (+ x y offset)))
  (let add-two (add-offset 2))
  (add-two 3))                         ; 15
```

`do` evaluates forms left to right in the current scope. `let` binds alternating names and values, also left to right. At the root, successful bindings persist across requests. `((fn () …))` opens a local frame and returns its last result. A function captures its locals and looks up globals when called. A missing required argument produces a wrapper closure that calls the original function. Optional defaults run once enough required arguments arrive. A final `& name` collects the remaining arguments.

When upgrading stored Lisp, rename sequencing calls from `begin` to `do`. Replace a former local `(do forms…)` with `((fn () forms…))` where its bindings must stay local. Review saved functions and macros, including forms they generate. Quoted data can contain the same symbols without naming an operation.

| Form | Rule |
| --- | --- |
| `(quote form)`, `'form` | Return the form as data. |
| `(if test yes no)` | Evaluate one branch. The symbol `false` selects the second. |
| `(fn (params...) body...)` | Evaluate arguments in the caller and execute the body with lexical locals. |
| `(macro (params...) body...)` | Bind the original operand forms and evaluate the resulting expansion in the caller. Quasiquote supports unquote and splicing. |
| `(apply f arg... tail)` | Append the elements of the final list to the arguments and invoke the callable. |
| `(eval form)` | Explicitly evaluate the resulting form with the caller’s authority. An external returning source returns data until the caller takes this step. |
| `(peek form)` | Observe current samples. At the first reached impure callable or binding/lock change, return its original call as data and leave that peek. Operands stay unevaluated. A newly started query waits for its first sample. |
| `(lock m key)`, `(unlock m key)` | Walk literal object keys from the root. A lock belongs to its entry and follows persistent copies. The owner or a current member of the global `clave/admin-keys` registry may change an ordinary lock. |
| `(clave/locked-by m key)` | Return the protecting public key as a hex string, or `false`. |

`clave/is-pure` and `clave/is-unwindable` inspect effects against current bindings. A function containing `let` can be unwindable while impure. An external mutation is neither. An unresolved callee receives the conservative answer. `clave/is-external` inspects the value itself. `clave/is-volatile` also looks inside collections and captured locals. `clave/is-plain` accepts numbers, symbols, strings, blobs, and recursively plain lists and maps. A settled call counts as plain when its terminal value is plain. A preview or terminal fault does not. These forms inspect without invoking the operand.

Rust callers can use `evaluate_read_only(&scope, &form)` to evaluate a persistent snapshot. Reaching a `let` binding, lock change, external mutation or impure native aborts immediately, including in a local frame. An untaken branch can contain a write. An ordinary function call can still bind its parameters.

The root is an object. If Alice locks `m.a`, Bob can bind `n` to `(assoc m 'b 3)`. Both objects retain Alice’s lock on `a`. Replacing an ancestor checks its protected descendants. Owner identity comes from the authenticated caller.

## Read the implementation

Start with [Value](src/value.rs) for the available data and [Scope](src/scope.rs) for name lookup. The [primitive registry](src/registry.rs) defines every stock handler, operand convention and effect rule. Reserved names denote their built-in callable in every position. Other symbols select the nearest local binding, then the global binding. Validation checks the selected callable’s operands. [Evaluation](src/eval.rs) dispatches calls. [Functions](src/function.rs) handles parameter binding and constructs partial wrappers. [Analysis](src/analysis.rs) inspects values, calls and effects. [Objects](src/object.rs) defines lock inheritance and rebinding. The host supplies native bindings and serves external calls.

## Concurrent evaluation

An `Interpreter` owns the published root on its creating thread. The writer evaluates changes and publishes a new persistent object. `Interpreter::read` captures the current root and runs read-only evaluation on a worker pool. Existing reads keep their captured bindings while new reads see the latest publication. Pending externals still share their live sample stream. Drop a read handle to cancel a suspended read.

## Defining Rust primitives

Use a static `Primitive` with `function` for evaluated values, `form` for raw operands with evaluator control, or `expander` for raw operands that produce caller-evaluated syntax. All three install with `scope.install(&DEFINITION)?`. Each handler receives a `Call` and its operands. `call.eval(form)` preserves the caller’s frame, depth, read-only mode and preview behavior. A read-only host call requires both `NativeEffect::Pure` and explicit `Host::pure_native` approval of the definition’s name, including calls through aliases. Inspection never runs a transformer. The [integration example](tests/primitives.rs) exercises all three conventions.
