(begin
  ; Editing a mind's history is a write into somebody else's record, so every hook here is written to fail
  ; rather than to repair. No operation in this dialect raises a fault that carries a message, so a refusal
  ; first evaluates a symbol naming its reason, which the kernel reports as "unbound symbol tui/history-...".
  ; Should somebody bind that name, the lookup would succeed and the refusal would evaporate, so the fallback
  ; is a key that is missing from an empty map no matter what anyone binds: a refusal always faults, and it
  ; usually says why. r[tui.history-edit] needs only that a refused change leave the transcript untouched.
  ; r[impl tui.history-edit]
  (let tui/history-refuse (fn (reason) (begin (eval reason) (get {} reason))))

  ; A record, not the absent-mind fallback other hooks use: a history change must never invent a conversation.
  ; r[impl tui.history-edit]
  (let tui/history-record (fn (mind)
    (if (= false (find (fn (key) (= key mind)) (keys minds) false))
        (tui/history-refuse 'tui/history-unknown-mind)
        (get minds mind))))
  ; r[impl tui.history-edit]
  (let tui/history-entries (fn (mind)
    (if (= (type-of (get (tui/history-record mind) 'transcript '())) 'list)
        (get (tui/history-record mind) 'transcript '())
        (tui/history-refuse 'tui/history-invalid-transcript))))

  ; Entry bodies never cross `=` or `if` in this file. A stream entry that is still publishing holds a Volatile
  ; under 'parts, and both of those settle their arguments, so comparing an entry would resample a live
  ; provider call. Ids, kinds and statuses come out with `get` and `type-of`, which settle neither.
  ; r[impl tui.history-edit]
  (let tui/history-list? (fn (value) (= 'list (type-of value))))
  ; r[impl tui.history-edit]
  (let tui/history-known? (fn (id ids) (if (= false (find (fn (other) (= other id)) ids false)) false true)))

  ; Positions, because the dialect has neither a fold nor an indexed traversal, and charges a nesting level per
  ; call: walking a transcript one entry at a time would hit the evaluator's depth limit, and asking each entry
  ; where it sits relative to another costs a Lisp call per pair. Doubling the index list instead recurses once
  ; per power of two and leaves every later pass linear.
  ; r[impl tui.history-edit]
  (let tui/history-indices (fn (entries indices stride)
    (if (tui/history-list? (get entries stride false))
        (tui/history-indices entries (concat indices (map (fn (i) (+ stride i)) indices)) (+ stride stride))
        indices)))
  ; r[impl tui.history-edit]
  (let tui/history-positions (fn (entries)
    (filter (fn (i) (tui/history-list? (get entries i false))) (tui/history-indices entries '(0) 1))))
  ; r[impl tui.history-edit]
  (let tui/history-position (fn (entries positions id)
    (find (fn (i) (= (first (get entries i)) id)) positions false)))

  ; r[impl tui.history-edit]
  (let tui/history-entry (fn (mind id)
    (if (tui/history-known? id (map first (tui/history-entries mind)))
        (find (fn (entry) (= (first entry) id)) (tui/history-entries mind) false)
        (tui/history-refuse 'tui/history-unknown-event))))
  ; r[impl tui.history-edit]
  (let tui/history-statement? (fn (entry)
    (if (= (get entry 2) 'statement)
        (tui/history-known? (get (get entry 3) 'role 'system) '(user assistant))
        false)))

  ; The text an editor opens: exactly what was stored, not what the renderer makes of it.
  ; r[impl tui.history-edit]
  (let tui/edit-text (fn (mind id)
    ((fn (entry)
       (if (tui/history-statement? entry)
           (get (get entry 3) 'text "")
           (tui/history-refuse 'tui/history-not-a-statement)))
     (tui/history-entry mind id))))

  ; An inference in flight owns the tail of the transcript, and r[minds.halt] is how an operator takes it back.
  ; 'active-index is the driver's own marker; the stream status covers a record written before it existed.
  ; r[impl tui.history-edit]
  (let tui/history-inferring? (fn (mind)
    (if (= (type-of (get (tui/history-record mind) 'active-index false)) 'number)
        true
        (= 'active (find (fn (status) (= status 'active))
                         (map (fn (entry)
                                (if (= (get entry 2) 'stream) (get (get entry 3) 'status 'complete) 'settled))
                              (tui/history-entries mind))
                         false)))))

  ; Everything at or before 'fork-tail is retained history: r[tui.history-replay] keeps it as context and never
  ; runs it again, so a call left unanswered down there is a settled fact rather than work in progress. Past
  ; that boundary a call without its result belongs to a turn that is still happening, and rewriting underneath
  ; it would race the tool runner for the same transcript.
  ; r[impl tui.history-edit]
  ; r[impl tui.history-replay]
  (let tui/history-boundary (fn (record entries positions)
    ((fn (tail)
       (if (= 'string (type-of tail))
           ((fn (at) (if (= false at) -1 at)) (tui/history-position entries positions tail))
           -1))
     (get record 'fork-tail false))))
  ; r[impl tui.history-edit]
  (let tui/history-live (fn (entries positions boundary)
    (map (fn (i) (get entries i)) (filter (fn (i) (< boundary i)) positions))))
  ; r[impl tui.history-edit]
  (let tui/history-unmatched (fn (entries)
    ((fn (calls results) (find (fn (id) (if (tui/history-known? id results) false true)) calls false))
     (map first (filter (fn (entry) (= (get entry 2) 'tool_call)) entries))
     (map (fn (entry) (get (get entry 3) 'call_id ""))
          (filter (fn (entry) (= (get entry 2) 'tool_result)) entries)))))

  ; r[tui.history-replay] settles what a cut may leave behind: an unmatched call, or nothing at all. No
  ; structural repair happens here, and nothing is rewritten to look settled, because the retained entries are
  ; the mind's record of what happened.
  ; r[impl tui.history-edit]
  ; r[impl tui.history-replay]
  (let tui/history-next (fn (entries positions cut id action replacement)
    (if (= action 'edit) (map (fn (entry) (if (= (first entry) id) replacement entry)) entries)
    (if (= action 'delete) (filter (fn (entry) (if (= (first entry) id) false true)) entries)
    (if (= action 'truncate)
        (map (fn (i) (get entries i)) (filter (fn (i) (< i cut)) positions))
        (tui/history-refuse 'tui/history-unknown-action))))))

  ; The two fields the inferer projects a forked history through: where the retained entries stop, and the
  ; startup entry whose prompts a cut may have removed. A branch that never had either carries false.
  ; r[impl tui.history-replay]
  (let tui/history-tail (fn (entries) (get (last entries '(false)) 0)))
  ; r[impl tui.history-replay]
  (let tui/history-startup (fn (record entries)
    ((fn (found) (if (tui/history-list? found) found (get record 'fork-startup false)))
     (find (fn (entry) (= (get entry 2) 'startup)) entries false))))

  ; A backup is a branch, not just a transcript: it carries the boundary fields and the pointer that were live
  ; when it was taken, so restoring one restores the replay rules it was written under.
  ; r[impl tui.history-fork]
  ; r[impl tui.history-replay]
  (let tui/history-backup (fn (record entries at)
    (assoc (assoc (assoc (assoc (assoc {} 'at at) 'transcript entries)
             'forked-from (get record 'forked-from false))
           'fork-tail (get record 'fork-tail false))
         'fork-startup (get record 'fork-startup false))))

  ; The whole change is one form evaluated at the caller's top level, so the backup, the new transcript, the
  ; pointer and the projection fields commit together or not at all, which is what r[tui.history-fork] asks
  ; for. The backup lives in the mind's own record: it inherits the record's lock, so it keeps the transcript's
  ; write permissions, and the sidebar lists minds rather than record fields, so it stays out of the tree.
  ;
  ; The event id is the operator's view of the conversation. Resolving it here, against the transcript this
  ; evaluation reads, is what makes a change submitted against a view that has since moved fail instead of
  ; rewriting whichever entry now sits in that position.
  ; r[impl tui.history-edit]
  ; r[impl tui.history-fork]
  ; r[impl tui.history-replay]
  (let tui/change-history-form (fn (mind id action text)
    (if (= (type-of text) 'string) true (tui/history-refuse 'tui/history-expected-string))
    (if (tui/history-inferring? mind) (tui/history-refuse 'tui/history-mind-is-inferring) true)
    (let record (tui/history-record mind)
         entries (tui/history-entries mind)
         entry (tui/history-entry mind id)
         at (now-ms)
         event (fresh-id)
         backup (fresh-id))
    (let positions (tui/history-positions entries))
    (if (= false (tui/history-unmatched
                   (tui/history-live entries positions (tui/history-boundary record entries positions))))
        true
        (tui/history-refuse 'tui/history-tool-outstanding))
    (if (tui/history-known? action '(edit delete))
        (if (tui/history-statement? entry) true (tui/history-refuse 'tui/history-not-a-statement))
        true)
    ; An edit changes the identifier and the text and nothing else. The entry keeps the moment it was said,
    ; its role and every other field the mind recorded; when the edit happened is the backup's business.
    (let next (tui/history-next entries positions (tui/history-position entries positions id) id action
                (if (= action 'edit)
                    (list event (get entry 1) (get entry 2) (assoc (get entry 3) 'text text))
                    false)))
    `(begin
       (let minds (assoc minds ,mind
         (assoc
           (assoc
             (assoc
               (assoc
                 (assoc (get minds ,mind) 'archive
                   (assoc (get (get minds ,mind) 'archive {}) ,backup ',(tui/history-backup record entries at)))
                 'forked-from ,backup)
               'fork-startup ',(tui/history-startup record entries))
             'fork-tail ,(tui/history-tail next))
           'transcript ',next)))
       (list ,backup ,(if (= action 'edit) event false)))))
  ; The macro publishes the change at the caller's top level, under the caller's own authority, and its
  ; arguments evaluate exactly once. It answers (backup-id new-event-id), and false where an action makes none.
  ; r[impl tui.history-edit]
  ; r[impl tui.history-fork]
  (let tui/change-history (macro (mind id action text)
    `(eval (tui/change-history-form ,mind ,id ,action ,text))))
  'ok)
