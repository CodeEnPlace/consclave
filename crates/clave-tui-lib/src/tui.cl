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
    (apply tui/join (map (fn (key) (if (= (first key) 'text) (get parts key) "")) (keys parts)))))
  ; r[impl tui.inference-events]
  (let tui/live-parts (fn (parts)
    ((fn (thinking answer)
       (if (= thinking "") (list 'live 'blue answer 'markdown)
         (list 'live 'ansi7 (tui/join "Thinking: " thinking (if (= answer "") "" (tui/join "\n\n" answer))))))
     (apply tui/join (map (fn (key) (if (= (first key) 'thinking) (get parts key) "")) (keys parts)))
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
              (apply tui/join source (map (fn (line) (tui/join "\n" line))
                lines))))
          (tui/output-lines (get value 'output)))
         (list 'final (if ok 'green 'red) (if (= output "") source (tui/join source "\n" output)))))
     (if ok (if (tui/prefix? "{exit-code " output) (read output) {}) {}))))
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
        (list 'final 'red (tui/join (print (tui/field entry 'reason 'fault)) ": " (tui/field entry 'detail ""))))))
  ; r[impl tui.tool-renderer]
  (let tui/row (fn (mind entry kind)
    (if (= kind 'statement)
        ((fn (role)
           (list 'final (if (= role 'user) 'magenta 'blue) (tui/field entry 'text "")
             (if (find (fn (r) (= role r)) '(user assistant) false) 'markdown 'plain)))
         (tui/field entry 'role 'system))
    (if (= kind 'stream) (tui/stream entry)
    (if (= kind 'tool_call) (tui/tool entry (tui/result-for mind (first entry)))
    (if (= kind 'model_change) (list 'final 'yellow (tui/join "Model: " (print (tui/field entry 'model '()))))
    (if (= kind 'thinking) (list 'final 'ansi7 (tui/join "Thinking: " (tui/field entry 'text "")))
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
  (let tui/discovery '(tui/current-mind mail/send tui/new-mind minds/SYSTEM.md minds/AGENTS.md
                       minds/default-model tui/render-event tui/sidebar uneval))
  ; r[impl tui.new-mind]
  (let tui/new-mind (macro ()
    (let id (fresh-id))
    `(if (get minds ,id false) (get {} 'mind-id-collision)
       (begin (let minds (assoc minds ,id {})) ,id))))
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
             (filter (fn (name) (if (= word '||) true (tui/prefix? (print word) (print name))))
                     tui/discovery))
        '())))
  ; r[impl tui.inline-completion]
  (let tui/inline-sexp-helper-completions (fn (form index)
    (tui/matches (get (tui/symbols form) index ""))))
  'ok)
