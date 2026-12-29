//! Forms sent by this client. Mutations execute at the caller's top level, in one kernel evaluation.
use crate::net::string;
use clave_lang::{Value, print};

// r[impl tui.new-mind]
// r[impl tui.direct-actions]
pub const NEW_MIND: &str = "(eval ((fn (id)
    (if (get minds id false) (get () 'mind-id-collision)
        `(do (let minds (set minds ,id {})) ,id))) (fresh-id)))";

// r[impl tui.messages]
pub fn event_ids(mind: &str) -> String {
    format!(
        "(map (fn (entry) (get entry 0)) (get (get minds {} {{}}) 'transcript '()))",
        string(mind)
    )
}

// r[impl tui.composer]
// r[impl minds.halt]
fn append(mind: &str, event: &str) -> String {
    format!("(eval ((fn (mind id at)
        (if (= (type-of (get (get minds mind) 'transcript false)) 'list) true (get () 'invalid-transcript))
        `(do (let minds (set minds ,mind (set (get minds ,mind) 'transcript
            (append (get (get minds ,mind) 'transcript) (list ,id ,at {event}))))) ,id))
        {} (fresh-id) (now-ms)))", string(mind))
}

// r[impl tui.composer]
pub fn send(mind: &str, text: &str) -> String {
    append(
        mind,
        &format!("'statement (set {{role user}} 'text {})", string(text)),
    )
}

// r[impl minds.halt]
pub fn halt(mind: &str) -> String {
    append(mind, "'terminate {}")
}

// r[impl tui.history-edit]
pub fn edit_text(mind: &str, id: &str) -> String {
    format!(
        "((fn (entry)
        (if (= (get entry 2 false) 'statement)
            (if (find (fn (role) (= role (get (get entry 3) 'role false))) '(user assistant) false)
                (get (get entry 3) 'text) (get () 'not-a-statement))
            (get () 'not-a-statement)))
        (find (fn (entry) (= (get entry 0) {})) (get (get minds {}) 'transcript) '()))",
        string(id),
        string(mind)
    )
}

// r[impl tui.history-edit]
// r[impl tui.history-fork]
// r[impl tui.history-replay]
pub fn change_history(mind: &str, id: &str, action: &str, text: &str) -> String {
    format!(
        "(eval ({} {} {} '{} {}))",
        include_str!("history.cl"),
        string(mind),
        string(id),
        print(&Value::sym(action)),
        string(text)
    )
}
