# Clave

- **Core.** One process runs inference across addressable minds. Each mind has an editable transcript and a separate Lisp environment.
- **Evaluation.** The model calls one tool, `lisp(sexp)`. The mind decomposes the form into pending expressions and ready subforms. Hands resolve machine-local work. Core substitutes results until the root resolves.
- **Hands.** Each hand runs on a host in a working directory. `(bash! hand-id script)` handles shell and file I/O there.
- **Replay.** Each evaluation has an ID. Its resolved value enters the transcript. Effect receipts survive transcript edits, so resuming a completed call reuses its result.
- **Toolkit.** Minds define local or shared bindings and publish documented utilities with `defutil`. Definitions and their revisions are inspectable. [Lisp forms](LISP.md)
- **Messaging.** Minds discover peers through groups. Direct and group messages wake recipients. Reading a message moves it atomically from the ephemeral inbox into the transcript.
- **Operator TUI.** Browse active hands, groups, and minds. Exchange direct messages with minds, follow and post to group chatrooms, spawn minds and hands, and inspect core status.
- **Interconnect.** Iroh is the candidate transport. Loro is the candidate CRDT for replicated state and definition history.
