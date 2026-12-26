(begin
  ; r[impl minds.terminal]
  (let minds/wake mail/head)
  ; r[impl minds.terminal]
  (let minds/on-terminal (macro (id) `(mail/schedule ,id)))
  'ok)
