(begin
  ; r[impl tui.tool-renderer]
  (let tui/join (fn (& parts) (list->string (apply concat (map string->list parts)))))
  ; r[impl tui.discovery]
  (let tui/prefix-points? (fn (prefix points)
    (if (= prefix '()) true
      (if (= (first prefix) (get points 0 false))
        (tui/prefix-points? (rest prefix) (rest points)) false))))
  ; r[impl tui.discovery]
  (let tui/prefix? (fn (prefix text) (tui/prefix-points? (string->list prefix) (string->list text))))
  ; Doubling keeps traversal depth logarithmic for long shell output.
  ; r[impl tui.hand-output]
  (let tui/indices (fn (points indices stride)
    (if (get points stride false)
      (tui/indices points (concat indices (map (fn (i) (+ i stride)) indices)) (+ stride stride))
      (filter (fn (i) (get points i false)) indices))))
  ; r[impl tui.hand-output]
  (let tui/output-preview (fn (points indices ends rows)
    (map (fn (n)
      (if (= n 'ellipsis) "..."
        ((fn (start stop)
           (list->string (map (fn (i) (get points i))
             (filter (fn (i) (if (< i start) false (< i stop))) indices))))
         (if (= n 0) 0 (+ 1 (get ends (- n 1))))
         ((fn (end) (if (= (get points end false) 10)
             (if (= (get points (- end 1) false) 13) (- end 1) end) end)) (get ends n)))))
      (if (get rows 5 false) (list 0 1 'ellipsis (get rows -2) (last rows)) rows))))
  ; r[impl tui.hand-output]
  (let tui/output-lines (fn (text)
    ((fn (points)
       ((fn (indices)
          ((fn (breaks)
             ((fn (ends) (tui/output-preview points indices ends (tui/indices ends '(0) 1)))
               (if (= points '()) '() (if (= (last points) 10) breaks (append breaks (+ 1 (last indices)))))))
           (filter (fn (i) (= (get points i) 10)) indices)))
        (tui/indices points '(0) 1)))
     (string->list text))))
  'ok)
