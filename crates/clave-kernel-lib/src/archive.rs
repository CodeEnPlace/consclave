use clave_lang::{Interpreter, Object, Scope, Value, evaluate, read};
use std::thread;

// r[impl archive.dump]
// r[impl server.recovery]
/// Replay a trusted local dump against fresh stock bindings. No kernel host or external transport is installed.
pub fn load(text: &str) -> Result<Object, String> {
    thread::scope(|threads| {
        thread::Builder::new()
            .name("clave-archive-reader".into())
            .stack_size(Interpreter::STACK_BYTES)
            .spawn_scoped(threads, || {
                let form = read(text).map_err(|err| err.to_string())?;
                if !matches!(&form, Value::List(xs) if xs.front() == Some(&Value::sym("do"))) {
                    return Err("expected a (do ...) archive".into());
                }
                let caller = iroh::SecretKey::generate().public();
                let (scope, _) =
                    futures::executor::block_on(evaluate(Scope::for_archive_replay(caller), &form))
                        .map_err(|err| err.to_string())?;
                scope
                    .globals
                    .validate_admin_keys()
                    .map_err(|err| err.to_string())?;
                Ok(scope.globals)
            })
            .map_err(|err| err.to_string())?
            .join()
            .map_err(|_| "archive reader panicked".to_owned())?
    })
}
