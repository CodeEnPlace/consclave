; r[impl tui.sidebar-metadata]
(fn (rows placements preferred)
  (let lookup (fn (id) (find (fn (r) (= (get r 1) id)) rows false)))
  (let write (fn (p)
    ((fn (id group position row)
       (if (= (list (first row) (get row 3)) (list position group)) true
         `(let minds (assoc minds ,id (assoc (get minds ,id) 'transcript
            (append (get (get minds ,id) 'transcript)
              (list (fresh-id) (now-ms) 'sidebar (assoc (assoc {} 'position ,position) 'group ',group))))))))
     (first p) (get p 1) (get p 2) (lookup (first p)))))
  ; A single chat usually fits between its neighbors without writing to another mind.
  ; Tied positions or interleaved groups can require renumbering the affected rows.
  (let candidate (if preferred
    ((fn (p before after)
       (assoc p 2 (if before
         (if after (+ (* 0.5 (first before)) (* 0.5 (first after))) (+ 1 (first before)))
         (if after (- (first after) 1) 0))))
     (first preferred) (lookup (get preferred 1)) (lookup (get preferred 2))) false))
  (let fits (if candidate
    ((fn (projected)
       (= (map first placements) (map (fn (n) (get n 1))
          (filter (fn (n) (= (first n) 'chat)) (tui/flat (tui/group-rows (tui/sort-rows projected) '()))))))
     (map (fn (r) (if (= (get r 1) (first candidate))
       (assoc (assoc r 0 (get candidate 2)) 3 (get candidate 1)) r)) rows))
    false))
  (cons 'begin (append (map write (if fits (list candidate) placements)) ''ok)))
