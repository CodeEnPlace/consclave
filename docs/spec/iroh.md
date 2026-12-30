# Clave over iroh

r[server.identity]
At startup the kernel prints its public endpoint ID and any available direct address. Its identity survives restart at the same key path, which defaults to `identity.key` in the state directory. A key file must contain 32 bytes and permit only owner access on Unix.

r[server.relay]
Kernel, hand and REPL use the relay selected by `--relay-url`, then `CLAVE_RELAY_URL`, then the iroh default. A configured relay URL needs an HTTP or HTTPS scheme and a host.

## Requests and external calls

r[server.transport]
On `clave-kernel/4`, an authenticated peer opens one bidirectional stream per request and sends one UTF-8 S-expression: `(mutation form)`, `(query form)` or `(subscription form)`. The kernel evaluates the operand under the authenticated peer’s identity. Each top-level control message is a parenthesized form of at most 64 MiB. Its matching close terminates the message. Readers handle partial and adjacent forms independently of stream chunks or line endings.

r[wire.reply]
A one-shot query or mutation returns exactly one `(ok (final value))` or `(error payload)`. A stream delivers each `(ok (sample value))` immediately, including values which themselves resemble wire messages. A final value or error is terminal. A receiver still expecting a reply reports a premature close as a fault.

r[server.query]
A query returns one read-only result. A subscription returns an initial sample and sends changed values as it observes root or external updates. Closing its stream ends the subscription.

r[wire.plain]
Only recursively plain Lisp data crosses the connection. Returning a callable from a client mutation faults before its bindings become visible. Returned source remains data until a recipient evaluates it.

r[external.handle]
`(clave/external-query "SERVICE_KEY")` and `(clave/external-mutation "SERVICE_KEY")` select a single service by its iroh public key. Each service uses a distinct key. The provider uses a separate caller key for its own kernel requests and publishes handles through ordinary Lisp bindings.

r[external.connect-timeout]
When an external call needs a new connection to its provider, it fails with a timeout error if the connection is still pending after five seconds.

r[external.invocation]
On `clave-external/1` the service connects to the configured kernel and sends `(register)` on a unidirectional stream. After recording the authenticated service key and route, the kernel acknowledges readiness on a fresh unidirectional stream with `(ok (final ()))`. Each subsequent invocation gets its own bidirectional stream on that connection. The kernel prefixes the request with the initiating caller’s raw 32-byte iroh key and then sends `(query arguments)` or `(mutation arguments)`. The operand is a list of evaluated argument values. The service takes the forwarded identity as an assertion from the authenticated kernel on this connection. A kernel can also dial a service which independently listens on the external ALPN. Such a listener authenticates its forwarding kernel before accepting caller assertions. Invocations addressed to a kernel key receive a terminal error. They cannot register the dialer as a service.

r[external.samples]
Each `(ok (sample value))` replaces the current sample. `(ok (final value))` settles the invocation for all aliases. A provider may answer `(ping)` with another sample. An `(error payload)` or disconnect before settlement faults the invocation.

r[blob.transfer]
Only the dedicated binary blob ALPN `clave-kernel/1` accepts get (5) with an eight-byte ID and put (6) with raw bytes through FIN. Put returns the ID. Blobs can exceed 64 MiB. A download replaces its destination only after digest verification.

r[blob.frames]
A blob reply frame starts with a one-byte tag and a four-byte big-endian payload length, followed by up to 64 MiB of payload. Tag 0 carries a chunk, 1 completes the transfer and 2 carries an error message. A successful get ends with an empty completion frame.

## REPL client

r[cli.form]
`clave-repl` takes a mode and one form argument. `--peer` selects the kernel and `--identity` selects a persistent client key. Their environment defaults are `CLAVE_PEER` and `CLAVE_IDENTITY`.

r[repl.mode]
`mutation` evaluates once with write access. `query` reads once. `subscription` stays connected for the initial sample and later changes.

r[cli.output]
The REPL flushes one line per sample or final Lisp value to stdout as soon as its envelope arrives. A fault goes to stderr and the process exits unsuccessfully.
