(do
  ; r[impl minds.mailbox]
  (let mail/box (fn (id) (get minds/mail id {})))
  ; r[impl minds.mailbox]
  (let mail/queue (fn (id) (get (mail/box id) 'queue '())))
  ; r[impl minds.mailbox]
  (let mail/head (fn (id) (get (get (append (mail/queue id) '(false)) 0) 0)))

  ; Keep the posted IDs after dequeue so retrying a send cannot enqueue it again.
  ; r[impl minds.mailbox]
  (let mail/append (fn (id mid body)
    (if (= mid false) (get () 'invalid-mail-id) true)
    (if (clave/is-plain mid) true (get () 'invalid-mail-id))
    (if (clave/is-plain body) true (get () 'mail-body-must-be-data))
    (let box (mail/box id) seen (get box 'seen {}))
    (if (get seen mid false)
        minds/mail
        (set minds/mail id
          (set (set box 'queue (append (mail/queue id) (list mid body)))
                 'seen (set seen mid true))))))

  ; Macros expand the binding at the caller's top level. Operands of mail/append run exactly once.
  ; r[impl minds.mailbox]
  (let mail/send (macro (id arg & more)
    (if (= more '())
        `(do (let minds/mail (mail/append ,id (fresh-id) ,arg)) true)
        (if (= (rest more) '())
            `(do (let minds/mail (mail/append ,id ,arg ,(get more 0))) true)
            (get () 'wrong-mail-send-arity)))))

  ; r[impl minds.mailbox]
  (let mail/receipts (fn (id) (get (get minds id) 'mail-receipts {})))
  ; r[impl minds.mailbox]
  (let mail/take-form (fn (id mid)
    (let receipt (get (mail/receipts id) mid false))
    (if receipt
        (list 'quote (get receipt 0))
        (if (= (mail/head id) mid)
            `(do
               (let minds (set minds ',id
                 (set (get minds ',id) 'mail-receipts
                   (set (mail/receipts ',id) ',mid
                     (list (get (get (mail/queue ',id) 0) 1))))))
               (let minds/mail (set minds/mail ',id (set (mail/box ',id) 'queue (rest (mail/queue ',id)))))
               (get (get (mail/receipts ',id) ',mid) 0))
            (get () 'mail-is-not-at-head)))))

  ; r[impl minds.mailbox]
  (let mail/take (macro (id mid) `(eval (mail/take-form ,id ,mid))))

  ; Message IDs come from senders. Transcript IDs and executable forms belong to the recipient.
  ; r[impl minds.synthetic-tool]
  (let mail/call (fn (id mid)
    (let call-id (fresh-id))
    (list call-id (now-ms) 'tool_call
      (set (set {origin terminal status queued tool "clave" retry-safe true} 'request_id call-id)
             'source (print (list 'mail/take id (list 'quote mid)))))))

  ; r[impl minds.synthetic-tool]
  (let mail/schedule (macro (id)
    `(if (mail/head ,id)
         (do
           (let minds (set minds ,id
             (set (get minds ,id) 'transcript
               (append (get (get minds ,id) 'transcript)
                 (mail/call ,id (mail/head ,id))))))
           true)
         false)))
  'ok)
