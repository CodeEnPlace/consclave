# Clave terminal interface

**Draft for design feedback.** The four wireframes show a conversation, the state browser, shortcut search, and an external editor. Sample IDs, shortcuts, and messages illustrate the interactions. **Review** marks proposed defaults. [Editable wireframes](https://app.excalidraw.com/s/4Ek3uO8PKgS/2vWWzwaqYsB)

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

## Shortcut search

r[tui.shortcut-search]
Press / to open a fuzzy picker sourced from the current top-level `clave/human/shortcuts` map. Map keys name shortcuts and values are callable Clave functions. Show matching keys and available descriptions. Searching or highlighting a candidate must leave it unexecuted. **Review.** In the composer, a slash at a word boundary opens the picker. Slashes inside paths remain literal, and Esc dismisses the picker without losing the draft.

r[tui.shortcut-actions]
The TUI needs one shortcut entry point. Choosing a shortcut invokes its function, which may perform Lisp side effects and returns an action map for the TUI. One intended action replaces draft text, for example inserting skill text that the human can edit before sending. Reserve a way to describe shortcuts, collect arguments, validate them before effects, and present validation errors in the picker. The minimal picker calls a selected zero-argument function. A result of `{replace "text"}` replaces the draft; `{}` acknowledges a side effect. Descriptions, argument schemas, validation, and additional action types are deferred.
