(begin
  ; The saved sibling order, shared by every client: label-free skeleton nodes (group "key" (children...)) and
  ; (chat "mind"). Labels and membership stay in (tui/sidebar), so an upgraded or hand-written sidebar keeps
  ; deciding what exists and what it is called while this binding only decides where it sits.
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
  (let tui/ordered-sidebar (fn ()
    ((fn (base)
       ((fn (placed) (concat (tui/compose tui/order (tui/flat base) placed) (tui/unplaced base placed)))
        (tui/order-ids tui/order)))
     (tui/sidebar))))

  ; r[impl tui.tree-order]
  (let tui/skeleton (fn (nodes)
    (map (fn (node)
      (if (= (first node) 'group)
          (list 'group (get node 1) (tui/skeleton (get node 3)))
          (list 'chat (get node 1))))
      nodes)))

  ; r[impl tui.tree-order]
  (let tui/subset? (fn (a b)
    (= false (find (fn (x) (if (= false (find (fn (y) (= y x)) b false)) true false)) a false))))
  ; One occurrence each, decided without a length native.
  ; r[impl tui.tree-order]
  (let tui/distinct? (fn (ids)
    (= false (find (fn (x) (if (= (filter (fn (y) (= y x)) ids) (list x)) false true)) ids false))))

  ; A move names the tree it was computed from. Rebinding only when that tree is still the live one is what
  ; stops two clients, or a client holding a stale sidebar sample, from silently discarding each other's work.
  ; r[impl tui.tree-order]
  (let tui/reorder-form (fn (expected next)
    (if (= (tui/skeleton (tui/ordered-sidebar)) expected) true (get {} 'sidebar-moved-under-the-edit))
    ((fn (before after)
       (if (tui/distinct? after) true (get {} 'duplicate-row-in-new-order))
       (if (tui/subset? before after) true (get {} 'new-order-drops-a-row))
       (if (tui/subset? after before) true (get {} 'new-order-invents-a-row)))
     (tui/order-ids expected) (tui/order-ids next))
    ; The order is data: quoted, so publishing it cannot evaluate the rows it names.
    `(begin (let tui/order ',next) 'ok)))
  ; The macro publishes the order at the caller's top level, as tui/send does for a statement.
  ; r[impl tui.tree-order]
  (let tui/reorder (macro (expected next) `(eval (tui/reorder-form ,expected ,next))))
  'ok)
