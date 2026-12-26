# Clave

Clave runs a persistent Lisp kernel. The REPL, hands and local inference driver connect as authenticated iroh clients. Each mind uses its own key and starts with the test echo provider unless an admin changes the default.

- [Language](crates/clave-lang/README.md)
- [Kernel and external providers](crates/clave-kernel-lib/README.md)
- [Hands](crates/clave-hand-lib/README.md)
- [System requirements](docs/spec/)
- [Architecture](<Clave the path to a kernel.md>)

Start the local inferer with `clave-inference --peer <kernel-address> --state ./mind-keys`. After it prints `ready`, insert an empty record in `minds` under a freshly generated eight-character lowercase alphanumeric ID, for example `(begin (let minds (assoc minds "u4j8p2cx" {})) true)`. The inferer prints the ID and invocation binding. The record’s `endpoint` field identifies the key that owns its transcript. Reuse the state directory across restarts.

Cargo builds the crates named `clave-*`. The retired `clave_core` and `clave_cli` sources remain under `crates/`.
