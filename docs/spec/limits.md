# Evaluation limits

r[limits.evaluation-depth]
**Review.** At most 32 evaluator and quasiquote traversal frames may be active at once in one evaluation. Non-tail evaluation of operands, function bodies, macro transformers, and binding initializers uses this shared budget. Returning to a caller restores its budget. Tail calls reuse the current evaluation frame. Exceeding the limit aborts the transaction with the reason `evaluation nesting limit exceeded`. The guard targets host thread stacks of 2 MiB or larger.
