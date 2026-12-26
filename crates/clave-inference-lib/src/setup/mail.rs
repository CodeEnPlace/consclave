//! Install userspace code with deployment authority. The shared mailbox data remains writable by senders.
use super::state::{present, protect};
use crate::mind::mutate;
use clave_lang::{Value, print, read};
use iroh::endpoint::Connection;

// r[impl minds.mailbox]
// r[impl minds.terminal]
// r[impl minds.hook-authority]
pub(super) async fn seed(connection: &Connection) -> Result<(), String> {
    mutate(
        connection,
        "(if (clave/is-pure minds/mail) true (begin (let minds/mail {}) true))",
    )
    .await?;
    for source in [include_str!("mail.cl"), include_str!("hooks.cl")] {
        let Value::List(forms) = read(source).map_err(|e| e.to_string())? else {
            return Err("expected mail definitions".into());
        };
        for form in forms.iter().skip(1).take(forms.len() - 2) {
            let Value::List(binding) = form else {
                return Err("invalid mail definition".into());
            };
            let Some(Value::Symbol(name)) = binding.get(1) else {
                return Err("missing mail binding name".into());
            };
            if !present(connection, name).await? {
                let install = format!("(begin {} (lock {name}) true)", print(form));
                super::state::concede(mutate(connection, &install).await)?;
            }
            protect(connection, name).await?;
        }
    }
    Ok(())
}
