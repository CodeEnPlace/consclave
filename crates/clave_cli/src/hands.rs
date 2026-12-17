use clave_core::{Outcome, Sample, Scope, SettlingSource, Value, evaluate};
use futures::future::LocalBoxFuture;
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, watch};

pub(crate) struct Job {
    pub id: u64,
    pub command: String,
    pub timeout: u64,
}

#[derive(Clone, Default)]
pub(crate) struct Registry(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    serial: u64,
    peers: HashMap<String, Peer>,
}
struct Peer {
    token: u64,
    description: String,
    jobs: mpsc::UnboundedSender<Job>,
    pending: HashMap<u64, watch::Sender<Output>>,
}

struct Output {
    status: String,
    text: String,
    exit_code: Option<i32>,
}

impl Output {
    fn value(&self) -> Value {
        let mut data = im::ordmap! {Value::sym("status")=>Value::sym(&self.status), Value::sym("output")=>Value::String(self.text.clone())};
        if let Some(code) = self.exit_code {
            data.insert(Value::sym("exit_code"), Value::num(code as f64));
        }
        Value::Map(data)
    }
}

struct Stream(watch::Receiver<Output>);
impl SettlingSource for Stream {
    fn sample(&self) -> Result<Sample, String> {
        let v = self.0.borrow();
        Ok(Sample {
            value: v.value(),
            volatile: v.status == "running",
        })
    }
    fn settled(&self) -> LocalBoxFuture<'static, Result<Value, String>> {
        let mut rx = self.0.clone();
        Box::pin(async move {
            let end = rx
                .wait_for(|v| v.status != "running")
                .await
                .map_err(|_| "hand stream closed")?;
            Ok(end.value())
        })
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        for tx in self.pending.values() {
            tx.send_modify(|v| v.status = "disconnected".into());
        }
    }
}

// r[impl hands.registration] r[impl hands.discovery] r[impl hands.disconnect]
impl Registry {
    pub fn register(
        &self,
        id: String,
        description: String,
        jobs: mpsc::UnboundedSender<Job>,
    ) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.serial += 1;
        let token = state.serial;
        state.peers.insert(
            id,
            Peer {
                token,
                description,
                jobs,
                pending: Default::default(),
            },
        );
        token
    }
    fn with_peer(&self, id: &str, token: u64, f: impl FnOnce(&mut Peer)) {
        if let Some(p) = self.0.lock().unwrap().peers.get_mut(id)
            && p.token == token
        {
            f(p)
        }
    }
    pub fn update(&self, id: &str, token: u64, description: String) {
        self.with_peer(id, token, |p| p.description = description);
    }
    pub fn disconnect(&self, id: &str, token: u64) {
        let mut state = self.0.lock().unwrap();
        if state.peers.get(id).is_some_and(|p| p.token == token) {
            state.peers.remove(id);
        }
    }
    pub fn progress(&self, id: &str, token: u64, job: u64, delta: &str) {
        self.with_peer(id, token, |p| {
            if let Some(tx) = p.pending.get(&job) {
                tx.send_modify(|v| v.text.push_str(delta));
            }
        });
    }
    pub fn finish(&self, id: &str, token: u64, job: u64, status: &str, exit_code: Option<i32>) {
        self.with_peer(id, token, |p| {
            if let Some(tx) = p.pending.remove(&job) {
                tx.send_modify(|v| {
                    v.status = status.into();
                    v.exit_code = exit_code;
                });
            }
        });
    }
    fn install_binding(&self) -> Value {
        let registry = self.clone();
        Value::External(
            "hands".into(),
            Rc::new(move |_| {
                let map = registry
                    .0
                    .lock()
                    .unwrap()
                    .peers
                    .iter()
                    .map(|(id, p)| {
                        (
                            Value::String(id.clone()),
                            Value::String(p.description.clone()),
                        )
                    })
                    .collect();
                Box::pin(async move { Ok(Value::Map(map)) })
            }),
        )
    }
    pub fn install(&self, scope: Scope) -> Result<Scope, String> {
        scope
            .with_host_context(self.clone())
            .with_binding("hands", self.install_binding())?
            .with_binding(
                "run-bash-on-hand",
                Value::Native("run-bash-on-hand".into(), submit),
            )
    }
    pub async fn upgrade(&self, mut root: Scope, host: &Scope) -> Result<Scope, String> {
        let names = ["hands", "run-bash-on-hand", "bash"];
        if names.iter().all(|name| root.global(name).is_some()) {
            return Ok(root);
        }
        let defaults = clave_core::eval::run(host.clone(), clave_core::PRELUDE)
            .await?
            .0;
        let mut added = Vec::new();
        for name in names {
            if root.global(name).is_none() {
                root = root.with_binding(
                    name,
                    defaults
                        .global(name)
                        .ok_or("missing bundled hand binding")?,
                )?;
                added.push(Value::sym(name));
            }
        }
        if let Some(Value::Map(mut keep)) = root.global("clave-gc-keep") {
            let key = Value::String("hands".into());
            if !keep.contains_key(&key) {
                keep.insert(key, Value::list(added));
                root = root.with_binding("clave-gc-keep", Value::Map(keep))?;
            }
        }
        Ok(root)
    }

    fn start(&self, id: &str, timeout: u64, command: String) -> Result<Value, String> {
        let mut state = self.0.lock().unwrap();
        state.serial += 1;
        let serial = state.serial;
        let peer = state.peers.get_mut(id).ok_or("hand offline")?;
        let (tx, rx) = watch::channel(Output {
            status: "running".into(),
            text: String::new(),
            exit_code: None,
        });
        peer.jobs
            .send(Job {
                id: serial,
                command,
                timeout,
            })
            .map_err(|_| "hand offline")?;
        peer.pending.insert(serial, tx);
        Ok(Value::Settling("bash".into(), Rc::new(Stream(rx))))
    }
}

// r[impl hands.execution] r[impl hands.bash] r[impl hands.timeout]
fn submit(mut scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        if forms.len() != 3 {
            return Err("run-bash-on-hand expects hand ID, timeout and command".into());
        }
        let mut args = Vec::new();
        for form in forms {
            let v;
            (scope, v) = evaluate(scope, form).await?;
            args.push(v.into_datum());
        }
        let [
            Value::String(id),
            Value::Number(seconds),
            Value::String(command),
        ] = args.as_slice()
        else {
            return Err("expected hand ID string, numeric timeout and Bash string".into());
        };
        let seconds = seconds.0;
        let max = crate::hand_runner::MAX_TIMEOUT_SECONDS;
        if !(1.0..=max as f64).contains(&seconds) || seconds.fract() != 0.0 {
            return Err(format!(
                "timeout must be a whole number of seconds from 1 to {max}"
            ));
        }
        let value = scope
            .host_context::<Registry>()
            .ok_or("no hand registry")?
            .start(id, seconds as u64, command.clone())?;
        Ok((scope, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clave_core::{PRELUDE, eval, print, read};

    #[tokio::test]
    async fn upgrades_existing_store_and_preserves_custom_bash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let legacy = eval::run(
            crate::inference::host().unwrap(),
            "(let bash (fn () 42) saved 17)",
        )
        .await
        .unwrap()
        .0;
        std::fs::write(&path, legacy.write_state().unwrap()).unwrap();
        let mut store = crate::store::Store::open(&path).await.unwrap();
        assert_eq!(store.eval("(bash)").await.unwrap(), "42");
        assert_eq!(store.eval("hands").await.unwrap(), "{}");
        assert_eq!(
            store.eval("(type-of run-bash-on-hand)").await.unwrap(),
            "native"
        );
        assert_eq!(store.eval("saved").await.unwrap(), "17");
    }

    // r[verify hands.registration] r[verify hands.discovery] r[verify hands.bash]
    // r[verify hands.execution] r[verify hands.timeout] r[verify hands.disconnect]
    #[tokio::test]
    async fn registration_submissions_preview_and_replacement_share_one_session() {
        let registry = Registry::default();
        let scope = eval::run(
            registry.install(crate::inference::host().unwrap()).unwrap(),
            PRELUDE,
        )
        .await
        .unwrap()
        .0;
        let (tx, mut jobs) = mpsc::unbounded_channel();
        let token = registry.register("a".into(), "u@a:/".into(), tx);
        let (scope, _) = eval::run(scope, "(let prior hands)").await.unwrap();
        registry.update("a", token, "u@b:/tmp".into());
        assert_eq!(
            print(
                &eval::run(scope.clone(), "(get prior \"a\")")
                    .await
                    .unwrap()
                    .1
            ),
            r#"(ok "u@a:/")"#
        );
        let (scope, _) = eval::submit(scope, read("(let x (bash \"a\" \"one\"))").unwrap())
            .await
            .unwrap();
        let (scope, _) = eval::submit(scope, read("(let y (bash \"a\" \"two\" 1))").unwrap())
            .await
            .unwrap();
        let first = jobs.try_recv().unwrap();
        let second = jobs.try_recv().unwrap();
        assert_eq!(
            (
                first.command.as_str(),
                first.timeout,
                second.command.as_str(),
                second.timeout
            ),
            ("one", 10, "two", 1)
        );
        registry.progress("a", token, first.id, "abc");
        assert_eq!(
            print(&eval::run(scope.clone(), "(peek x)").await.unwrap().1),
            r#"{output "abc" status running}"#
        );
        registry.finish("a", token, first.id, "exited", Some(3));
        assert_eq!(
            print(&eval::run(scope.clone(), "x").await.unwrap().1),
            r#"{exit_code 3 output "abc" status exited}"#
        );
        let (tx, _) = mpsc::unbounded_channel();
        registry.register("a".into(), "new".into(), tx);
        registry.disconnect("a", token);
        assert_eq!(
            print(&eval::run(scope.clone(), "y").await.unwrap().1),
            r#"{output "" status disconnected}"#
        );
        assert_eq!(
            print(
                &eval::run(scope.clone(), "(get hands \"a\")")
                    .await
                    .unwrap()
                    .1
            ),
            r#"(ok "new")"#
        );
        assert!(
            eval::run(scope.clone(), "(bash \"a\" \"x\" 301)")
                .await
                .is_err()
        );
        assert!(eval::run(scope, "(bash \"offline\" \"x\")").await.is_err());
    }
}
