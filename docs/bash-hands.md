# Bash and hands — design notes

Hands are planned. The [language guide](spec/clave.md#running-a-mind) and [engine rules for volatile bindings](spec/engine.md#publishing-volatile-bindings) describe the existing evaluation model.

## Interface and execution

- A hand is a long-running `clave hand --peer <core-peer-id>` process. It connects to the configured core over iroh and registers. The hand’s peer ID identifies it. The hand trusts that core, and callers admitted to the core can use its hands.
- The host native is `(run-bash-on-hand hand-id timeout command)`. It takes one Bash source string. The Lisp helper `(bash hand-id command [timeout])` supplies the default timeout. Ordinary evaluation waits for the terminal result when demanded. An agent receives that result in its tool response.
- The timeout starts when Bash launches. Queue time consumes none of the execution budget. The default is 10 seconds and the maximum is 300 seconds.
- Each hand stays up indefinitely and runs one command at a time, FIFO by arrival at the core. Different hands can execute concurrently. Calls to an offline hand fail immediately. Each command gets a fresh Bash process in the hand’s startup directory. Files persist across commands. Shell variables, options, and changes to working directory last for that invocation. On timeout the hand terminates the current Bash process. Once Bash exits, the hand starts the next queued invocation, or waits for work if its queue is empty.
- The hand streams all combined stdout and stderr to the core without an output cap or truncation. While Bash runs, a preview yields `{status running output "..."}`. A normal exit yields a value such as `{status exited exit_code 1 output "..."}`. Nonzero exit is a process outcome. Timeout yields `{status timeout output "..."}`. Losing the connection yields `{status disconnected output "..."}` with the output received by the core. Both omit `exit_code`.
- On disconnect the core errors all outstanding calls. The hand discards its queue and waits for reconnection before accepting fresh commands. The discussion assumed an already-running command could finish with its result discarded. No automatic retry or result recovery was requested.

## Discovering hands

The top-level External `hands` resolves on each read to an immutable map from iroh peer ID strings to `"user@hostname:path"` strings. Use `(keys hands)` to discover hand IDs and `(get hands hand-id)` to read one description. With no registered live hands, `hands` yields `{}`.

The core adds an entry when a hand registers on a live iroh connection and removes it when that connection is lost. A reconnecting hand registers its current description again. A late disconnect from an older connection must preserve the newer registration. While connected, the hand reports changes to its user, hostname or working directory automatically. The path describes the hand process’s working directory. A `cd` inside a child Bash process is local to that command.

## Visibility and transactions

A caller can publish a pending binding such as `(let job (bash hand-id "pwd"))`. Another client can inspect it with `(peek job)`. For a mind tool call, the UI can also peek the recorded source occurrence. Both observe the same execution. Peeking must never launch another command.

Host filesystem effects can survive a later Lisp fault. If the core restarts, an unfinished volatile binding restores as an interrupted fault. The core must never replay the command to reconstruct its output.
