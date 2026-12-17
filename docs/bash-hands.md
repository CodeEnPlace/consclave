# Bash and hands — design notes

The CLI implements hands. The [language guide](spec/clave.md#running-a-mind) and [engine rules for volatile bindings](spec/engine.md#publishing-volatile-bindings) describe the existing evaluation model.

## Interface and execution

- A hand is a long-running `clave hand --peer <core-peer-id>` process. It connects to the configured core over iroh and registers. The hand’s peer ID identifies it. The hand trusts that core, and callers admitted to the core can use its hands.
- The host native is `(run-bash-on-hand hand-id timeout command)`. It takes one Bash source string. The Lisp helper `(bash hand-id command [timeout])` supplies the default timeout. Ordinary evaluation waits for the terminal result when demanded. An agent receives that result in its tool response.
- The Bash timeout starts at launch, defaults to 10 seconds in the wrapper, and accepts up to 8 hours. The mind tool has its own 300-second deadline. A published background job can outlive that deadline.
- Each invocation starts independently in a fresh Bash process in the hand’s startup directory. Commands overlap on one hand and share its filesystem. Shell variables and working directory changes stay local to each process. Calls to an offline hand fail immediately.
- The wrapper measures settled output in UTF-8 bytes. Above `bash/output-limit` (initially 131072), it stores the full map in a fresh global binding and returns `(error <symbol>)`.
- The hand streams all combined stdout and stderr to the core without an output cap or truncation. While Bash runs, a preview yields `{status running output "..."}`. A normal exit yields a value such as `{status exited exit_code 1 output "..."}`. Nonzero exit is a process outcome. Timeout yields `{status timeout output "..."}`. Losing the connection yields `{status disconnected output "..."}` with the output received by the core. Both omit `exit_code`.
- On disconnect the core errors all outstanding calls. The hand terminates its active invocation process groups and waits for reconnection. A reconnect starts a new session.

## Discovering hands

The top-level External `hands` resolves on each read to an immutable map from iroh peer ID strings to `"user@hostname:path"` strings. Use `(keys hands)` to discover hand IDs and `(get hands hand-id)` to read one description. With no registered live hands, `hands` yields `{}`.

The core adds an entry when a hand registers on a live iroh connection and removes it when that connection is lost. A reconnecting hand registers its current description again. A late disconnect from an older connection must preserve the newer registration. While connected, the hand reports changes to its user, hostname or working directory automatically. The path describes the hand process’s working directory. A `cd` inside a child Bash process is local to that command.

## Visibility and transactions

A caller can publish a pending binding such as `(let job (bash hand-id "pwd"))`. Another client can inspect it with `(peek job)`. For a mind tool call, the UI can also peek the recorded source occurrence. Both observe the same execution. Peeking must never launch another command.

Host filesystem effects can survive a later Lisp fault. If the core restarts, an unfinished volatile binding restores as an interrupted fault. The core must never replay the command to reconstruct its output.
