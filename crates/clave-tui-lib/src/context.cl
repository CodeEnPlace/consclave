(do
  ; A substituted form runs in the caller’s frame. Binding names and quoted data stay literal.
  ; r[impl tui.inline-context]
  (let tui/context-pairs (fn (pairs mind)
    (if (= pairs '()) '()
      ((fn (name value tail)
         (cons name (cons (tui/context-form value mind)
           (if (= name 'tui/current-mind) tail (tui/context-pairs tail mind)))))
       (get pairs 0) (get pairs 1) (rest (rest pairs))))))

  ; r[impl tui.inline-context]
  (let tui/context-binds (fn (form)
    (if (= (type-of form) 'list)
      (if (= (get form 0 false) 'let)
        (tui/context-bound-pair (rest form))
        (if (= (get form 0 false) 'do) (find tui/context-binds (rest form) false) false))
      false)))
  ; r[impl tui.inline-context]
  (let tui/context-bound-pair (fn (pairs)
    (if (= pairs '()) false (if (= (get pairs 0) 'tui/current-mind) true
      (tui/context-bound-pair (rest (rest pairs)))))))
  ; r[impl tui.inline-context]
  (let tui/context-sequence (fn (forms mind)
    (if (find tui/context-binds forms false)
      (cons (tui/context-form (get forms 0) mind)
        (if (tui/context-binds (get forms 0)) (rest forms) (tui/context-sequence (rest forms) mind)))
      (map (fn (x) (tui/context-form x mind)) forms))))
  ; r[impl tui.inline-context]
  (let tui/context-param (fn (p) (if (= (type-of p) 'list) (get p 0) p)))
  ; r[impl tui.inline-context]
  (let tui/context-params (fn (params mind)
    (if (= params '()) '()
      ((fn (p tail)
         (cons (if (= (type-of p) 'list) (list (get p 0) (tui/context-form (get p 1) mind)) p)
           (if (= (tui/context-param p) 'tui/current-mind) tail (tui/context-params tail mind))))
       (get params 0) (rest params)))))

  ; r[impl tui.inline-context]
  (let tui/context-map (fn (keys-left source result transform)
    (if (= keys-left '()) result
      ((fn (k) (tui/context-map (rest keys-left) source
        (set result (transform k) (transform (get source k))) transform)) (get keys-left 0)))))
  ; r[impl tui.inline-context]
  (let tui/context-template (fn (form mind depth)
    (if (= (type-of form) 'map)
      (tui/context-map (keys form) form {} (fn (x) (tui/context-template x mind depth)))
    (if (= (type-of form) 'list)
      ((fn (op)
         (if (= op 'quasiquote) (list op (tui/context-template (get form 1) mind (+ depth 1)))
         (if (find (fn (s) (= op s)) '(unquote unquote-splicing) false)
           (list op (if (= depth 1) (tui/context-form (get form 1) mind)
             (tui/context-template (get form 1) mind (- depth 1))))
           (map (fn (x) (tui/context-template x mind depth)) form)))) (get form 0 false))
      form))))
  ; r[impl tui.inline-context]
  (let tui/context-form (fn (form mind)
    (if (= form 'tui/current-mind) mind
    (if (= (type-of form) 'list)
      ((fn (op)
         (if (= op 'quote) form
         (if (= op 'quasiquote) (list op (tui/context-template (get form 1) mind 1))
         (if (= op 'let) (cons op (tui/context-pairs (rest form) mind))
         (if (find (fn (s) (= op s)) '(fn macro proc macro-proc) false)
           ((fn (params body)
              (cons op (cons (tui/context-params params mind)
                (if (find (fn (p) (= (tui/context-param p) 'tui/current-mind)) params false)
                  body (tui/context-sequence body mind))))) (get form 1) (rest (rest form)))
         (if (= op 'do)
           (cons op (tui/context-sequence (rest form) mind))
           (tui/context-sequence form mind))))))) (get form 0 false))
      form))))
  ; r[impl tui.inline-context]
  (let tui/with-context (macro (context form)
    (if (find (fn (name) (= name 'tui/current-mind)) (tui/symbols form) false)
        (tui/context-form form (get context 'mind)) form)))
  'ok)
