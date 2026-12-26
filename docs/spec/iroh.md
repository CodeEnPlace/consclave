# Clave over iroh

r[server.identity]
At startup the kernel prints its public endpoint ID and any available direct address. Its identity survives restart at the same key path, which defaults to `identity.key` in the state directory. A key file must contain 32 bytes and permit only owner access on Unix.

r[server.relay]
Kernel, hand and REPL use the relay selected by `--relay-url`, then `CLAVE_RELAY_URL`, then the iroh default. A configured relay URL needs an HTTP or HTTPS scheme and a host.

## Requests and external calls

r[server.transport]
On `clave-kernel/3` each request opens an authenticated bidirectional stream. Its first byte selects mutation (0), subscription (1), query (8), external mutation (128), external query (136), blob get (5) or blob put (6). Text modes carry LF-terminated UTF-8 forms of at most 64 MiB before LF.

r[wire.reply]
A mutation or query returns `(ok value)` or `(error payload)`. An error-shaped success stays inside `ok`. A subscription sends bare samples. An error-shaped sample followed by another form is data. An error-shaped final form followed by FIN signals failure.

r[server.query]
A query returns one read-only result. A subscription returns an initial sample and sends changed values as it observes root or external updates. Closing its stream ends the subscription.

r[wire.plain]
Only recursively plain Lisp data crosses the connection. Returning a callable from a client mutation faults before its bindings become visible. Returned source remains data until a recipient evaluates it.

r[external.handle]
`clave/external-query` and `clave/external-mutation` identify a callable by peer key and a nonempty path of strings. A provider can publish the handle with an ordinary binding. Calls can use its existing connection or a new connection to its key.

r[external.connect-timeout]
When an external call needs a new connection to its provider, it fails with a timeout error if the connection is still pending after five seconds.

r[external.invocation]
Each remote call sends `(path arguments)` on a new stream. A call to the kernel itself resolves the path from the root and runs with the initiating caller’s authority. An external query on the kernel is read-only.

r[external.samples]
Each `(volatile value)` replaces the current sample. `(final value)` settles the call for all aliases. `(error "reason")` or disconnect before settlement faults it. A provider may answer `ping` with a fresh sample of the same invocation.

r[blob.transfer]
The blob-only ALPN `clave-kernel/1` and the shared ALPN `clave-kernel/3` accept get (5) with an eight-byte ID and put (6) with bytes through FIN. Put returns the ID. Blobs can exceed 64 MiB. A download replaces its destination only after digest verification.

r[blob.frames]
A blob reply frame starts with a one-byte tag and a four-byte big-endian payload length, followed by up to 64 MiB of payload. Tag 0 carries a chunk, 1 completes the transfer and 2 carries an error message. A successful get ends with an empty completion frame.

## REPL client

r[cli.form]
`clave-repl` takes a mode and one form argument. `--peer` selects the kernel and `--identity` selects a persistent client key. Their environment defaults are `CLAVE_PEER` and `CLAVE_IDENTITY`.

r[repl.mode]
`mutation` evaluates once with write access. `query` reads once. `subscription` stays connected for the initial sample and later changes.

r[cli.output]
The REPL flushes one S-expression line to stdout for each confirmed value. An error-shaped subscription value waits for the next form or FIN to distinguish data from a fault. A request fault goes to stderr and the process exits unsuccessfully.
