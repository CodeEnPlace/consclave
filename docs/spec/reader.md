# Reader and value representation

## Source forms

r[reader.form]
**Review.** The reader must parse exactly one form as data. Unicode whitespace and line comments introduced by `;` separate forms. A line comment ends at CR, LF, or end of input. Whitespace and comments may precede or follow the form. Empty input, trailing forms, and malformed syntax must return a reader error with a zero-based UTF-8 byte offset.

r[reader.atoms]
**Review.** An unquoted token ends at whitespace, a line comment, a parenthesis, a brace, a double quote, a vertical bar, an apostrophe, a grave accent, or a comma. Decimal numbers accept an optional sign and require digits on at least one side of an optional decimal point. An exponent is optional and starts with `e` or `E` followed by signed or unsigned decimal digits. The reader also accepts the case-insensitive names `inf`, `infinity`, and `NaN` with an optional sign. Other nonempty tokens are symbols. Double quotes delimit strings and vertical bars delimit symbols subject to the reserved symbol prefix.

r[reader.escapes]
**Review.** Strings and vertical-bar symbols accept `\\`, `\"`, `\|`, `\n`, `\r`, `\t`, `\0`, and `\u{digits}`. A Unicode escape must have one to six hexadecimal digits naming a Unicode scalar value. Unknown or incomplete escapes and unterminated strings or vertical-bar symbols are reader errors.

r[reader.collection]
**Review.** Parentheses delimit a list. Braces delimit a map whose forms alternate between keys and values. Empty collections are valid. Map keys and values are stored as read. When keys compare equal, the last value wins. An unmatched delimiter or a map key without a value is a reader error.

r[reader.quote]
**Review.** The reader expands apostrophe, grave accent, comma, and comma-at prefixes by wrapping the next form in a two-element list headed by `quote`, `quasiquote`, `unquote`, and `unquote-splicing`, respectively. Prefixes can nest and each requires an operand. Evaluation determines the meaning of the resulting lists.

r[reader.depth]
**Review.** The reader supports up to 256 nested lists, maps, or prefix abbreviations around a form. Greater nesting returns a reader error.

## Printing

r[reader.roundtrip]
**Review.** Printing numbers, ordinary symbols, strings, and collections made of those values must produce a form that reads back as an equal value within the reader's nesting limit. Print maps in ascending key order. Use a vertical-bar symbol when bare syntax would split the symbol or read it as a number.

r[reader.host-repr]
**Review.** Print a native as `(native "name")`, an external as `(external "name")`, and a user function or macro as `(function)`. The name uses ordinary string escaping. Reading these representations yields list data.

r[reader.generated-symbol]
**Review.** A leading U+0000 is reserved for the runtime's generated symbol names. The reader must reject bare and vertical-bar symbols with this prefix. Print a generated symbol as `(generated-symbol "name")`, with the internal name following U+0000 encoded as a string. Reading this representation yields list data.

## Value order

r[value.order]
**Review.** Any value may serve as a map key. Value equality means two values compare equal. Across kinds the total order is number, symbol, string, list, map, external, native, function. Symbols and strings compare lexicographically by Unicode scalar value. Lists compare their members lexicographically. Maps compare their key-value entries lexicographically in ascending key order, comparing each entry's key and then its value.

r[value.number-order]
**Review.** Numbers are IEEE 754 binary64. Finite values and infinities compare numerically. Positive and negative zero compare equal. All NaNs compare equal and follow positive infinity.

r[value.callable-order]
**Review.** Natives with the same name compare equal. Externals with the same name compare equal. Each of these kinds compares unequal names lexicographically. Copies of the same user function compare equal. Distinct user functions compare by creation order.
