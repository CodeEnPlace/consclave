# Clave terminal interface

**Draft for design feedback.** The four wireframes show a conversation, the state browser, the original shortcut search, and an external editor. Sample IDs, shortcuts, and messages illustrate the interactions. **Review** marks proposed defaults. [Editable wireframes](https://app.excalidraw.com/s/4Ek3uO8PKgS/2vWWzwaqYsB)

## Connection and color

r[tui.transport]
`clave tui --peer ID` connects over iroh. `CLAVE_PEER` supplies the default peer. Use the existing run protocol for one-shot submissions and the existing query protocol for read-only subscriptions. A view change cancels obsolete subscriptions. Late frames must never replace the new view.

r[tui.color]
Use the terminal’s ANSI16 palette throughout, including tool-renderer output. Accept text with ANSI SGR formatting. Ignore terminal commands embedded in returned text. Use alignment, border placement and a textual status so tool progress remains legible across themes.

## Moving around

r[tui.modes]
Use Vim-style modes. Show the active mode and focused pane. **Review.** Start in Normal mode. Use Tab to cycle focus, j/k to move the selection, Enter to open it, and i to compose in chat. Esc returns to Normal and preserves the draft. Navigation commands are scoped to their mode so typing a message can include their literal letters.

r[tui.sidebar]
Keep a left panel listing minds and connected hands in separate groups. Selecting a mind opens its conversation. **Review.** Selecting a hand opens its entry in the state browser. Keep selection attached to the ID as lists update.

r[tui.state-browser]
Browse the current top-level bindings and descend into map entries and list elements. Display the selected path and a readable S-expression for its value. **Review.** Use h/l to collapse or expand and e to edit the selected value. Browsing and refreshing must not run the displayed form or replay a tool call.

The browser uses `(clave/bindings)` to access the binding map and `(clave/inspect-path path selector)` to inspect a selection without evaluating it. Saving uses `(clave/replace-path path comparison-token text)` through run. A query rejects that write.

## Editing a value

r[tui.editor]
Write the selected value to a private temporary file, hand the terminal to the program configured in `$EDITOR`, wait for it to exit, and read the file back. Restore the terminal and focus to the originating path. **Review.** On editor failure or invalid input, show the error, preserve the stored value, and offer to reopen the draft.

r[tui.edit-format]
Choose the file format from the value being edited. For a string, write its UTF-8 contents verbatim and read the entire file back as a string, including quotes, backslashes, and trailing newlines. A file containing `(+ 1 2)` therefore remains that literal string. For other values, write reconstructing Clave source and accept exactly one S-expression through the state value reader. Apply the replacement to the selected binding or collection entry. **Review.** If the selected value changed or disappeared while the editor was open, surface the conflict before writing.

## Chat

r[tui.composer]
Anchor the input box below the selected mind’s history. Support ordinary arrow-key editing and conventional Ctrl and Alt navigation. Enter sends the draft as a user message to the selected mind. **Review.** Support Ctrl-A/E for line boundaries and Alt-B/F for word movement. Clear the draft on successful submission and retain it on a reported failure.

r[tui.messages]
Align mind messages left with a blue border one terminal character wide on the left edge. Align human messages right with a purple border one terminal character wide on the right edge. Keep wrapped lines within the same aligned block.

r[tui.tool-use]
Align tool uses left. Color the one-character left border yellow while active, green on success, and red on failure. Display the tool entry’s current peeked value by default. Update the same row as the invocation progresses. Reading history must not dispatch the invocation again.

r[tui.tool-renderer]
Consult the top-level function `clave/human/render-tool-use` for special-case displays of Lisp invocations. Preserve the tool’s status and alignment regardless of presentation. Pass the sampled tool event as the sole argument. A string result supplies ANSI16 formatted text; `()` declines. Fall back to the ordinary peeked value when the hook is absent, declines, fails, or returns another type. Run the hook through a read-only subscription so redrawing cannot repeat an effect.

## Inline expressions in messages

r[tui.inline-editor]
Type `((` to start an inline Clave list and `))` to finish it. The composer shows each delimiter pair as one parenthesis and syntax-highlights its contents in ANSI16. Nested forms use ordinary parentheses. Parentheses in quoted strings and comments remain literal. Outside an inline form, normal prose and single parentheses pass through unchanged.

r[tui.inline-completion]
While composing an inline expression, show matching candidates automatically in a window immediately above the composer, including a single match. The read-only function `clave/human/inline-sexp-helper-completions` receives the current expression as data and a zero-based index among the symbols in a depth-first walk of the parsed expression. Strings and numbers do not count. A new word position is represented by the empty symbol `||`. Quote shorthand counts its expanded head, and maps are visited in key order, key before value. Return an ordered list of entries shaped as `(symbol)` or `(symbol "description")`. Display the optional description alongside the symbol. Insert only the readable symbol. Existing helpers returning bare symbols or strings remain usable. The bundled helper suggests special forms and global bindings, or skill names in the argument position of `skill`. Skill candidates use the description from the corresponding skill entry. Initially highlight the first match. Tab and Shift-Tab cycle forward and backward with wraparound, leaving the draft untouched. Enter inserts the highlighted symbol and closes the window. Esc dismisses the window. Completing a symbol never executes the inline expression.

r[tui.inline-submit]
Enter submits the message with inline expressions evaluated from left to right. Insert string contents verbatim and print other values as S-expressions. Inserted output stays literal. An unfinished form or evaluation fault keeps the draft and sends no message. For example, typing `Answer: ((+ 20 22))` sends `Answer: 42`. Type `((skill clave))` to insert the language skill.

r[tui.model-command]
For the selected conversation, `((set-model anthropic claude-haiku-4-5-20251001 high))` appends a configuration event and displays the new provider, model, and thinking level in history. A standalone change sends no chat message and starts no inference on an idle mind. The composer supplies the selected mind ID at submission. Bare argument names in a direct command denote literal symbols. Complete arguments in order from `clave/models/options`: providers, then models for that provider, then thinking levels for that pair. A direct command in mixed prose contributes no text on success. A failed command retains the draft, skips the remaining expressions, and sends no message. Earlier successful expressions retain their ordinary Clave effects.

r[tui.child-history]
Display a child-spawn event in the parent's transcript and identify the parent in the child's initial configuration. The live minds sidebar includes newly created children. Selecting a child opens its own conversation and startup identity.
