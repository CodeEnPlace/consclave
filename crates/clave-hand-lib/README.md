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

Query `(peek job)` for the current sample, or subscribe to `job` for changes. The hand merges standard output and standard error into a cumulative string. While running it returns `{output "..." exit-code ()}`. On completion the exit code is numeric; timeout returns 124. An unsupported command faults the call before spawning a process.

The command selector admits only `echo`, `ls`, and `cat` and invokes the corresponding executable in `/bin`. Shell quoting groups arguments. Variables, globs, and substitutions are never expanded. File access uses the hand process's OS permissions. Every client connected to the kernel may invoke the hand; the hand authenticates the kernel on its outbound iroh connection.
