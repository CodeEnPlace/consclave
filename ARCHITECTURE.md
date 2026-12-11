# Clave

- **Core.** Addressable minds live inside the core process, which runs inference for all of them. Each mind’s editable transcript and local Lisp environment stay in core.
- **Evaluation.** The model calls one tool, `lisp(sexp)`. The mind decomposes the form into pending expressions and ready subforms. Hands resolve machine-local work. Core substitutes results until the root resolves.
- **Hands.** Each hand is a stateless worker in a host working directory. `(bash! hand-id script)` handles shell and file I/O there.
- **Replay.** Each evaluation has an ID. Its resolved value enters the transcript. Effect receipts survive transcript edits, so resuming a completed call reuses its result.
- **Toolkit.** Minds define values, functions, and tools with explicit `:local` or `:global` scope. Definitions and their revisions are inspectable. [Lisp forms](LISP.md)
- **Messaging.** Minds discover peers through groups. Direct and group messages wake recipients. Reading a message moves it atomically from the ephemeral inbox into the transcript.
- **Operator CLI.** Run one command against Clave, report its result, and exit.
- **Operator TUI.** Keep an interactive session open to browse active hands, groups, and minds. Exchange direct messages with minds, follow and post to group chatrooms, spawn minds and hands, and inspect core status.
- **Interconnect.** Iroh is the candidate transport. The shared Loro document durably stores global definitions and their history, unresolved cross-process terminal expressions, and mailboxes until consumption.
