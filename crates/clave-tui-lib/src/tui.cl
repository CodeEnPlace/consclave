(begin
  ; r[impl tui.messages]
  (let tui/transcript (fn (mind) (get (get minds mind {}) 'transcript '())))
  ; r[impl tui.messages]
  (let tui/event-ids (fn (mind) (map first (tui/transcript mind))))
  ; r[impl tui.sidebar]
  (let tui/label (fn (id) (get (get minds id) 'label id)))
  ; r[impl tui.sidebar]
  (let tui/sidebar (fn ()
    (list (list 'group "minds" "Minds" (map (fn (id) (list 'chat id (tui/label id))) (keys minds))))))

  ; r[impl tui.tool-renderer]
  (let tui/field (fn (entry key fallback) (get (get entry 3) key fallback)))
  ; r[impl tui.tool-renderer]
  (let tui/parts-text (fn (parts)
    (apply string-append (map (fn (key) (if (= (first key) 'text) (get parts key) "")) (keys parts)))))
  ; r[impl tui.inference-events]
  (let tui/live-parts (fn (parts)
    ((fn (thinking answer)
       (if (= thinking "") (list 'live 'blue answer 'markdown)
         (list 'live 'cyan (string-append "Thinking: " thinking (if (= answer "") "" (string-append "\n\n" answer))))))
     (apply string-append (map (fn (key) (if (= (first key) 'thinking) (get parts key) "")) (keys parts)))
     (tui/parts-text parts))))
  ; A completed stream and the adjacent assistant statement describe the same answer.
  ; r[impl tui.tool-renderer]
  (let tui/stream (fn (entry)
    (if (= (tui/field entry 'status 'complete) 'active)
        (tui/live-parts (tui/field entry 'parts {}))
        '(final blue ""))))
  ; r[impl tui.tool-renderer]
  (let tui/result-for (fn (mind id)
    (find (fn (entry) (if (= (get entry 2) 'tool_result) (= (tui/field entry 'call_id "") id) false))
          (tui/transcript mind) false)))
  ; r[impl tui.hand-output]
  (let tui/tool-result (fn (source ok output)
    ((fn (value)
       (if (= (list (type-of (get value 'exit-code false)) (type-of (get value 'output false))) '(number string))
         ((fn (lines)
            (list 'final (if (= (get value 'exit-code) 0) 'green 'red)
              (apply string-append source (map (fn (line) (string-append "\n" line))
                (if (get lines 5 false)
                  (list (first lines) (get lines 1) "..." (get lines -2) (last lines))
                  lines)))))
          (string-lines (get value 'output)))
         (list 'final (if ok 'green 'red) (if (= output "") source (string-append source "\n" output)))))
     (if ok (if (string-prefix? "{exit-code " output) (read output) {}) {}))))
  ; r[impl tui.tool-renderer]
  (let tui/tool (fn (entry result)
    (if (= (type-of result) 'list)
        (tui/tool-result (tui/field entry 'source "") (= (tui/field result 'status 'error) 'ok)
                         (tui/field result 'output ""))
        (list 'live 'yellow (tui/field entry 'source "")))))
  ; r[impl tui.tool-renderer]
  (let tui/finish (fn (entry)
    (if (= (tui/field entry 'detail "") "")
        '(final white "")
        (list 'final 'red (string-append (symbol->string (tui/field entry 'reason 'fault)) ": " (tui/field entry 'detail ""))))))
  ; r[impl tui.tool-renderer]
  (let tui/row (fn (mind entry kind)
    (if (= kind 'statement)
        ((fn (role)
           (list 'final (if (= role 'user) 'magenta 'blue) (tui/field entry 'text "")
             (if (find (fn (r) (= role r)) '(user assistant) false) 'markdown 'plain)))
         (tui/field entry 'role 'system))
    (if (= kind 'stream) (tui/stream entry)
    (if (= kind 'tool_call) (tui/tool entry (tui/result-for mind (first entry)))
    (if (= kind 'model_change) (list 'final 'yellow (string-append "Model: " (print (tui/field entry 'model '()))))
    (if (= kind 'thinking) (list 'final 'cyan (string-append "Thinking: " (tui/field entry 'text "")))
    (if (= kind 'tool_completion) (list 'final 'white (tui/field entry 'text ""))
    (if (= kind 'finish) (tui/finish entry) '(final white ""))))))))))
  ; r[impl tui.tool-renderer]
  (let tui/render-event (fn (mind id)
    ((fn (entry) (tui/row mind entry (get entry 2)))
     (find (fn (entry) (= (first entry) id)) (tui/transcript mind) false))))

  ; The macro publishes the statement at the caller's top level. Its arguments evaluate exactly once.
  ; r[impl tui.composer]
  (let tui/send-form (fn (mind text)
    (if (= (type-of text) 'string) true (get {} 'expected-message-string))
    (if (= (type-of (get (get minds mind) 'transcript)) 'list) true (get {} 'invalid-transcript))
    (let id (fresh-id) at (now-ms))
    `(begin
       (let minds (assoc minds ,mind (assoc (get minds ,mind) 'transcript
         (append (tui/transcript ,mind) (list ,id ,at 'statement (assoc {role user} 'text ,text))))))
       ,id)))
  ; r[impl tui.composer]
  (let tui/send (macro (mind text) `(eval (tui/send-form ,mind ,text))))

  ; r[impl tui.inline-completion]
  (let tui/forms '(if let fn macro begin do quote quasiquote unquote unquote-splicing apply eval peek lock unlock
                   map filter find clave/locked-by clave/is-volatile clave/is-external clave/is-plain
                   clave/is-pure clave/is-unwindable))
  ; r[impl tui.inline-completion]
  (let tui/symbols (fn (node)
    (if (= (type-of node) 'symbol) (list node)
    (if (= (type-of node) 'list) (apply concat (map tui/symbols node))
    (if (= (type-of node) 'map)
        (apply concat (map (fn (key) (concat (tui/symbols key) (tui/symbols (get node key)))) (keys node)))
        '())))))
  ; r[impl tui.inline-completion]
  (let tui/matches (fn (word)
    (if (= (type-of word) 'symbol)
        (map (fn (name) (list name))
             (filter (fn (name) (string-prefix? (symbol->string word) (symbol->string name)))
                     (concat tui/forms (clave/binding-names))))
        '())))
  ; r[impl tui.inline-completion]
  (let tui/inline-sexp-helper-completions (fn (form index)
    (tui/matches (get (tui/symbols form) index ""))))
  'ok)
