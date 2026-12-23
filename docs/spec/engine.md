# Clave engine specification

**Draft.** These requirements govern the Rust host interface, persistent state, evaluator, and collector. Rules marked **Review** are pending design review. For source syntax, call semantics, and examples, see the [language guide](clave.md).

## Value representation and persistent state

`clave_core` represents code and ordinary data with the same value model. Hosts can retain a scope across later evaluations.

r[value.variants]
The value model must distinguish numbers, symbols, strings, lists, maps, externals, natives, and user functions. User functions must distinguish macros from ordinary functions. The Rust enum sketch illustrates these distinctions and leaves the concrete layout open.

r[value.persistence]
Evaluation must preserve its input scope and values. External reads supply host inputs to evaluation. Container updates must produce persistent versions that share unchanged structure with their predecessors. A host retaining an earlier root must observe its original bindings.

## Host calls and transaction boundaries

`Session::submit` accepts one source form. A successful evaluation supplies a new scope and result. An abort before publication leaves the session at its entry root. A fault while delivering an already published value is reported to the caller and retained by its invocation. To install the supplied prelude in an embedded session, submit `clave_core::PRELUDE` first.

r[eval.transaction]
**Review.** `evaluate` returns the next scope and value on success, or a `Fault` carrying the reason on abort. The host can retain its entry scope, which keeps the same root object on abort. Host bindings are installed at the root through `Scope::with_binding`. External reads can have host side effects, and an abort rolls back Clave bindings only.

r[error.abort]
Programmer errors, including invalid argument counts and `nand` applied to a string, must abort the enclosing top-level evaluation. The host must return `(error reason)`. A fault before publication retains the identical pre-evaluation root pointer.

r[host.native]
Native builtins must receive a scope and unevaluated argument forms and return a new scope and output.

r[host.binding]
An External must resolve a host-managed binding asynchronously, taking a scope and yielding a value.

r[host.dereference]
Every fresh evaluated occurrence of an External must invoke its resolver anew with the scope at that dereference, including repeated reads during one top-level evaluation. For example, if the resolver for `x` yields 1 on its first call and 2 on its second, `(list x x)` must call it twice and produce `(1 2)`. Quoting the symbol with `(quote x)` performs zero reads.

r[eval.external-fault]
**Review.** A resolver failure aborts evaluation using the resolver's fault reason. Reading an externally supplied value does not commit binding updates by a nested resolver evaluation.

r[host.names]
Both Native and External must carry a `name` used when converting the value to a serializable S-expression.

## Evaluation order and recursive bindings

A recursive binding group may force a sibling initializer before reaching it in source order. Captured locals must survive the declaring call and be reclaimable when their last owner goes away.

r[primitive.operands]
**Review.** Strict primitives evaluate their operands left to right, threading the caller's updated scope into the next operand. Fixed-arity primitives reject incorrect counts before evaluating any operand. Type mismatches abort evaluation unless the operation specifies a tagged error for that input.

r[eval.forward-context]
**Review.** `let` reserves all group names in the innermost frame before evaluating initializers in declaration order. A reference to an unevaluated initializer forces it once. When the force crosses into the group from a function frame, it evaluates with the group's declaration locals, recursive bindings and current root. A map returned while another group is initializing includes the bindings available at that point, with pending names included once initialized.

r[eval.recursive-storage]
**Review.** Captured recursive bindings remain available to an escaping closure or a collection that contains one. A dead local recursive group releases its captured values and preserves structural sharing while storing and returning collections.

## Tail calls and resource limits

Tail calls reuse evaluation frames. Non-tail evaluation, macro expansion, and source nesting have separate limits. The macro expansion policy is recorded with `macroexpand` in the language guide.

r[function.tail]
Tail-recursive calls must execute with bounded host call-stack usage as the number of tail calls grows.

r[eval.tail-positions]
**Review.** The final body form, a selected `cond` expression, a macro's expansion, the form executed by `eval`, and the call made by `apply` preserve tail position. The trampoline replaces the active function frame on a tail call and retains the original caller's return scope. Mutual calls have the same bounded host stack usage as self calls. Operand evaluation, default evaluation and preceding body forms need their own continuations.

r[limits.evaluation-depth]
**Review.** At most 32 evaluator and quasiquote traversal frames may be active at once in one evaluation. Non-tail evaluation of operands, function bodies, macro transformers, and binding initializers uses this shared budget. Returning to a caller restores its budget. Tail calls reuse the current evaluation frame. Exceeding the limit aborts the transaction with the reason `evaluation nesting limit exceeded`. The guard targets host thread stacks of 2 MiB or larger.

r[reader.depth]
**Review.** The reader supports up to 256 nested lists, maps, or prefix abbreviations around a form. Greater nesting returns a reader error.

## Global garbage collection

A collection constructs the next root. Hosts retaining a previous root continue to see its bindings. The language guide describes how a program registers a name.

r[eval.gc-registry]
**Review.** The initial root binds `clave-gc-keep` to an empty map. `(gc)` is intrinsic and returns the empty list. It requires a map in the root's `clave-gc-keep` binding and aborts otherwise. Collection retains the registry and traces symbol names in its reachable values, including code, defaults, captured data, and both map keys and values. In-progress global binding groups are protected during their initialization. Active function frames and host objects are outside the registry's reachability roots. An earlier retained root keeps all its original bindings.

r[gc.trace]
Marking must follow symbol references in both code and data transitively. Sweeping must drop unreachable global bindings from the next root.

r[gc.shared-data]
**Review.** During one collection, the marker must expand a shared persistent list or map only once for its storage identity. Distinct versions of a collection and distinct closures must each contribute their reachable references.

## Prelude implementation

The CLI initializes a missing state file using the bundled prelude. The distributed prelude supplies the derived operations listed in the language guide.

r[prelude.derived]
Build derived language operations in Clave in the prelude, using the special forms and native primitives.

## Writing values as Clave source

The persistence writer produces one readable S-expression for a value. The language-level `print` operation remains the display printer. The CLI uses this API for portable state files and journal exports. Use `write_source(&value)` for an 80-column target or `write_source_with_width(&value, columns)` to select a width. Use `load_source(&destination_scope, &text)` to restore the value with host handles intact. For example, loading the source `clock` returns the registered External handle. Running `clock` as a Clave expression samples it.

A symbol held as data and a Native with the same spelling have distinct source forms. The symbol `*` as data is written with a quote, `'*`. The multiplication Native is written as `*`. A plain function reconstructs from its definition.

```lisp
(fn (x)
  (list x x))
```

**Review.** Shared objects, recursive captures, and collections containing host handles can use `(restore-value definitions result)`. This reserved form constructs values without executing their contents. For example, `(restore-value ((list clock 'clock)) (ref 0))` reconstructs a list containing the host handle followed by the ordinary symbol. Reference indices are zero-based within this expression. Missing host bindings and malformed references produce a fault.

r[writer.source]
Given a Clave value, the engine must emit one reader-valid source form for reconstructing it in a fresh session with the corresponding host bindings. Numbers, strings, ordinary symbols, lists, and maps must round-trip as data, including symbols in operator position inside a stored list and arbitrary map keys. A stored list such as `(missing 1)` must reload without attempting to call `missing`.

r[writer.host-symbol]
Write a Native or an External as its registered binding symbol, applying ordinary symbol escaping when required. Direct installation through `Scope::with_binding` sets the registered name to the binding key. A later Clave `let` alias preserves the registered name. For example, the entire source for an External named `clock` is `clock`. Saving must perform zero resolver calls. Loading a stored host reference must recover the destination host’s binding by name, including inside collections and captures. Ordinary language evaluation of an External resolves it at each fresh occurrence.

r[writer.closures]
Restore functions and macros with their parameter lists, defaults, rest parameters, body forms, captured locals, and any arguments supplied by currying. Mutually recursive local functions must remain callable after reload. A free global must still resolve against the destination scope when the function runs. Saving or loading a closure must not execute its body.

r[writer.identity]
**Review.** Within a saved value, repeated references to the same function or generated symbol must still refer to one identity after reload. Distinct identities must remain distinct. The destination allocates fresh process-local identities and preserves the relative creation order of functions so comparisons and map-key ordering remain stable.

r[writer.layout]
**Review.** Use a deterministic layout with single spaces between adjacent forms on one line. Keep short forms compact. Break long compound forms at element boundaries and indent nested continuations consistently. Keep tokens and escape sequences intact, including tokens wider than the target line width. Emit no trailing whitespace. Verification must exercise both flat and multiline output and reload each.


## On-disk probe transactions

r[cli.state]
**Review.** Persist one writer expression for a map with the symbol key `bindings`. The bindings map contains exactly the committed root bindings. When loading older states, accept and discard the legacy `locks` list of symbols. Load named host handles from the host scope and restore the saved bindings as a complete root. A collected name stays absent on reload. **Review.** Writers mark the state envelope with `version 3`. On loading an unversioned root containing `type-of`, install any missing value predicates once and extend the standard GC core group if it retains `type-of`. Preserve custom bindings. The CLI installs the new mind hooks when loading earlier envelopes. Version 3 preserves deliberately collected hook names. An embedded host can use `Scope::write_state` and `Scope::load_state` for the same format.

r[cli.inline-upgrade]
**Review.** When loading an earlier TUI state whose standard GC state group still lists `clave/human/shortcuts`, install any missing `skill` and `clave/human/inline-sexp-helper-completions` bindings from the bundled prelude. Preserve custom bindings and retain nonempty legacy shortcut data through GC. Replace the old group marker so the migration runs once per persisted upgrade. Serving an upgraded journal checkpoints the change before accepting requests. Upgrade the original bundled inline helper to support descriptions when its definition still matches the original. Preserve custom helpers. When upgrading a standard mind registry, install missing model-selection bindings and add them to its GC roots.

r[cli.commit]
**Review.** Serialize probes on the same state path from read through commit using a stable sibling lock file. For a portable text state, replace the file atomically after serialization. For a journal, append a revision in one immediate-durability transaction. A new offline path ending in `.redb` selects the journal format. Other new offline paths select the portable format. Recognize existing journals by their contents. **Review.** Offline probe updates share the server’s durable commit and backup policy. A one-shot probe drives its started work to completion before releasing the file lock and exiting.

## Serving a Clave state over iroh

r[server.session]
`clave serve <state-file>` acquires the same exclusive lock as `probe` for its lifetime, loads the state once, and serializes publication of changes to the committed in-memory root. Other requests may proceed while a published result awaits settlement. A top-level inspection can observe the latest published root while the ordinary evaluator is suspended. A new server durably initializes its state with the bundled prelude before announcing readiness. Abort leaves the previous root in place. A successful read of a stable root causes no snapshot or primary write. Settlement of a reachable volatile invocation changes its durable representation even when the root pointer stays fixed.

r[server.transport]
`clave run [--peer <server-id>] <sexp>` sends one UTF-8 Clave expression over iroh and prints one S-expression result. The flag overrides `CLAVE_PEER`. Report evaluation faults as tagged S-expressions and distinguish them from successful tagged error values by exit status. Flush a complete successful reply to stdout or a fault to stderr immediately on receipt. Then wait for graceful iroh endpoint shutdown before exiting. Each request has its own reply. A disconnected client may miss a committed result.

**Review.** The wire protocol uses iroh ALPN `clave/1` with one bidirectional QUIC stream per connection. Send UTF-8 source followed by stream FIN. The reply begins with one status byte (0 for success, 1 for evaluation fault), then UTF-8 result text and FIN. The server accepts up to 16 MiB of source and allows 30 seconds for receipt of a complete request. It applies the same 30-second limit to reply delivery. Evaluation has no transport deadline.

r[server.identity]
On startup, publish the server's public iroh endpoint ID. Persist its private endpoint key in the sibling `<state-file>.key` file, separate from the Lisp state and backups, so the address survives restart. Possession of the public endpoint ID is sufficient to submit forms. **Review.** Clients use iroh’s default discovery and relay services. A private per-user loopback address hint also supports same-host clients when offline.

r[server.durability]
**Review.** Before acknowledging a changed journal root, archive the previous primary, atomically commit new object records, blocks, and the numbered root with immediate durability, and sync the containing directory. Initialize or migrate using a synced temporary sibling and atomic replacement. Preserve existing file permissions and keep the old text primary as an independent snapshot during migration. Publish the new in-memory root only after the durable commit. If the primary was replaced and durability becomes uncertain, stop serving until recovery.

r[server.revisions]
**Review.** Every committed journal root has a contiguous revision number starting at zero and a UTC commit timestamp. Retain each revision, including inference checkpoints and reachable volatile settlements. Preserve the portable format’s closure identities, generated symbols, captures, named host references, and restart behavior. A rejected transaction cannot publish new object references or lose observation of a previously committed pending value. `clave revisions <file>` lists revisions in commit order. `clave export <file> [--revision N]` prints a portable state for one committed revision, defaulting to the latest. Live readers observe a consistent root. An unknown revision fails.

r[server.retention]
In `<state-file>.snapshots/`, retain the latest committed state in each of the most recent 60 UTC second buckets, 60 minutes, 24 hours, 7 days, 5 weeks, and 12 calendar months, and one per calendar year indefinitely. Count the current bucket in each window. **Review.** Weeks begin Monday at 00:00 UTC. Count the primary as the newest state; one saved generation can satisfy multiple buckets. Idle periods create no duplicate snapshots. **Review.** Also retain the immediate predecessor so a rapid series of writes in one second still leaves a recovery point.

r[server.recovery]
**Review.** Each retained snapshot opens independently with probe. Archive a journal as a consistent standalone database and a text state as a standalone text file. Count journal buckets from committed UTC timestamps. The primary retains its full revision history independently of backup pruning. If the primary is corrupt, stop and identify the newest readable backup for explicit recovery. **Review.** Treat a missing primary with existing snapshots as a recovery case as well.

## Mind inference

r[minds.events]
The CLI host supplies the prelude’s `mind/record` native, which allocates IDs, stamps events with its UTC clock, and returns the updated root. Embedded hosts using the mind commands must supply this binding. The bundled prelude binds `minds` to an empty map and registers it in `clave-gc-keep`. A mind key is an eight-character lowercase ASCII letter/digit string. Its value is a list of `(id timestamp kind payload)` events in replay order. Event IDs use the same alphabet and are unique within a mind. Timestamps are RFC 3339 UTC strings. The initial configuration supplies string `provider` and `model` fields and a symbol `thinking_level`. Later configurations update only the supplied fields. Statements contain a `role` symbol and a `text` string. Providers receive system, user, and assistant statements in order. Thinking summaries remain in the local log.

r[minds.provider]
**Review.** Each provider returns a tool call’s source and remote call ID together. Provider replay data carries the originating provider name. The scheduler persists these fields from the selected adapter.

**Review.** Dispatch by provider name through an asynchronous Rust `InferenceProvider` trait. The offline provider is `"test"`. Its ordinary response echoes the latest user text. Model `"pause-once"` emits a pause on the first request of a turn and an echo on continuation. Thinking level `none` suppresses its synthetic summary. Every request groups its output, one usage record, and one final `finish` record under a common random `request_id`. The test provider reports zero USD micros and omits unavailable token counts. Usage may contain total input/output tokens, cached-input and reasoning-output subsets, and cost in integer currency millionths. An estimate carries its rate-card version. A later correction can reference the earlier usage event ID in `supersedes`.

r[minds.scheduler]
**Review.** Scan the committed root at server startup and after every root change, including inference commits. A user statement opens a turn. An assistant statement closes it. A finish event records the normalized `reason` symbol and provider's `raw_reason` string. `pause_turn` requests immediate continuation. A `tool_use` finish with pending Clave calls resumes inference after their results are durable. A normal completion runs the halt hook. Limits, refusal, and unsupported tool waits leave the mind idle until another user statement. Configuration and billing edits alone do not reopen a closed turn. Skip incomplete configuration, uninstalled providers and unrecognized event structures so independent eligible work can proceed. Save each request’s completed statement, tool batch, usage and finish together before rescanning. Once idle, wait for a client update. Serve the next ordinary evaluation after draining, or while a published volatile result waits. Top-level preview requests can inspect a registered call during the drain. Offline probes can stage work for server startup. An explicit `(mind/record 'retry mind-id failed-request-id)` appends a retry event only if the latest event is that request’s provider error. Resume inference from the saved messages without appending a user statement or re-executing completed tools.

OpenAI Chat Completions uses `finish_reason` to distinguish natural or requested stops, length limits, filters, and tool calls. Anthropic distinguishes `end_turn`, `pause_turn`, tool use, limits, and refusal in `stop_reason`. Keeping the original marker preserves distinctions specific to each provider. [OpenAI Chat API](https://developers.openai.com/api/reference/resources/chat) · [Anthropic stop reasons](https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons)

r[minds.startup]
**Review.** Capture the global string `SYSTEM.md` and the string returned by the function `mind/on-startup` called with the mind ID string (distinct from the startup event ID) when `mind/new` creates a mind. Store both in one `startup` event with payload keys `system` and `context`. Evaluate the hook against a copy of the current scope and retain only its string result. An invalid binding or hook fault aborts creation. A hand-built or older mind without a startup event captures one before its next eligible inference. A hook failure on that path records a terminal `startup_error` for that mind. Older roots missing the bindings use the original minimal system prompt and empty startup context. **Review.** Upgrade the earlier bundled startup hook in saved roots and preserve custom startup hooks. A legacy zero-argument hook is still called without arguments. Existing startup events retain their captured text.

For each provider request, prefix the conversation with the saved system prompt, then the saved startup context as a user-role message when nonempty. This context alone never opens a turn. Replay the same prefix after a restart, continuation, or model switch. OpenAI Responses can carry the system prompt as application instructions. Anthropic Messages accepts a top-level `system` parameter. For project guidance, Clave follows Codex’s use of user-role context for AGENTS.md. [OpenAI text generation](https://developers.openai.com/api/docs/guides/text) · [OpenAI’s Codex agent loop](https://openai.com/index/unrolling-the-codex-agent-loop/) · [Anthropic Messages](https://platform.claude.com/docs/en/api/messages/create)

r[minds.halt-dispatch]
Invoke the current global `on-halt` once for a newly received provider finish normalized to `end_turn`. The hook sees the completed statement, usage and finish. Skip tool handoff, pause, limit, refusal, interruption, error, and historical finishes loaded on restart. Commit the terminal batch and the hook’s Lisp updates together before rescanning. **Review.** Ignore the hook’s return value. A hook fault discards its writes and records `halt_error` on the finish payload. Preserve unrelated minds and concurrent edits, and skip the hook result if its mind was replaced.

r[cli.run-color]
On a terminal, `clave run` lays out nested replies at the terminal width, capped at 120 columns with an 80-column fallback. Keep short expressions flat, group map keys with their values, and indent nested lists. If reading the printed representation would change its contents, display the original text. Redirected streams retain compact machine-readable output. Apply terminal detection separately to stdout and stderr. Flush the reply before graceful endpoint shutdown.

Use the ANSI-16 syntax conventions from Helix’s `monokai_freddie` theme. Strings are yellow, numbers cyan, constants and result tags blue, delimiters white, and ordinary identifiers use the default foreground. In operator position, functions are green, builtins cyan, function declarations red, and conditionals blue. Arithmetic and comparison operators are red. A nonempty `NO_COLOR` or `TERM=dumb` disables color.


r[minds.tool]
Each inference request advertises one tool named `clave` with one required string argument, `source`. Use the same one-form evaluator as `probe` and `run`. Durably append the entire provider batch in order before executing its first call. A `tool_call` event contains the tool name, inference request ID and literal input. **Review.** Preserve exact provider input in `source_text` and place the parsed expression in `source` when parsing succeeds. Invalid input retains its text. Older events with just the original source string remain readable. Its own event ID identifies that invocation. For new calls, amend that event in place through the lifecycle below. Completed legacy split histories remain readable and replay in their original order.

r[minds.tool-lifecycle]
Commit each new call with `status queued`. Before dispatch, durably change it to `running`. Preserve the event ID, timestamp, position, source, request ID and provider call ID throughout. If the call suspends, publish its pending result in `result` and use the evaluator’s Volatile semantics for preview and ordinary demand. Commit synchronous binding changes and terminal result atomically. Terminal success sets `status ok` and stores the settled Lisp value. Terminal failure sets `status error` and stores a reason string. A tagged Lisp error returned successfully has status `ok`. Keep provider replay compatible by encoding successful values with the value writer. Present all calls before their ordered results for a provider batch.

**Review.** A recovered running claim settles to an interruption error without rerunning effects. This covers a crash immediately after claiming, including legacy `tool_start` and `tool_wait` claims. Resume eligible queued calls after their authorized handoff. Respect caller permissions and concurrent edits at every publication. Complete only the surviving claim. A storage failure stops the server before it dispatches another call.

r[minds.tool-deadline]
Each dispatched mind tool invocation has its own 300-second wall-clock deadline covering Lisp execution and final settlement. Exclude time waiting for dispatch. On expiry complete the surviving claim with a terminal timeout error and continue the batch. Stop the expired tool expression before it can perform further Lisp effects. Preserve already published bindings and outstanding hand processes. A late completion cannot overwrite the tool error. Independent background work can still settle a saved binding. Ordinary probe and run evaluations retain their existing lifetime.

r[minds.remote]
**Review.** Dispatch `openai` (alias `oai`) to OpenAI Responses, `anthropic` to Anthropic Messages, and `moonshot` to Moonshot Chat Completions. Read `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, or `MOONSHOT_API_KEY` from the server environment. Send credentials only to the selected service. A new mind accepts model and provider in that order. Preserve the startup prefix, provider call IDs, ordered tool requests and results, and provider-specific continuation data across durable checkpoints. Other providers receive portable conversation events when a mind switches provider. Record reported token counts and omit unreported prices. Missing credentials, transport faults, HTTP errors, and malformed responses finish the affected turn with `provider_error`. A fresh user statement can open another turn. On supported Anthropic adaptive-thinking models, request provider-side removal of prefix-mismatched thinking when replaying thinking blocks. Keep the original replay in durable history.

r[minds.stream-volatile]
**Review.** Only an active stream’s text and tool-argument strings are volatile. Each (channel, index) gets one shared value on its first fragment. Peeking samples its latest durable prefix. Ordinary demand waits for its final string. The history list, event envelope and parts map remain ordinary collections. An ordinary computation can inspect their structure or earlier events during inference. On provider failure, settle each string to its last durable prefix and record the error in the finish event. The primary and backups store concrete prefixes for restart recovery.

r[minds.model-change]
A model change appends one timestamped `configure` event to the selected mind's existing history. Store the provider and model as strings and the thinking level as a symbol, as at mind creation. Validate the tuple in the Rust provider catalog. Its Lisp projection supplies completion data. Unknown minds and unsupported tuples leave the history unchanged. Configuration alone leaves an idle mind idle. An in-flight provider request finishes with its captured configuration. Subsequent requests use the most recent configuration and replay history in the destination provider's format.

r[minds.model-rank]
Canonical configuration identity includes provider, model and thinking level. Provider aliases resolve to the same identity. Each supported tuple has a host-defined ordered rank. Equal-rank tuples may have different identities and wire encodings. **Review.** Publish exact model IDs and their ordered levels at `clave/models/options`. Use dated snapshot IDs where the provider publishes them. Completion, model changes, and child creation use the same IDs. Preserve persisted history and customized completion maps when upgrading the bundled catalog. Model selection, child creation and dependent completions share the catalog. A Lisp binding edit cannot confer authority to use a higher or unranked configuration.

r[minds.model-ratchet]
An ordinary client may promote a mind. A mind may select a configuration or spawn a child at or below its own current rank. Its next autonomous operation uses its lowered ceiling. Enforce this at the host publication boundary, including direct history replacements, partial configuration events, halt hooks and deferred writes. Deleting a later configuration must not restore an older higher rank. A mind cannot acquire a ranked configuration from a missing or unranked one. Failed authorization publishes no requested state changes. Preserve independent client edits and validate against the latest committed configuration.

r[minds.child]
Only a host-attributed mind tool can spawn on behalf of its owner. A halt hook runs with its mind’s model ceiling and cannot mint children. Shared lifecycle hooks `on-halt` and `mind/on-startup` can be replaced by ordinary clients. A tool attempting to replace either hook is rejected. The host allocates a fresh ID, records the parent and child relationship, initializes the child's own startup context, and optionally records its first user statement in one transaction. The child starts at the requested rank and subsequently acts under its own identity. Parentage grants no authority to edit an existing child's history. A fabricated history event grants no creation or editing permission.

r[minds.streaming]
**Review.** Before contacting the provider, commit one `stream` event with the generated request ID, `status active`, and an empty `parts` map. For every nonempty assistant text or tool-argument fragment, append its literal text to the string keyed by `(channel index)` in that map, using `text` or `tool_arguments` for the channel and the provider’s block or call index. Amend the same event in the next durable root, preserving its ID, timestamp, position, and request ID. Each checkpoint uses the ordinary atomic root and snapshot writer. Seal the event with `status complete` alongside the terminal batch, or `status provider_error` on a broken stream. Preserve partial output on failure. On recovery, seal a trailing active stream with `status interrupted` and append its matching finish. Earlier snapshots retain their original event contents. Legacy `stream_start` and `stream_delta` histories remain readable, and a trailing legacy checkpoint receives its original interrupted finish. Replay only completed assistant messages and tool calls to subsequent inference. A tool executes after the provider’s terminal handoff and durable batch commit. A persistence fault stops the server. Client evaluations may proceed while a tool waits on a published volatile result.

## Evaluation records and volatility

r[observation.identity]
Each ordinary evaluation creates a new invocation, even when both the immutable input scope and the source occurrence are identical. Share immutable parent frames and retain the actual callee frame for each invocation. Equal source text, equal bindings, or an address into temporary storage cannot establish identity. Copies of a source reference preserve identity. Internal occurrence identity preserves existing language equality, including function identity.

r[observation.cache]
Retain completed work and its scope transitions within a recorded invocation so previews can revisit it. Ordinary evaluations perform fresh execution without consulting a cross-invocation result cache. Sample ordinary Externals once per occurrence. Retain a settling External's live source until it reports a final sample, then reuse that result. Preserve already started effects and fresh allocations when revisiting an invocation. Stability depends on the observations used, including control dependencies, and propagates through nested forms, function calls and Native operands.

r[observation.preview]
Ordinary Rust evaluation suspends at a volatile read until settlement, preserving sequencing within the invocation. A preview uses available samples immediately and revisits dependencies in the recorded frames. Reuse completed work. Isolate preview writes, allow safe computations, and residualize an unreached effect with its surrounding expression. Host callbacks require an explicit preview-safe classification before speculative invocation.

r[observation.history]
Register a mind tool-call source occurrence after recording the invocation and before executing it. Concurrent inspection must be able to observe a suspended call. Durable history keeps its ordinary invocation and result data. **Review.** Live associations are process-local and a reloaded source is ordinary data.

For embedded hosts, `Value::External` supplies one sampled value per occurrence. `Value::Settling` supplies a `SettlingSource` with an immediate `sample()` and a settlement future. Its `Sample` carries the current value and the volatility flag. Publication and settlement use the rules below. A Native can opt into preview execution when its callback can safely run on provisional arguments. This permission follows the callback value through aliases. Preview-safe callbacks must return without waiting for external work themselves. Use `Value::datum()` to inspect the underlying Lisp type of a raw operand and pass the original occurrence to `evaluate` when demanding its value.

`Value::source(form)` gives an embedded host an entry handle, including for a scalar expression. `eval::recorded(scope, entry)` runs its recorded execution to a terminal response. A host that publishes early uses `eval::submit_recorded` for a recorded entry and `eval::submit` for an ordinary form, then consumes the response with `eval::settle`. Install a local driver to progress discarded work, a current-root reader for resumed global lookup and an updates callback to publish resumed writes. Ordinary `eval` of stored code uses the caller’s current scope. The UI selects a recorded entry by its stored source. It never has to guess which scope ran equal-looking code. The interpreter retains the entry scope and follows recorded calls into their frames. Completion makes the final result available without another traversal.

## Publishing volatile bindings

r[volatile.continuation]
Represent pending work with a shared invocation that can be sampled or driven to terminal success or fault. Preserve the execution position, previously demanded inputs and lexical frames. At resumption, use the latest committed globals for subsequent lookups. Merge explicitly written global keys into the latest root in publication order, including a write equal to its previous value. Propagate dependencies through ordinary expressions. A preview may privately compute with samples and residualize delayed effects. Independent evaluations continue to start fresh.

r[volatile.publication]
Publish a successful binding group with its volatile handles before waiting for its result. An initializer's later fault settles its own handle. It cannot undo publication or overwrite subsequent rebindings. Ordinary synchronous faults before publication retain transaction rollback. Mind tools and ordinary REPL replies consume terminal results, while concurrent clients can inspect bindings, alias them and rebind names.

r[volatile.snapshot]
**Review.** A snapshot records an unfinished invocation as an interrupted terminal fault for recovery. Restoring it must never replay its effects. Save terminal outcomes durably; update aliases through their shared invocation and preserve newer bindings. Process-local callers observe live progress independently of snapshot formatting.

## Isolation and recovery across concurrent work

r[minds.checkpoint-isolation]
**Review.** Apply each streaming amendment and terminal batch to the latest committed registry by mind and request identity. Preserve independently committed histories and changes. If the target history was replaced or deleted, discard the stale response. Accept client edits during inference. An obsolete stream or tool completion must leave a deleted or superseded request alone and the scheduler must inspect the latest root for eligible work.

r[minds.history-authority]
The host associates each mind tool invocation with the originating mind ID. Its evaluation may change that entry and ordinary bindings. A successful host-authorized spawn can insert its newly allocated child. Reject any other tool write that inserts, deletes or changes a different mind, including through a helper, a replacement of the registry, or a delayed continuation. Preserve independent concurrent writes. Ordinary client evaluations may edit any mind during inference or while a tool is outstanding. **Review.** If an edit removes a running tool’s claim, discard the orphaned completion. If the claim survives, commit its result once in the edited history. Subsequent inference sees revised statements, including when the provider uses replay records.

r[minds.tool-handoff]
Claim and evaluate a queued tool call only after a configured user turn has a durable, matching provider finish with reason `tool_use` for that batch. Leave malformed and incomplete histories idle. Resume or interrupt previously claimed calls under the same handoff requirement. After that handoff, accept client user statements while calls are queued or running. Retain their arrival order in history. A new user statement preempts the wait for an outstanding inline call. Start inference with the new input and an ordered placeholder per unfinished call. Continue those calls once under their original deadlines and preserve execution order within each batch. On settlement, update the original entry and append a host tool_completion notice that wakes the mind, including on failure or restart interruption. Preserve the placeholder on subsequent provider replay. Independent eligible histories remain serviceable.

r[server.poison]
After a post-replacement directory sync failure, all paths through the live store must stop. Refuse new evaluation, resumed effects, checkpoints, and success acknowledgements until recovery, including when a detached continuation encounters the failure.

r[observation.tail-retention]
**Review.** A tail-recursive call inside a binding initializer releases completed tail prefixes as it runs. Preserve the live lexical and recursive bindings needed for a preview at the current suspension point. Retained execution history must stay bounded for a constant-space tail loop.

## Hand registration and hostname checks

r[hands.registration]
A long-running `clave hand --peer <core-id>` registers with the selected core over iroh. Use the authenticated connection's endpoint ID as its key. Refresh the description when the hand reports a metadata change. Remove the registration on connection loss and accept reconnections. Closing a superseded connection must preserve its replacement. **Review.** The hand sends registration metadata every five seconds. Fifteen seconds without a frame expires its registration.

r[hands.hostname]
**Review.** When a distinct hand joins or changes its advertised hostname, other connected hands attempt a bounded peer reachability check using that hostname. New hands also check existing peers. Scope checks to the registered peers. Report the observer, target, hostname and outcome. A successful ping records reachability from that observer. A failed check leaves the iroh registration intact.

r[hands.execution]
Launch each arriving invocation independently. Calls on the same hand can overlap and finish in any order. Route every output chunk and completion by invocation ID. An offline hand fails immediately. Each invocation starts a fresh Bash process in the hand’s working directory. The hand executes commands enabled by its local operator. **Review.** Command approval uses exact source strings configured at hand startup.

r[hands.timeout]
Start each execution budget at Bash launch. Accept whole seconds from 1 through 28,800. The wrapper default is 10 seconds. On expiry terminate that process group and reap its Bash process. Sibling invocations continue. Keep the hand running. Collect all combined stdout and stderr without truncation.

r[hands.disconnect]
On disconnect settle all outstanding invocations for that connection as disconnected with output received so far. Terminate all active process groups for the lost connection and keep the hand available for reconnection. Never replay a command automatically.


r[value.predicate-inspection]
**Review.** Predicate argument inspection preserves the outer handle across symbol lookup and selection from a collection. Do not invoke a plain External resolver, wait for a pending invocation, or recursively settle a container to classify it. A settling source may supply its immediate sample. Unwrap source occurrence metadata for type checks. Evaluate computations needed to obtain the inspected operand once, observing ordinary effects and faults during their evaluation. Predicate calls are first-class natives, including through aliases and `apply`. Wrong arity faults.

## Read-only subscriptions

r[server.query]
`clave query [--peer <id>] <sexp>...` accepts one or more expressions and the same peer configuration as `run`. Open an independent iroh bidirectional stream per expression on one authenticated connection. Send the initial value, then reevaluate against newly published state. Each successful evaluation emits one compact, unlabelled S-expression on stdout with a newline and immediate flush. Streams can interleave. Hand registration changes, metadata changes, and streamed Bash output also wake subscriptions, including while their Lisp binding remains pending. A slow subscriber can coalesce superseded updates to the latest state. Closing the client releases its subscriptions.

r[query.read-only]
Evaluate each form in a read-only view of the current state. Permit lexical bindings, ordinary pure functions, immutable collection operations, and inspection of existing values. Reject a reached global write, collection by GC, or call to an effectful native before it can take effect, including through aliases, macros, apply or eval. A mutation attempt or evaluation fault reports an error and closes only that expression’s stream. Maintain sibling subscriptions. **Review.** Hosts explicitly register External readers that can run inside queries. Aliasing preserves the permission of the original callback. The CLI registers `hands` as a readable External. **Review.** The CLI prints errors on stderr and exits unsuccessfully if any subscription failed.
