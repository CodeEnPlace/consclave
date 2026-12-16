# Bash and hands — design notes

These notes record the proposed interface and the decisions from the design discussion. General async evaluation is still under discussion.

## Interface and execution

- A hand is a long-running `clave hand --peer <core-peer-id>` process. It connects to the configured core over iroh and registers. The hand’s peer ID identifies it. The hand trusts that core, and callers admitted to the core can use its hands.
- The host native is `(run-bash-on-hand hand-id timeout command)`. It takes one Bash source string and returns a live promise. The Lisp helper `(bash hand-id command [timeout])` awaits it internally. An agent using the helper receives the final result in its ordinary tool response.
- Timeout is in seconds, defaults to 10, and has a maximum of 300. Measuring from process launch and killing the process group on expiry were proposed.
- A hand runs commands sequentially. Each command gets a fresh Bash process in the hand’s startup directory. Files persist across commands. Shell variables, options, and changes to working directory last for that invocation.
- The hand streams combined stdout and stderr to the core. A normal exit yields a value such as `{status exited exit_code 1 output "..."}`. Nonzero exit is a process outcome. Timeout and disconnect can both be terminal without an exit code.
- On disconnect the core errors outstanding calls, the hand drops pending work and stays active. The discussion assumed an already-running command could finish with its result discarded. No automatic retry or result recovery was requested.

## Visibility and transactions

Humans should be able to inspect progress with `clave run` while an agent waits. Other clients can submit work. The promise provides a live view of one invocation. The desired interface requires no additional user-facing run ID. For mind-initiated calls the existing history entry is a possible place to find progress, including for calls hidden inside Lisp helpers.

`await` suspends the calling evaluation. Suspension commits none of its candidate Lisp state. Resolution resumes that evaluation, and successful completion commits the result. A later Lisp fault discards its staged bindings. Work already performed by the host, including filesystem effects, can survive that fault.

## Questions carried into the async design

A tool-call entry already identifies an evaluation and stores its literal source. Parsing that source can identify syntax. Only execution reveals which branch ran, how often a helper was called, and which promises currently exist. The representation and lifetime of that runtime association are open. Direct client evaluations have no mind history entry.

Other open questions include where live progress resides while the root is uncommitted, what later symbol lookups see after suspension, how concurrent writes interact at commit, and what happens to a suspended evaluation if its observer disconnects or the core restarts. Bounded output and truncation were discussed as implementation options.
