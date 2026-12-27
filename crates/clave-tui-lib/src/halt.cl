(begin
  ; r[impl minds.halt]
  (let tui/halt-form (fn (mind)
    (if (= (type-of (get (get minds mind) 'transcript)) 'list) true (get {} 'invalid-transcript))
    (let id (fresh-id) at (now-ms))
    `(begin
       (let minds (assoc minds ,mind (assoc (get minds ,mind) 'transcript
         (append (tui/transcript ,mind) (list ,id ,at 'terminate {})))))
       ,id)))
  ; The macro publishes the halt at the caller's top level. Its argument evaluates exactly once.
  ; r[impl minds.halt]
  (let tui/halt (macro (mind) `(eval (tui/halt-form ,mind))))
  'ok)
