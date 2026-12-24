# Clave

The new kernel has a [language definition](crates/clave-lang/README.md) and a [kernel and external provider guide](crates/clave-kernel-lib/README.md).

Clave is a Lisp-1 with persistent collections, late-bound globals, macros, and an asynchronous Rust host interface.

```sh
cargo build --release --bin clave
./target/release/clave probe state.clave '(let price 6)'
./target/release/clave probe state.clave '(* price 7)'
# 42
./target/release/clave probe state.clave "$(cat examples/countdown.clave)"
# 50005000
```

The checked-in `state.clave` contains the initial bindings from the shipped prelude. For a state file created before the registry rename, run `clave probe <state-file> '(let clave-gc-keep prelude)'` once before collecting.

Pass one expression as a shell argument. On first use, a missing state file starts with the shipped prelude. Each successful probe prints the expression’s result. A change to the root is saved to the same path before the result is printed. An aborted probe leaves the previous file intact. Concurrent probes coordinate through a sibling `.lock` file.

### Remote sessions

Run `clave serve state.clave` and copy the endpoint ID printed on startup. Anyone who knows this ID can evaluate expressions and change the state. From another terminal, set `CLAVE_PEER` to that ID and run `clave run '(+ 20 22)'`. You can also supply `--peer <server-id>` on an individual call. Evaluation faults exit nonzero. Once a mutation returns successfully, it survives a server restart.

The server holds the state lock until it exits. Use `run` for one evaluation or `query` for live subscriptions. The sibling `state.clave.snapshots/` directory contains independent snapshots that both `probe` and `serve` can open. For recovery, stop the server, copy a selected snapshot over the primary, and restart. The endpoint identity is stored separately, so restoring Lisp state preserves the server ID. The [engine spec](docs/spec/engine.md#serving-a-clave-state-over-iroh) gives the UTC retention windows.

```lisp
(do
  (let points (string->list "猫"))
  (? (get points 0) (fn (codepoint) (ok codepoint))))
; (ok 29483)
```

### Terminal interface

Run `clave tui --peer <server-id>` or set `CLAVE_PEER` and run `clave tui`. Tab switches focus between the sidebar and the active view. Enter opens a mind or hand. Press `n` to create a mind, `i` to write, Enter to send, and Esc to return to Normal. Press `g` to browse state, `e` to edit in `$EDITOR`, or `?` for keys.

In chat, type `((+ 20 22))` to see a highlighted `(+ 20 22)` and send `42`. A window above the composer shows matching symbols as you type, with descriptions for skills. Tab and Shift-Tab cycle, Enter inserts the highlighted symbol, and Esc dismisses the window. Type `((skill clave))` to insert the language skill. Customize `clave/human/inline-sexp-helper-completions` to return ordered entries such as `((clave "Info on the Clave language") (other))`.

`clave/human/render-tool-use` receives the current tool event. Return ANSI16 formatted text for a custom presentation or `()` to display the peeked value. See the [TUI specification](docs/spec/tui.md).

To switch the selected mind, send `((set-model test echo low))` by itself. The menu offers providers, then the selected provider’s models, then the model’s thinking levels. The change appears in history. The next message uses the new settings. In ordinary Lisp, use `(with-mind id (set-model 'test 'echo 'low))`.

A mind can change its own model or create a child with `(mind/spawn 'test 'echo 'none "Hello")`. Each autonomous selection must stay at or below the caller’s current rank. A human can raise the ceiling. The language guide lists the [cross-provider ranks](docs/spec/clave.md#selecting-models-and-starting-children). Host credentials and direct `clave run` access carry client authority independently of the mind tool. The fixed capability bands approximate relative performance using the [Artificial Analysis Intelligence Index](https://artificialanalysis.ai/leaderboards/models).

### State history

Serving a new path creates a redb journal. Serving an existing S-expression state archives the original, then atomically replaces it with revision zero. Offline probes recognize journals by their contents. For a new offline path, use a `.redb` suffix to select a journal. Other new probe paths use portable S-expressions.

```sh
clave revisions state.redb
clave export state.redb --revision 12 > recovered.clave
clave probe recovered.clave '(keys minds)'
```

Each journal commit retains a numbered root and its immutable records. `revisions` lists IDs and UTC commit times. `export` defaults to the latest revision and supports live readers. Use a different destination path for exports. Historical revisions remain in the primary indefinitely, including values later edited or collected. To start a fresh history, export the desired revision and serve the export under a new path. Calendar pruning applies to the separate backups. Backups use filesystem copy-on-write clones when available and full file copies otherwise. Budget for the journal’s growth and backup copies on the deployment filesystem.

### Embedding

Use `clave_core::Session::submit` to evaluate one form at a time from Rust. It commits scope changes on success and returns a tagged Clave error on abort. To load the supplied prelude, submit `clave_core::PRELUDE` first.

To round-trip a value from Rust, call `clave_core::write_source(&value)` and pass the text to `clave_core::load_source(&destination_scope, &text)`. Register the same host binding names in the destination. The writer can save an External without sampling it.

Use the [language guide and quick reference](docs/spec/clave.md) for syntax, examples, and primitive contracts. The [engine specification](docs/spec/engine.md) covers embedding, transactions, tail calls, and garbage collection. Both retain Tracey rule IDs and mark draft decisions with **Review**.

To retain a global named `score` when you call `(gc)`, evaluate `(let next-registry (set clave-gc-keep 'score 'score))`, then `(let clave-gc-keep next-registry)` as the next top-level form. The separate forms let the first expression read the existing registry before the second rebinds its name.

### Hosted minds

Set the relevant key in the environment of `clave serve`. Choose an exact model ID when creating the mind. In the composer, `((set-model anthropic claude-opus-5 high))` selects Opus 5 for the current conversation. Inspect `clave/models/options` for the full completion menu. The bundled catalog covers general-purpose hosted models with text and tool calling. Access to individual versions depends on your provider account. [OpenAI models](https://developers.openai.com/api/docs/models/all), [Claude model lifecycle](https://platform.claude.com/docs/en/about-claude/model-deprecations), [Kimi models](https://platform.kimi.ai/docs/models).

| Provider | Server variable | Example |
| --- | --- | --- |
| OpenAI | `OPENAI_API_KEY` | `(mind/new "gpt-4.1-mini-2025-04-14" "oai")` |
| Anthropic | `ANTHROPIC_API_KEY` | `(mind/new "claude-haiku-4-5-20251001" "anthropic")` |
| Moonshot | `MOONSHOT_API_KEY` | `(mind/new "kimi-k3.1-pro" "moonshot")` |

For example, run `clave run '(let id (mind/new "kimi-k3.1-pro" "moonshot"))'`, then `clave run '(mind/send id "Use the clave tool to evaluate (* 6 7).")'`. Inspect the committed conversation with `clave run '(get minds id)'`. Existing state files retain their saved prelude. For older states, use `(mind/record 'configure "kimi-k2.6" SYSTEM.md mind/on-startup "moonshot")` to create a mind directly.

To exercise a paid provider end to end, run `cargo nextest run --run-ignored only -E 'test(=live_moonshot)'`. The other test names are `live_oai` and `live_anthropic`.

Each inference request updates one `stream` event in place in the current mind history. Its ID and start time stay fixed. The `parts` map holds accumulated strings keyed by `(text index)` or `(tool_arguments index)`. Each fragment reaches disk before the next one. When the request ends, the event records `complete`, `provider_error`, or `interrupted`. A tool call’s entry carries its original source, its status, and its result. A running call can expose a Volatile result. Completed entries keep the literal value or fault reason. A subsequent `clave run` reads the history after the server finishes draining inference.

Watch several expressions with `clave query --peer "$CLAVE_PEER" 'score' '(length (keys minds))'`. Each subscription prints an initial value and then updates as state changes. Lines contain only the value. A subscription that attempts a global write reports an error on stderr and closes. Other expressions keep streaming.

### Hands

Start a hand in the directory where its commands should run. Supply the core’s endpoint ID and repeat `--allow-command` for each exact Bash source string the hand can execute.

```sh
clave hand --peer "$CLAVE_PEER" --identity ./hand-identity --allow-command 'pwd'
```

Discover the connected hand with `clave run 'hands'`. From another client, submit `(bash hand-id "pwd")` using its ID string. An ordinary reply contains the terminal status and combined output. While a command runs, `(peek job)` samples a binding created by `(let job (bash hand-id command))`. The optional third argument sets the Bash timeout in seconds (default 10, maximum 28,800). A hand can run several commands concurrently. Each mind tool invocation has its own 300-second deadline. When the completed output exceeds `bash/output-limit` (default 131072 UTF-8 bytes), `bash` returns `(error <symbol>)`. Evaluate that symbol to retrieve the full result map.

Hands log a bounded hostname ping when another hand registers or advertises a new hostname. A successful check reports public DNS resolution and ICMP reachability from that observer. Iroh authenticates the registration separately.
