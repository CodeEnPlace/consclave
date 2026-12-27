# Inference

r[minds.provider]
A mind keeps its random registry ID for life. Its record stores its iroh public key in endpoint. Each mind has its own authenticated connection and transcript subscription. Its Lisp calls act with its endpoint key's authority.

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
A streaming response occupies one transcript entry with a stable ID. Its external invocation publishes cumulative provisional content. Completion leaves a plain final entry. An interrupted response faults without replaying the request.

r[minds.remote]
The driver supports test, OpenAI, Anthropic and Moonshot configurations. Each provider receives the mind's prompts, conversation and tool results in its own request format.

r[minds.tool]
When a model requests a Lisp tool call, its form runs as that mind. The transcript retains the call and its result or fault. The model receives the tool outcome on its next turn.

r[minds.terminal]
At a terminal point the inferer calls minds/on-terminal(id) under the mind’s key. A change to the read-only minds/wake value wakes an idle mind. Busy minds finish pending work first. The hook may mutate state. Its return value is ignored. A no-op leaves the mind idle.

r[minds.synthetic-tool]
A terminal hook can append a synthetic Lisp tool call to its mind’s transcript. The ordinary tool runner claims it, records its result or fault, and continues inference. Provider history includes the call and its matching result.

r[minds.mailbox]
Sending mail appends data to the recipient’s FIFO mailbox. At a terminal point the default hooks schedule a call to take the head message. Taking a message records its receipt, so recovering the result cannot consume the next message. The message body is data.

r[minds.tool-recovery]
After interruption, a claimed tool call reports an unknown outcome. A synthetic call explicitly marked retry-safe may run again to recover its result.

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
