# Clave hand

Start a kernel, then start the hand with the printed peer address. The hand prints its new binding name after registration succeeds. With `--identity ./hand.key`, its external service key lives in `hand.key` and its outbound caller key in `hand.key.caller`.

```sh
cargo run --bin clave-hand -- --peer "$CLAVE_PEER" --identity ./hand.key
```

Use the printed name in a mutation. Command paths are relative to the hand process's working directory. The timeout is in seconds.

```lisp
(hand/a7k3m2qx 'version)
(hand/a7k3m2qx 'public-key)
(do (let job (hand/a7k3m2qx 'bash '(5 "cat 'my file.txt'"))) 'ok)
```

Query `(peek job)` for the current sample, or subscribe to `job` for changes. The hand merges standard output and standard error into a cumulative string. While running it returns `{output "..." exit-code ()}`. On completion the exit code is numeric; timeout returns 124. A launch failure faults the call before any output is produced.

Each call runs the supplied string in a new noninteractive `bash -c` process with stdin connected to the null device. File access uses the hand process's OS permissions. Every client connected to the kernel may invoke the hand. The hand accepts invocations on its authenticated connection to that kernel. Blob uploads use the caller key on the dedicated binary protocol.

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
