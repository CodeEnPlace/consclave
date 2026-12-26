(begin
  ; The halt is two writes in one evaluation: an entry the scheduler reads, and a record field the driver
  ; watches. The entry alone would not reach a driver already blocked on a provider stream, and the field
  ; alone would not survive as history. Its value is the entry's own identifier, so every halt is distinct.
  ; r[impl minds.halt]
  (let tui/halt-form (fn (mind)
    (if (get (get minds mind) 'can-halt false) true (get {} 'inferer-does-not-support-halt))
    (if (= (type-of (get (get minds mind) 'transcript)) 'list) true (get {} 'invalid-transcript))
    (let id (fresh-id) at (now-ms))
    `(begin
       (let minds (assoc minds ,mind (assoc
         (assoc (get minds ,mind) 'transcript (append (tui/transcript ,mind) (list ,id ,at 'halt {})))
         'halt ,id)))
       ,id)))
  ; The macro publishes the halt at the caller's top level. Its argument evaluates exactly once.
  ; r[impl minds.halt]
  (let tui/halt (macro (mind) `(eval (tui/halt-form ,mind))))
  'ok)
