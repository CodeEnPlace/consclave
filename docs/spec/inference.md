# Inference

r[minds.provider]
A local inference driver serves minds through ordinary kernel connections. Each mind has a persistent endpoint key. Only one local driver can use the same identity file at a time. Its public key identifies its transcript, and its Lisp calls act with that key's authority.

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
