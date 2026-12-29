(fn (predicate items)
  (apply concat
    (map (fn (item)
           (if (apply predicate item ()) (list item) ()))
         items)))
