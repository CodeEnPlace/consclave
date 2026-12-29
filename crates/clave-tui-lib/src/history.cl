(fn (mind id action text)
  ; r[impl tui.history-edit]
  (let history-refuse (fn (reason) (do (eval reason) (get () (list reason)))))

  ; r[impl tui.history-edit]
  (let history-record (fn (mind)
    (if (= false (find (fn (key) (= key mind)) (keys minds) false))
        (history-refuse 'tui/history-unknown-mind)
        (get minds mind))))
  ; r[impl tui.history-edit]
  (let history-entries (fn (mind)
    (if (= (type-of (get (history-record mind) 'transcript '())) 'list)
        (get (history-record mind) 'transcript '())
        (history-refuse 'tui/history-invalid-transcript))))

  ; r[impl tui.history-edit]
  (let history-list? (fn (value) (= 'list (type-of value))))
  ; r[impl tui.history-edit]
  (let history-known? (fn (id ids) (if (= false (find (fn (other) (= other id)) ids false)) false true)))

  ; r[impl tui.history-edit]
  ; Double the index range to keep call depth logarithmic on long transcripts.
  (let history-indices (fn (recur entries indices stride)
    (if (history-list? (get entries stride false))
        (recur recur entries (concat indices (map (fn (i) (+ stride i)) indices)) (+ stride stride))
        indices)))
  ; r[impl tui.history-edit]
  (let history-positions (fn (entries)
    (filter (fn (i) (history-list? (get entries i false))) (history-indices history-indices entries '(0) 1))))
  ; r[impl tui.history-edit]
  (let history-position (fn (entries positions id)
    (find (fn (i) (= (get (get entries i) 0) id)) positions false)))

  ; r[impl tui.history-edit]
  (let history-entry (fn (mind id)
    (if (history-known? id (map (fn (entry) (get entry 0)) (history-entries mind)))
        (find (fn (entry) (= (get entry 0) id)) (history-entries mind) false)
        (history-refuse 'tui/history-unknown-event))))
  ; r[impl tui.history-edit]
  (let history-statement? (fn (entry)
    (if (= (get entry 2) 'statement)
        (history-known? (get (get entry 3) 'role 'system) '(user assistant))
        false)))

  ; r[impl tui.history-edit]
  (let history-inferring? (fn (mind)
    (if (= (type-of (get (history-record mind) 'active-index false)) 'number)
        true
        (= 'active (find (fn (status) (= status 'active))
                         (map (fn (entry)
                                (if (= (get entry 2) 'stream) (get (get entry 3) 'status 'complete) 'settled))
                              (history-entries mind))
                         false)))))

  ; r[impl tui.history-edit]
  ; r[impl tui.history-replay]
  (let history-boundary (fn (record entries positions)
    ((fn (tail)
       (if (= 'string (type-of tail))
           ((fn (at) (if (= false at) -1 at)) (history-position entries positions tail))
           -1))
     (get record 'fork-tail false))))
  ; r[impl tui.history-edit]
  (let history-live (fn (entries positions boundary)
    (map (fn (i) (get entries i)) (filter (fn (i) (< boundary i)) positions))))
  ; r[impl tui.history-edit]
  (let history-unmatched (fn (entries)
    ((fn (calls results) (find (fn (id) (if (history-known? id results) false true)) calls false))
     (map (fn (entry) (get entry 0)) (filter (fn (entry) (= (get entry 2) 'tool_call)) entries))
     (map (fn (entry) (get (get entry 3) 'call_id ""))
          (filter (fn (entry) (= (get entry 2) 'tool_result)) entries)))))

  ; r[impl tui.history-edit]
  ; r[impl tui.history-replay]
  (let history-next (fn (entries positions cut id action replacement)
    (if (= action 'edit) (map (fn (entry) (if (= (get entry 0) id) replacement entry)) entries)
    (if (= action 'delete) (filter (fn (entry) (if (= (get entry 0) id) false true)) entries)
    (if (= action 'truncate)
        (map (fn (i) (get entries i)) (filter (fn (i) (< i cut)) positions))
        (history-refuse 'tui/history-unknown-action))))))

  ; r[impl tui.history-replay]
  (let history-tail (fn (entries) (get (get entries -1 '(false)) 0)))
  ; r[impl tui.history-replay]
  (let history-startup (fn (record entries)
    ((fn (found) (if (history-list? found) found (get record 'fork-startup false)))
     (find (fn (entry) (= (get entry 2) 'startup)) entries false))))

  ; r[impl tui.history-fork]
  ; r[impl tui.history-replay]
  ; The archive retains the replay boundary and startup prompts for a restored branch.
  (let history-backup (fn (record entries at)
    (set (set (set (set (set {} 'at at) 'transcript entries)
             'forked-from (get record 'forked-from false))
           'fork-tail (get record 'fork-tail false))
         'fork-startup (get record 'fork-startup false))))

  ; r[impl tui.history-edit]
  ; r[impl tui.history-fork]
  ; r[impl tui.history-replay]
  (if (= (type-of text) 'string) true (history-refuse 'tui/history-expected-string))
  (if (history-inferring? mind) (history-refuse 'tui/history-mind-is-inferring) true)
  (let record (history-record mind)
       entries (history-entries mind)
       entry (history-entry mind id)
       at (now-ms)
       event (fresh-id)
       backup (fresh-id))
  (let positions (history-positions entries))
  (if (= false (history-unmatched
                 (history-live entries positions (history-boundary record entries positions))))
      true
      (history-refuse 'tui/history-tool-outstanding))
  (if (history-known? action '(edit delete))
      (if (history-statement? entry) true (history-refuse 'tui/history-not-a-statement))
      true)
  (let next (history-next entries positions (history-position entries positions id) id action
              (if (= action 'edit)
                  (list event (get entry 1) (get entry 2) (set (get entry 3) 'text text))
                  false)))
  `(do
     (let minds (set minds ,mind
       (set
         (set
           (set
             (set
               (set (get minds ,mind) 'archive
                 (set (get (get minds ,mind) 'archive {}) ,backup ',(history-backup record entries at)))
               'forked-from ,backup)
             'fork-startup ',(history-startup record entries))
           'fork-tail ,(history-tail next))
         'transcript ',next)))
     (list ,backup ,(if (= action 'edit) event false))))
