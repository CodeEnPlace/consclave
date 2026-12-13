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

## Review and replay

| Accepted change | Replay using the revised prelude |
|---|---|
| `if` | The first invoice expression now yields `90` as written. The full helper returns `(10500 11500 8000)` across its three discount cases. Unselected branches can contain unbound names. |
| `map`, `filter`, `reduce`, `reverse` | Using Clave’s `fn` for callbacks, the sequence trial produced squares `(1 4 9 16 25)`, selected `(9 16 25)`, and summed them to `50`. A left fold supplies the common traversal; reverse restores output order after prepending. Tests cover empty inputs and a 1,024-element pipeline. |
| `get-or`, `string-append` | A missing field yields `"Default"`, a stored `false` survives lookup, and a three-piece label yields `"Theme: 夜!"`. Review exposed a fallback running in a private function scope. A regression now verifies that bindings created by the selected fallback are visible to its caller. |

The settings probe’s original three-argument `get` and `str` spellings still require translation. The separate `get-or` preserves the two-argument tagged-result API; `string-append` accepts strings and supports any number of parts. The trials support teaching Clave’s binding, quoting, and boolean conventions early. They provide limited evidence about dialect preferences beyond these three tasks.

## Iterated blind tasks

Each participant received a task and the CLI invocation, wrote down a first expression and expected output, ran it against the supplied prelude, and reported a verdict before consulting the project. A successful rewrite after reading the guide does not change a first-use verdict. The stopping condition is at least two **unsurprised** verdicts from the same trio.

| Round / revision | Task | First-use observation | Verdict |
|---|---|---|---|
| 1 / `3968dca7` | Count attendees and check two names | Expected 4, yes, no. A binding-list `let` aborted before `length` or `member` ran. | Surprised |
| 1 / `3968dca7` | Join two job batches and split off the head | Expected `(build (test package deploy))`. Binding-list `let` aborted. Retrying with Clave bindings exposed the missing `append`. | Surprised |
| 1 / `3968dca7` | Produce singular and plural ticket messages | The agent submitted a definition and two print calls. The reader rejected the second top-level form. With the guide, one `do` produced both messages. | Surprised |
| 2 / `c4b0a19a` | Route a blocked sender | `(print (if (member 'echo '(atlas echo heron)) 'quarantine 'deliver))` selected the predicted route. The agent predicted bare `quarantine`; the CLI printed `"quarantine"` because `print` returns a string. It described this as a minor display difference. | Unsurprised |
| 2 / `c4b0a19a` | Calculate the minutes from 09:40 to 11:05 | Expected 85. Binding-list `let` again failed with `let expects a symbol key` before arithmetic ran. | Surprised |
| 2 / `c4b0a19a` | Finish a playlist and add the encores | `(append (cdr '(overture bridge finale)) '(reprise coda))` returned exactly `(bridge finale reprise coda)`. | Unsurprised |

**Result.** Round 1 scored 0/3. After review, the prelude gained list `length`, `member` (the first matching suffix or `false`), variadic `append`, and `car`/`cdr` aliases. Round 2 met the stopping condition with 2/3 self-reported unsurprised and 1/3 exact first-output predictions. The tasks changed between rounds, so the score describes these trios rather than measuring a controlled improvement. Binding-list `let` was the most persistent mismatch, independently attempted by three of the six agents.
