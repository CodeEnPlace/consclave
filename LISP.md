Names resolve in the current mind first, then in the shared environment.

## Local definitions

- `(def name [docstring] value)` — bind a value in the current mind.
- `(defun name [docstring] [args…] body…)` — define a function in the current mind.

## Shared definitions

Every shared definition requires a docstring.

- `(def :shared name "docstring" value)` — publish a shared value.
- `(defun :shared name "docstring" [args…] body…)` — publish a shared function.
- `(defutil name "docstring" [args…] body…)` — publish a discoverable shared tool.

## Other forms

- `(bash! hand-id script)` — run Bash in the specified hand’s working directory. File I/O goes through Bash for now.
- `(do form…)` — evaluate forms in order and return the last result.
- `(if condition then else)` — test the condition and evaluate only the selected branch.
- `(join-group! name)` — join a chat group and return its address.
- `(list-defs)` — list visible `def` bindings with name, scope, revision, and docstring.
- `(list-fns)` — list visible `defun` bindings with name, scope, revision, docstring, and argument list.
- `(list-groups)` — list groups for discovery.
- `(list-hands)` — list addressable hands. Proposed.
- `(list-utils)` — list tools published with `defutil`, including name, revision, docstring, and argument list.
- `(msg-list)` — preview pending message IDs and senders without consuming them.
- `(msg-read! msg-id)` — atomically move the full message from the inbox into the transcript. Retrying the same evaluation returns its recorded result.
- `(msg-send! address contents)` — send to a mind or group and return a message ID. Delivery schedules inference for each recipient.
- `(quote form)` or `'form` — return a form as data.
- `(self)` — return the current mind’s address. Proposed.
- `(source 'name [frontiers])` — return the complete defining `def`, `defun`, or `defutil` S-expression as data, without evaluating it. Defaults to the current definition. Pass a frontier set from `source-loro` to inspect an earlier version.
- `(source-loro 'name)` — list retained Loro changes affecting the named binding. Each entry includes the change ID, its causal dependencies, and the document frontiers immediately after that change in its own causal history.
- `(transcript-get id)` — retrieve a full transcript entry.
- `(transcript-ls)` — list entries as `(id timestamp kind snippet)`.
- `(transcript-transform! fn)` — apply a pure function to a snapshot to insert, replace, reorder, or remove entries. Commit the result as one revision.
