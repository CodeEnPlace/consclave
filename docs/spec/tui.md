# Terminal chat

r[tui.transport]
The `clave` command connects to the selected kernel over iroh using the caller’s identity. CLAVE_PEER supplies the default peer. Changing chats cancels obsolete subscriptions. Late replies cannot replace the current view.

r[tui.sidebar]
The sidebar follows (tui/sidebar). Its ordered nodes are (group key label children) and (chat mind-id label). Group keys and mind IDs are stable. Groups expand and collapse at any depth. Selection follows the mind ID across tree updates.

r[tui.messages]
An open conversation follows (tui/event-ids mind) in transcript order. A settled entry keeps its presentation for that ID. Publishing an edited version requires a fresh ID. Removing an ID removes its row.

r[tui.tool-renderer]
Every chat entry, including tools, is presented by (tui/render-event mind id). It returns (live|final color "text" format). Format is plain or markdown and defaults to plain when omitted. The stock renderer selects Markdown for user and assistant messages, including answer-only streams.

r[tui.event-cache]
A visible entry is watched until its first final rendering. Redrawing, reordering, scrolling and switching chats reuse the settled rendering for the same mind and event ID. Live samples update the existing row.

r[tui.color]
A one-column bar marks each wrapped entry line in its renderer’s color. Prose uses the terminal foreground. Markdown headings, emphasis and code have distinct colors. Markup stays visible. Control characters in labels or text cannot issue terminal commands.

r[tui.composer]
Sending calls (tui/send mind text) as the connected caller. Success appends an ordinary user statement directly to the selected transcript and returns its event ID. The composer clears on success and retains the draft on failure.

r[tui.inline-editor]
The composer accepts prose and inline expressions delimited by double parentheses. Parentheses inside strings or comments are literal. An incomplete expression can be edited without sending it.

r[tui.inline-submit]
On submission, inline expressions evaluate in order. String results contribute their contents, other values their printed form. A fault leaves the draft available and sends no message.

r[tui.inline-completion]
tui/inline-sexp-helper-completions reads the expression as data and its zero-based depth-first symbol index. Suggestions keep helper order, optional descriptions and bare symbols or strings. Typing continues during lookup. Acceptance inserts a current suggestion without evaluating it.

r[tui.multiline]
The composer grows upward for wrapped or pasted lines and shrinks as text is removed. When space runs out, the cursor stays visible. Alt-Enter inserts a newline. Enter sends the whole draft with its line breaks.

r[tui.modes]
Chat starts in edit mode. Esc focuses the sidebar and dismisses completion. There j/k select the next/previous row, h folds a group or selects its parent, and l opens a group or selects its first child. Pressing i resumes chat. Each conversation keeps its draft.

r[tui.word-edit]
In chat, Alt-Left and Alt-Right move by word. Alt-Backspace deletes back to the previous word boundary. Alt-Up and Alt-Down move to the start and end of the draft.

r[tui.inference-events]
Thinking text is labeled separately from the answer. A model change shows the configured provider, model and thinking level in transcript order.
