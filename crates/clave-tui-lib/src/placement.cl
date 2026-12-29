; r[impl tui.sidebar-metadata]
(fn (rows placements preferred)
  (let lookup (fn (id) (find (fn (r) (= (get r 1) id)) rows false)))
  (let write (fn (p)
    ((fn (id group position row)
       (if (= (list (get row 0) (get row 3)) (list position group)) true
         `(let minds (set minds ,id (set (get minds ,id) 'transcript
            (append (get (get minds ,id) 'transcript)
              (list (fresh-id) (now-ms) 'sidebar (set (set {} 'position ,position) 'group ',group))))))))
     (get p 0) (get p 1) (get p 2) (lookup (get p 0)))))
  ; A single chat usually fits between its neighbors without writing to another mind.
  ; Tied positions or interleaved groups can require renumbering the affected rows.
  (let candidate (if preferred
    ((fn (p before after)
       (set p 2 (if before
         (if after (+ (* 0.5 (get before 0)) (* 0.5 (get after 0))) (+ 1 (get before 0)))
         (if after (- (get after 0) 1) 0))))
     (get preferred 0) (lookup (get preferred 1)) (lookup (get preferred 2))) false))
  (let fits (if candidate
    ((fn (projected)
       (= (map (fn (entry) (get entry 0)) placements) (map (fn (n) (get n 1))
          (filter (fn (n) (= (get n 0) 'chat)) (tui/flat (tui/group-rows (tui/sort-rows projected) '()))))))
     (map (fn (r) (if (= (get r 1) (get candidate 0))
       (set (set r 0 (get candidate 2)) 3 (get candidate 1)) r)) rows))
    false))
  (cons 'do (append (map write (if fits (list candidate) placements)) ''ok)))
