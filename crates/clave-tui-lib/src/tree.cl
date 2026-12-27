(begin
  ; Older installs and operator-defined sidebar trees can carry an explicit group skeleton.
  ; Stock moves append transcript metadata over this baseline.
  ; r[impl tui.tree-order]
  (let tui/order '())

  ; Every node of a rendered tree as (tag id label children), depth first. map and concat rather than
  ; element-wise recursion: nesting then follows the depth of the tree, not the number of minds.
  ; r[impl tui.tree-order]
  (let tui/flat (fn (nodes)
    (apply concat '() (map (fn (node)
      (if (= (first node) 'group)
          (concat (list (list 'group (get node 1) (get node 2) (get node 3))) (tui/flat (get node 3)))
          (list (list 'chat (get node 1) (get node 2) '()))))
      nodes))))
  ; r[impl tui.tree-order]
  (let tui/lookup (fn (flat tag id)
    (find (fn (entry) (if (= (first entry) tag) (= (get entry 1) id) false)) flat false)))

  ; Every (tag id) the saved order names, at any depth.
  ; r[impl tui.tree-order]
  (let tui/order-ids (fn (order)
    (apply concat '() (map (fn (node)
      (if (= (first node) 'group)
          (concat (list (list 'group (get node 1))) (tui/order-ids (get node 2)))
          (list (list 'chat (get node 1)))))
      order))))
  ; r[impl tui.tree-order]
  (let tui/placed? (fn (placed node)
    (if (= false (find (fn (id) (= id (list (first node) (get node 1)))) placed false)) false true)))

  ; Base nodes the order says nothing about, keeping their own nesting. A placed node contributes nothing
  ; here: it is emitted at the position the order gives it, and must not also appear at its original one.
  ; r[impl tui.tree-order]
  (let tui/unplaced (fn (nodes placed)
    (apply concat '() (map (fn (node)
      (if (tui/placed? placed node) '()
        (list (if (= (first node) 'group)
                  (list 'group (get node 1) (get node 2) (tui/unplaced (get node 3) placed))
                  node))))
      nodes))))

  ; The saved order rendered against the live tree. A named node that no longer exists is dropped rather than
  ; faulting: the order outlives the minds it mentions. A group that disappears takes nothing with it — its
  ; rows are still real, so they rise to where the group used to sit rather than vanishing with it.
  ; r[impl tui.tree-order]
  (let tui/compose (fn (order flat placed)
    (apply concat '() (map (fn (node)
      ((fn (base)
         (if (= base false)
           (if (= (first node) 'group) (tui/compose (get node 2) flat placed) '())
           (if (= (first node) 'group)
               (list (list 'group (get node 1) (get base 2)
                       (concat (tui/compose (get node 2) flat placed)
                               (tui/unplaced (get base 3) placed))))
               (list (list 'chat (get node 1) (get base 2))))))
       (tui/lookup flat (first node) (get node 1))))
      order))))

  ; r[impl tui.tree-order]
  (let tui/base-tree (fn ()
    ((fn (base)
       ((fn (placed) (concat (tui/compose tui/order (tui/flat base) placed) (tui/unplaced base placed)))
        (tui/order-ids tui/order)))
     (tui/sidebar))))

  ; r[impl tui.sidebar-metadata]
  (let tui/stock-tree? (fn ()
    (= (uneval tui/sidebar) '(fn ()
      (list (list 'group "minds" "Minds" (map (fn (id) (list 'chat id (tui/label id))) (keys minds))))))))
  ; r[impl tui.sidebar-metadata]
  (let tui/metadata-field (fn (events key expected fallback)
    (get (last (filter (fn (fields) (= (type-of (get fields key false)) expected)) events) {}) key fallback)))
  ; r[impl tui.sidebar-metadata]
  (let tui/mind-row (fn (node path)
    ((fn (events)
       (list (tui/metadata-field events 'position 'number 'unplaced)
             (get node 1)
             (tui/metadata-field events 'name 'string (get node 2))
             (tui/metadata-field events 'group 'list path)))
     (map (fn (entry) (get entry 3))
       (filter (fn (entry) (= (get entry 2 false) 'sidebar)) (tui/transcript (get node 1)))))))
  ; r[impl tui.sidebar-metadata]
  (let tui/mind-rows (fn (nodes path)
    (apply concat '() (map (fn (node)
      (if (= (first node) 'chat) (list (tui/mind-row node path))
        (tui/mind-rows (get node 3) (append path (get node 1))))) nodes))))
  ; Doubling keeps traversal depth logarithmic for long shell output.
  ; r[impl tui.hand-output]
  (let tui/indices (fn (points indices stride)
    (if (get points stride false)
      (tui/indices points (concat indices (map (fn (i) (+ i stride)) indices)) (+ stride stride))
      (filter (fn (i) (get points i false)) indices))))
  ; r[impl tui.sidebar-metadata]
  (let tui/stock-rows (fn (base)
    ((fn (rows)
       (map (fn (i)
         ((fn (r) (if (= (first r) 'unplaced) (assoc r 0 i) r)) (get rows i)))
         (tui/indices rows '(0) 1)))
     (tui/mind-rows base '()))))
  ; Choose a pivot near the middle without walking one stack frame per mind.
  ; r[impl tui.sidebar-metadata]
  (let tui/pivot (fn (rows n)
    (if (get rows (* 2 n) false) (tui/pivot rows (* 2 n)) (first (get rows n)))))
  ; r[impl tui.sidebar-metadata]
  (let tui/sort-rows (fn (rows)
    (if (get rows 1 false)
      ((fn (pivot)
         (concat (tui/sort-rows (filter (fn (r) (< (first r) pivot)) rows))
                 (filter (fn (r) (= (first r) pivot)) rows)
                 (tui/sort-rows (filter (fn (r) (< pivot (first r))) rows))))
       (tui/pivot rows 1))
      rows)))
  ; r[impl tui.sidebar-metadata]
  (let tui/group-rows (fn (rows path)
    ((fn (depth)
      (apply concat '() (map (fn (row)
        ((fn (group)
           (if group
             ((fn (member?)
                (if (= (find member? rows false) row)
                  ((fn (next)
                     (list (list 'group (if (= next '("minds")) "minds" (print next))
                       (if (= next '("minds")) "Minds" group)
                       (tui/group-rows (filter member? rows) next))))
                   (append path group))
                  '()))
              (fn (r) (= (get (get r 3) depth false) group)))
             (list (list 'chat (get row 1) (get row 2)))))
         (get (get row 3) depth false))) rows)))
     (apply + (map (fn (key) 1) path)))))
  ; r[impl tui.sidebar-metadata]
  (let tui/ordered-sidebar (fn ()
    ((fn (base)
       (if (tui/stock-tree?)
         ((fn (rows) (if (= rows '()) base (tui/group-rows (tui/sort-rows rows) '())))
          (tui/stock-rows base))
         base))
     (tui/base-tree))))
  'ok)
