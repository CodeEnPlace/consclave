# Prelude usability trials

Three Sol agents tried the release binary at jj revision `6bea860c`. Each had its own workspace, a task, and the command for launching a script. Each wrote down expressions and predicted results before reading the language guide, prelude, or interpreter. These are first-use observations from three agents with different Lisp conventions in mind.

| Task | First attempt | What Clave did |
|---|---|---|
| Transform and sum numbers | Build a list, square with `map`, select with `filter`, sum with `(reduce + 0 xs)` | `list` produced the expected data. Each higher-order operation failed with an unbound operator. |
| Calculate a discounted price | `(if (> 120 100) (- 120 30) 120)` | Expected `90`. The comparison worked on its own and returned `true`; the conditional failed on unbound `if`. |
| Read settings and make a label | `(get {:theme "dark"} :theme)`, then a three-argument lookup for a missing key and `(str "Theme: " "dark")` | The map literal parsed. Lookup tried to resolve the free symbol `:theme`; three-argument `get` failed its arity check; `str` was unbound. Binary `+` behaved as predicted. |

## Language conventions behind the surprises

- The sequence and invoice trials both tried binding lists such as `(let ((x 7)) ...)`. Clave takes alternating names and initializers. A function body or `do` supplies the surrounding local scope. Name a function with `(let f (fn (x) ...))`.
- The invoice trial expected Scheme’s `#t`, `#f`, and `else`. Clave uses the symbols `true` and `false`; a final `(true fallback)` clause handles the default case in `cond`. The guide let the agent complete its invoice with the original prelude.
- The settings trial expected a colon-prefixed key to evaluate to itself. Map literals already contain data; arguments to `get` are evaluated. A quoted lookup such as `(get {:theme "dark"} ':theme)` yields `(ok "dark")`. Missing keys yield tagged errors. In a condition, zero is truthy, as the agent predicted.

The language guide covers those conventions. The prelude changes target the operations the agents needed to finish their programs.
