# Clave hand

Start a kernel, then start the hand with the printed peer address. The hand prints its new binding name after registration succeeds.

```sh
cargo run --bin clave-hand -- --peer "$CLAVE_PEER" --identity ./hand.key
```

Use the printed name in a mutation. Command paths are relative to the hand process's working directory. The timeout is in seconds.

```lisp
(hand/a7k3m2qx 'version)
(hand/a7k3m2qx 'public-key)
(begin (let job (hand/a7k3m2qx 'bash '(5 "cat 'my file.txt'"))) 'ok)
```

Query `(peek job)` for the current sample, or subscribe to `job` for changes. The hand merges standard output and standard error into a cumulative string. While running it returns `{output "..." exit-code ()}`. On completion the exit code is numeric; timeout returns 124. A launch failure faults the call before any output is produced.

The command string is passed to `bash -c` unaltered, so pipelines, redirection, substitution, and expansion all behave as they do in an interactive shell. File access uses the hand process's OS permissions. Every client connected to the kernel may invoke the hand; the hand authenticates the kernel on its outbound iroh connection.

## Binary output

Use `bash-blob` with the same timeout and command syntax as `bash`. For example, if `generate-image` writes a PNG to standard output, evaluate this mutation with the hand's printed name:

```lisp
(hand/a7k3m2qx 'bash-blob '(30 "generate-image"))
```

The hand emits no volatile samples. On success it returns a single `#blob:` handle for the exact stdout bytes stored in the kernel. Stderr stays separate. A nonzero exit or timeout discards stdout and faults with the exit code and bounded stderr.

Pass the returned handle to `blob-get` to write the original bytes to a file:

```sh
clave-kernel-bin blob-get "$CLAVE_PEER" '#blob:0123456789abcdef' image.png
```
