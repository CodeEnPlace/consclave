# Command output and supplied prelude

r[cli.output]
**Review.** On success, print the last script’s value as an S-expression followed by a newline and exit zero. On an abort, write the failing path and reason to stderr and exit nonzero. A script that returns an ordinary tagged error has completed evaluation successfully.

r[prelude.chain-syntax]
**Review.** `(? result continuation)` evaluates the result expression once. Given `(ok value)`, it calls the continuation with the unwrapped value and yields its result. Given `(error reason)`, it returns that pair and skips the continuation expression entirely.

r[prelude.library]
**Review.** The supplied prelude exports `do`, `?`, `ok`, `error`, `not`, `and`, `or`, `=`, `<`, `>`, `>=`, and `+`. Its GC registry retains those names and the initial public primitives. Programs can extend the registry by rebinding `prelude` to a persistent update.
