# Bash and hands — design notes

Hands are planned. The [language guide](spec/clave.md#running-a-mind) and [engine rules for volatile bindings](spec/engine.md#publishing-volatile-bindings) describe the existing evaluation model.

## Interface and execution

- A hand is a long-running `clave hand --peer <core-peer-id>` process. It connects to the configured core over iroh and registers. The hand’s peer ID identifies it. The hand trusts that core, and callers admitted to the core can use its hands.
- The host native is `(run-bash-on-hand hand-id timeout command)`. It takes one Bash source string. The Lisp helper `(bash hand-id command [timeout])` supplies the default timeout. Ordinary evaluation waits for the terminal result when demanded. An agent receives that result in its tool response.
- Timeout is in seconds, defaults to 10, and has a maximum of 300. Measuring from process launch and killing the process group on expiry were proposed.
- A hand runs commands sequentially. Each command gets a fresh Bash process in the hand’s startup directory. Files persist across commands. Shell variables, options, and changes to working directory last for that invocation.
- The hand streams all combined stdout and stderr to the core without an output cap or truncation. A normal exit yields a value such as `{status exited exit_code 1 output "..."}`. Nonzero exit is a process outcome. Timeout and disconnect can both be terminal without an exit code.
- On disconnect the core errors all outstanding calls. The hand discards its queue and waits for reconnection before accepting fresh commands. The discussion assumed an already-running command could finish with its result discarded. No automatic retry or result recovery was requested.

## Visibility and transactions

A caller can publish a pending binding such as `(let job (bash hand-id "pwd"))`. Another client can inspect it with `(peek job)`. For a mind tool call, the UI can also peek the recorded source occurrence. Both observe the same execution. Peeking must never launch another command.

Host filesystem effects can survive a later Lisp fault. If the core restarts, an unfinished volatile binding restores as an interrupted fault. The core must never replay the command to reconstruct its output.

## Decisions still open

Does the timeout budget include time in the queue, or start when Bash launches? The proposed expiry behavior is to terminate the command’s process group and return the output collected so far. The exact terminal result fields for timeout and disconnect remain to be specified.
