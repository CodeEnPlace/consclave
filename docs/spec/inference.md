# Inference

r[minds.provider]
A mind keeps its random registry ID for life. Its record stores its caller’s iroh public key in endpoint. The caller key and the distinct parts-service key both persist across restarts. Each mind has its own authenticated connection and transcript subscription. Its Lisp calls act with its endpoint key's authority.

r[minds.discovery]
The inferer starts minds only from the minds map. An empty record under a random eight-character lowercase alphanumeric ID starts one mind. It calls both prompts with that ID and begins inference. An empty map stays idle. On restart, registered minds resume with their original keys and histories.

r[minds.history-authority]
A mind owns the lock on its transcript. Other minds can read it. Only its owner or a kernel admin can change it.

r[minds.model-change]
On first use, the driver seeds minds/default-model with the test, echo, none tuple. A new mind inherits the current default as its ceiling. Existing defaults and ceilings survive startup. Only admins can change them after initialization.

r[minds.model-rank]
Before each provider request, the driver limits the requested provider, model and thinking tuple to the mind's ceiling using the catalog's capability and effort order. Unranked tuples fault before dispatch.

r[minds.startup]
The driver supplies minds/SYSTEM.md and minds/AGENTS.md when absent and leaves them editable. At mind startup both take the mind ID and return strings. The transcript retains the first as the system prompt and the second as the initial user prompt.

r[minds.scheduler]
A mind checks for work on attachment and whenever its last transcript entry ID changes. User input or a completed tool batch can start a request. A mind finishes its current request before acting on new input. An empty transcript or a completed assistant answer leaves it idle.

r[minds.stream-volatile]
A streaming response occupies one transcript entry with a stable ID. The external handle addresses the mind’s parts service by its service key. Its argument list carries the request ID. This invocation publishes cumulative provisional content. Completion leaves a plain final entry. An interrupted response faults without replaying the request.

r[minds.remote]
The driver supports test, OpenAI, Anthropic and Moonshot configurations. Provider history carries successful tool outputs as Lisp values and faults as diagnostic strings. A text-only adapter prints a successful value as Clave source, including the quotes on a string. Anthropic sends a fault as a diagnostic with its error flag. OpenAI, Moonshot and the test provider render a fault as `(error "message")`.

r[minds.tool]
When a model requests a Lisp tool call, its form runs as that mind. The transcript retains the call and its result according to the result budget. An evaluation fault stores its diagnostic string with status `error`. Tool completion preserves procedure lists, embedded host values and map entry locks. Provider history uses a plain display representation for host values. The model receives the tool outcome on its next turn.

r[minds.result-budget]
The inferer limits a successful tool result before inserting it into the transcript. `minds/max-lisp-chars` defaults to 16384 and counts Unicode characters in the printed Lisp representation, including delimiters and escapes. Zero is a valid budget. An invalid setting uses the default. A result that fits stays intact. For an oversized result, the inferer retains the settled original under the mind’s `minds/<id>/tool-results` binding. It tries successively shallower depths and selects the deepest complete level whose replacement fits. At that level each list element or map value becomes a `get-deep` lookup into the retained result. Map keys stay literal. The reduced output is a data view. Reading the archived root recovers the original map-entry locks and embedded callable values. The recorded depth distinguishes inserted lookups from ordinary data with identical syntax. If no non-root level fits, the entry records a blocked diagnostic and the retrieval location separately from the bounded output. A later call can use that location to select a smaller subtree or compute a summary. Increasing the character budget does not increase the kernel’s control-frame limit.

r[minds.terminal]
At a terminal point the inferer calls minds/on-terminal(id) under the mind’s key. A change to the read-only minds/wake value wakes an idle mind. Busy minds finish pending work first. The hook may mutate state. Its return value is ignored. A no-op leaves the mind idle.

r[minds.synthetic-tool]
A terminal hook can append a synthetic Lisp tool call to its mind’s transcript. The ordinary tool runner claims it, records its result or fault, and continues inference. Provider history includes the call and its matching result.

r[minds.mailbox]
Sending mail appends data to the recipient’s FIFO mailbox. At a terminal point the default hooks schedule a call to take the head message. Taking a message records its receipt, so recovering the result cannot consume the next message. The message body is data.

r[minds.tool-recovery]
Staging writes the tool value to a numeric slot under the separate `minds/<id>/tool-results` binding. The same mutation stores a small `(call-id slot-number)` marker in the mind record. Completion reuses the slot when it can clear the value. A value containing foreign-owned locked entries stays in its slot, and the next call uses a fresh slot. After interruption, a claimed tool call with a matching staged result resumes from that value without invoking the tool again. Without a staged result, the outcome is unknown unless the synthetic call is explicitly marked retry-safe and can run again.

r[minds.hook-authority]
The deployment can configure the terminal hooks and mailbox operations before startup. After initialization their bindings are protected from ordinary writers. Admins can replace them. Startup preserves existing definitions.

r[minds.model-history]
A change to a mind’s configured provider, model or thinking level appears in its transcript, including while idle. The entry records the configured tuple before ceiling limits. The change alone starts no inference.

r[minds.thinking-display]
Provider-supplied thinking text or summaries appear during inference and as a settled thinking entry. Opaque signatures, encrypted data and redacted blocks stay out of the display.

r[minds.provider-timeout]
A provider stream can run beyond two minutes while data keeps arriving. Two minutes without response data produces a timeout fault and leaves the mind ready for new input.

r[minds.halt]
Appending a terminate event to a mind’s transcript cancels its active provider request and stops further work on that turn. An already running tool may finish. The next user statement resumes inference.
