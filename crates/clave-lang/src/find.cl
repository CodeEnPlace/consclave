; r[impl eval.list-traversal]
((fn ()
  (let width (fn (self count span)
    (if (< span count) (self self count (+ span span)) span)))
  ; Both halves have integral indexes because the starting span is a power of two.
  (let search (fn (self predicate items count start span (half (* span 0.5)))
    (if (< start count)
      (if (= span 1)
        ((fn (item)
           (if (apply predicate item ()) (macro (unused) (list 'quote item)) false))
         (get items start))
        ((fn (hit) (if hit hit (self self predicate items count (+ start half) half)))
         (self self predicate items count start half)))
      false)))
  (let prepare (fn (predicate)
    ; Check the target before evaluating the caller's collection, even when empty.
    (map predicate ())
    ; Appending a spare slot samples a pending list once without demanding its elements.
    (fn (input (items (append input ())) (count (- (len items) 1))
               (hit (search search predicate items count 0 (width width count 1))))
      (if hit hit (macro (fallback) fallback)))))
  ; The chosen macro quotes the original item or expands the fallback in the caller's frame.
  (macro (predicate items fallback)
    (list (list (list prepare predicate) items) fallback))))
