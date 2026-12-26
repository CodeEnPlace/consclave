(begin
  ; r[impl minds.mailbox]
  (let mail/box (fn (id) (get minds/mail id {})))
  ; r[impl minds.mailbox]
  (let mail/queue (fn (id) (get (mail/box id) 'queue '())))
  ; r[impl minds.mailbox]
  (let mail/head (fn (id) (first (first (append (mail/queue id) '(false))))))

  ; Keep the posted IDs after dequeue so retrying a send cannot enqueue it again.
  ; r[impl minds.mailbox]
  (let mail/append (fn (id mid body)
    (if (= mid false) (get {} 'invalid-mail-id) true)
    (if (clave/is-plain mid) true (get {} 'invalid-mail-id))
    (if (clave/is-plain body) true (get {} 'mail-body-must-be-data))
    (let box (mail/box id) seen (get box 'seen {}))
    (if (get seen mid false)
        minds/mail
        (assoc minds/mail id
          (assoc (assoc box 'queue (append (mail/queue id) (list mid body)))
                 'seen (assoc seen mid true))))))

  ; Macros expand the binding at the caller's top level. Operands of mail/append run exactly once.
  ; r[impl minds.mailbox]
  (let mail/send (macro (id arg & more)
    (if (= more '())
        `(begin (let minds/mail (mail/append ,id (fresh-id) ,arg)) true)
        (if (= (rest more) '())
            `(begin (let minds/mail (mail/append ,id ,arg ,(first more))) true)
            (get {} 'wrong-mail-send-arity)))))

  ; r[impl minds.mailbox]
  (let mail/receipts (fn (id) (get (get minds id) 'mail-receipts {})))
  ; r[impl minds.mailbox]
  (let mail/take-form (fn (id mid)
    (let receipt (get (mail/receipts id) mid false))
    (if receipt
        (list 'quote (first receipt))
        (if (= (mail/head id) mid)
            `(begin
               (let minds (assoc minds ',id
                 (assoc (get minds ',id) 'mail-receipts
                   (assoc (mail/receipts ',id) ',mid
                     (list (get (first (mail/queue ',id)) 1))))))
               (let minds/mail (assoc minds/mail ',id (assoc (mail/box ',id) 'queue (rest (mail/queue ',id)))))
               (first (get (mail/receipts ',id) ',mid)))
            (get {} 'mail-is-not-at-head)))))

  ; r[impl minds.mailbox]
  (let mail/take (macro (id mid) `(eval (mail/take-form ,id ,mid))))

  ; Message IDs come from senders. Transcript IDs and executable forms belong to the recipient.
  ; r[impl minds.synthetic-tool]
  (let mail/call (fn (id mid)
    (let call-id (fresh-id))
    (list call-id (now-ms) 'tool_call
      (assoc (assoc {origin terminal status queued tool "clave" retry-safe true} 'request_id call-id)
             'source (print (list 'mail/take id (list 'quote mid)))))))

  ; r[impl minds.synthetic-tool]
  (let mail/schedule (macro (id)
    `(if (mail/head ,id)
         (begin
           (let minds (assoc minds ,id
             (assoc (get minds ,id) 'transcript
               (append (get (get minds ,id) 'transcript)
                 (mail/call ,id (mail/head ,id))))))
           true)
         false)))
  'ok)
