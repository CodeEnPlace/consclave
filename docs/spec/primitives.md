# Primitive contracts

These rules fill in primitive contracts for design review.

r[primitive.operands]
**Review.** Strict primitives evaluate their operands left to right, threading the caller's updated scope into the next operand. Fixed-arity primitives reject incorrect counts before evaluating any operand. Type mismatches abort evaluation unless the operation specifies a tagged error for that input.

r[primitive.logic]
**Review.** `(nand a b)` accepts two boolean symbols and returns the negation of their conjunction. `(<= a b)` compares two values using the language's total value order. `(type-of value)` returns one of the symbols `number`, `symbol`, `string`, `list`, `map`, `external`, `native`, or `function`. Booleans have type `symbol` and macros have type `function`.

r[primitive.number]
**Review.** `(- a b)`, `(* a b)`, and `(/ a b)` take two numbers in operand order. `(floor number)` rounds a number down. Operations use the IEEE 754 behavior of 64-bit floats. Division by either signed zero returns `(error "division by zero")`. Other quotients return `(ok quotient)`.

r[primitive.list]
**Review.** `(list values ...)` collects its values in order and may be empty. `(cons value list)` prepends to a list. `(first list)` returns the first element and faults on an empty list. `(rest list)` drops the first element, with an empty list yielding an empty list.

r[primitive.collection]
**Review.** `(get collection key)`, `(set collection key value)`, `(del collection key)`, and `(keys collection)` accept maps and lists. Map keys are values. List keys must be numbers, with integer indices starting at zero. `get` returns `(ok value)` when present or a tagged error with a string reason for an absent key or invalid numeric index. `set` inserts or replaces a map entry or replaces a list element. `del` removes a map entry if present or removes a list element and shifts all subsequent elements left. Both return the updated collection directly and fault on invalid list indices. `keys` returns keys in total value order for maps and ascending index order for lists.

r[primitive.text]
**Review.** All four text primitives are unary. `string->list` yields the string's Unicode scalar values as numbers. `list->string` yields `(ok string)` when every element represents a Unicode scalar value, or `(error "invalid Unicode scalar value")` otherwise. `string->symbol` uses the string verbatim as the symbol name and faults if it starts with U+0000, the prefix reserved for generated symbols. `symbol->string` returns the symbol name.

r[primitive.serialization]
**Review.** `(read string)` uses the language reader to parse exactly one form and returns `(ok form)` or `(error reason)` with a string diagnostic. `(print value)` uses the language printer and returns its output as a string.
