# Terminal chat

r[tui.transport]
The `clave` command connects to the selected kernel over iroh using the caller’s identity. CLAVE_PEER supplies the default peer. Changing chats cancels obsolete subscriptions. Late replies cannot replace the current view.

r[tui.sidebar]
The sidebar follows (tui/ordered-sidebar). Its ordered nodes are (group key label children) and (chat mind-id label). Group keys and mind IDs are stable. Groups expand and collapse at any depth. Selection follows the mind ID across tree updates.

r[tui.direct-actions]
The terminal supplies its own forms to reorder the sidebar, register minds, read event IDs, send statements, halt inference, and read or edit history. These actions require no installed action hooks.

r[tui.new-mind]
New Mind stays at the bottom of the sidebar. Clicking it or pressing Enter on it registers a fresh random mind and opens its chat. Existing minds keep their records.

r[tui.messages]
An open conversation watches the IDs in the selected transcript directly, in order. A settled entry keeps its presentation for that ID. Publishing an edited version requires a fresh ID. Removing an ID removes its row. One empty line separates visible entries.

r[tui.tool-renderer]
(tui/render-event mind id) returns false, 'null or '() to hide an event and its spacer, or (live|final color "text" format) to show it. Format defaults to plain. The stock renderer uses markdown for user and assistant prose, including answer-only streams. A pending tool call shows its source until its result arrives. A successful generic result shows the Lisp printer’s representation of its value. A fault shows its diagnostic text.

r[tui.event-cache]
A visible entry is watched until its first final rendering. Redrawing, reordering, scrolling and switching chats reuse the settled rendering for the same mind and event ID. Live samples update the existing row.

r[tui.color]
A one-column bar marks each wrapped entry line in its renderer’s color. Prose uses the terminal foreground. Markdown headings, emphasis and code have distinct colors. Markup stays visible. Control characters in labels or text cannot issue terminal commands.

r[tui.composer]
The terminal appends an ordinary user statement directly to the selected transcript as the connected caller and receives its event ID. The composer clears on success and retains the draft on failure.

r[tui.inline-editor]
The composer accepts prose and inline expressions delimited by double parentheses. Parentheses inside strings or comments are literal. An incomplete expression can be edited without sending it.

r[tui.inline-submit]
On submission, inline expressions evaluate in order. String results contribute their contents, other values their printed form. A fault leaves the draft available and sends no message.

r[tui.inline-completion]
tui/inline-sexp-helper-completions reads the expression as data and its zero-based depth-first symbol index. Suggestions keep helper order, optional descriptions and bare symbols or strings. Typing continues during lookup. Acceptance inserts a current suggestion without evaluating it.

r[tui.discovery]
The stock completion hook offers a curated list of forms and mind actions. The popup has a border and uses the terminal’s default colors independently of the chat beneath it.

r[tui.multiline]
The composer grows upward for wrapped or pasted lines and shrinks as text is removed. When space runs out, the cursor stays visible. Alt-Enter inserts a newline. Enter sends the whole draft with its line breaks.

r[tui.modes]
Chat opens in Insert mode. Esc returns to Normal chat focus. In Normal mode Tab switches panes and Esc appends a terminate event to the selected mind’s transcript. Selecting a chat previews it. Enter or i focuses its composer. A bottom bar shows the mode and available keys.

r[tui.history-focus]
In Normal chat mode j/k focus the next/previous visible event. Focus follows its event ID as new events arrive. Wheel scrolling and PageUp/PageDown reveal wrapped history. Scrolling to the end resumes following new messages.

r[tui.history-edit]
cc edits a user or assistant statement and dd deletes one. dG removes the focused event through the tail. An edit preserves later events and gives changed text a new event ID. A failed change leaves history intact.

r[tui.history-fork]
Every successful history edit or deletion saves the prior transcript outside the sidebar with the transcript's write permissions. The mind's forked-from pointer identifies that backup. Each backup retains the preceding pointer. Backup and mutation commit together.

r[tui.history-replay]
Editing history leaves retained entries available as context. Historical calls never execute again. A cut may leave an unmatched call or an empty transcript. The next user statement starts from the retained history and the mind’s original prompts.

r[tui.sidebar-metadata]
The stock sidebar takes the latest name, group path and numeric position from each mind’s sidebar events. Groups appear at their first member’s position. Sidebar events stay out of chat and provider context. Moving a stock row appends placement to the affected transcripts.

r[tui.tree-order]
In the sidebar j/k select rows and h/l move to the parent or into a group. J/K reorder siblings. H outdents and L indents into the previous group. Other clients observe the saved order.

r[tui.inline-context]
Every submitted inline form passes through the kernel macro tui/with-context with the selected mind ID. The TUI seeds its unlocked default only when absent. It substitutes free tui/current-mind references, respects quotation and shadowing, and preserves caller scope.

r[tui.word-edit]
In chat, Alt-Left and Alt-Right move by word. Alt-Backspace deletes back to the previous word boundary. Alt-Up and Alt-Down move to the start and end of the draft.

r[tui.inference-events]
Thinking text and its bar use ANSI palette index 7. Thinking is labeled separately from the answer. A model change shows the configured provider, model and thinking level in transcript order.

r[tui.hand-output]
A successful tool result containing a map with numeric exit-code and string output shows its source and the output lines. Its bar is green for exit code zero and red otherwise. Up to five output lines appear in full. Longer output shows the first two lines, a literal `...` line, and the final two lines.
