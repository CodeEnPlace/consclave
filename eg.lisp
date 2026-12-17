(get minds "j5s36bnd") ; makes ->
(ok
  (("op8645nu" "2026-12-15T11:30:50.418Z" configure {model "tool" provider "test" thinking_level none})
   ("h6c6xe2p" "2026-12-15T11:30:50.420Z" startup
     {context "## Skills\n- clave: info on the clave language" system "minimal system prompt"})
   ("j0kcnz8l" "2026-12-15T11:30:58.317Z" statement
     {role user
      text "(calls \"(cond ((let x 1) x))\" \"x\" \"(cond ((let saved x) (cond ((let x (+ saved 1)) x))))\" \"x\")"})
   ("n5axrjxn" "2026-12-15T11:30:58.336Z" tool_call {request_id "yvy6o40s" source (cond ((let x 1) x)) tool "clave"})
   ("u1dhasrz" "2026-12-15T11:30:58.336Z" tool_call {request_id "yvy6o40s" source "x" tool "clave"})
   ("wpxkidva" "2026-12-15T11:30:58.336Z" tool_call
     {request_id "yvy6o40s" source (string-concat (bash 1 "echo foo") (bash 2 "echo bar")) tool "clave"})
   ("ig6u529t" "2026-12-15T11:30:58.336Z" tool_call {request_id "yvy6o40s" source "x" tool "clave"})
   ("yfzanfg8" "2026-12-15T11:30:58.336Z" usage {cost {currency "USD" micros 0 source reported} request_id "yvy6o40s"})
   ("16vxhn80" "2026-12-15T11:30:58.336Z" finish {raw_reason "tool_calls" reason tool_use request_id "yvy6o40s"})
   ("n3mwrrka" "2026-12-15T11:30:58.352Z" tool_result {call_id "n5axrjxn" output "1" request_id "yvy6o40s" status ok})
   ("wtlqe2ag" "2026-12-15T11:30:58.375Z" tool_result {call_id "u1dhasrz" output "1" request_id "yvy6o40s" status ok})
   ("47zdubkp" "2026-12-15T11:30:58.410Z" tool_result {call_id "wpxkidva" output "2" request_id "yvy6o40s" status ok})
   ("2lmvvtz7" "2026-12-15T11:30:58.433Z" tool_result {call_id "ig6u529t" output "2" request_id "yvy6o40s" status ok})
   ("lykup4o5" "2026-12-15T11:30:58.457Z" statement {request_id "oiqry5k9" role assistant text "1 1 2 2"})
   ("j9p9pc0f" "2026-12-15T11:30:58.457Z" usage {cost {currency "USD" micros 0 source reported} request_id "oiqry5k9"})
   ("6xts0838" "2026-12-15T11:30:58.457Z" finish {raw_reason "stop" reason end_turn request_id "oiqry5k9"})))


; after the first bash has resolved but the second hasn't
(peek (get minds "j5s36bnd" 1 "wpxkidva" 3 'source )) ; makes ->
'(string-concat "foo" (bash 2 "echo bar"))

; while second bar runs
(peek (get minds "j5s36bnd" 1 "wpxkidva" 3 'source )) ; makes ->
"fooba"

; once both bashs have resolved
(peek (get minds "j5s36bnd" 1 "wpxkidva" 3 'source )) ; makes ->
"foobar"
