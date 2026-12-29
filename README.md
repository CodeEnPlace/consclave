# Clave

Clave runs a persistent Lisp kernel. The REPL, hands and local inference driver connect as authenticated iroh clients. Each mind uses its own key and starts with the test echo provider unless an admin changes the default.

- [Language](crates/clave-lang/README.md)
- [Kernel and external providers](crates/clave-kernel-lib/README.md)
- [Hands](crates/clave-hand-lib/README.md)
- [System requirements](docs/spec/)
- [Architecture](<Clave the path to a kernel.md>)

Start the local inferer with `clave-inference --peer <kernel-address> --state ./mind-keys`. After it prints `ready`, insert an empty record in `minds` under a freshly generated eight-character lowercase alphanumeric ID, for example `(do (let minds (assoc minds "u4j8p2cx" {})) true)`. The inferer prints the ID and invocation binding. The record’s `endpoint` field identifies the key that owns its transcript. Reuse the state directory across restarts.

Send mail with `(mail/send "u4j8p2cx" "Review the patch")`. For a retriable send, supply a stable message ID as the middle argument. Each recipient finishes its current turn, then takes one message through its ordinary Lisp tool runner. The mailbox is shared kernel data. Deployments can customize idle behavior with the read-only `(minds/wake id)` and mutating `(minds/on-terminal id)` hooks.

For a kernel upgraded from local-frame `do`, review stored Lisp using the [sequencing migration notes](crates/clave-lang/README.md). In particular, the stock `mail/send`, `mail/take-form` and `mail/schedule` definitions generate code using the former sequencing form. Startup preserves their locks. A kernel admin can install each updated definition from [mail.cl](crates/clave-inference-lib/src/setup/mail.cl) inside `(do … true)`; apply the same source migration manually to any deployment-specific versions.

Open the terminal chat with `clave --peer <kernel-address> --identity ./operator.key`. Use an identity authorized to edit the mind’s transcript. Esc leaves the composer. In Normal mode, Esc halts inference and Tab switches between the sidebar and chat. Use hjkl to navigate the tree and HJKL to move entries. In chat, j/k select messages, cc edits, dd deletes, and dG deletes through the end. Enter or i opens the composer. Page Up, Page Down, and the wheel scroll chat. Ctrl-C exits. See [the TUI spec](docs/spec/tui.md).

Cargo builds the crates named `clave-*`. The retired `clave_core` and `clave_cli` sources remain under `crates/`.
