use crate::snapshots;
use clave_core::{PRELUDE, Scope, Value, eval, print};
use futures::{StreamExt, future::LocalBoxFuture, stream::FuturesUnordered};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use tokio::sync::mpsc;

pub(crate) type SharedStore = Rc<RefCell<Store>>;
type Job = LocalBoxFuture<'static, ()>;

/// Shared by all local tasks so a failed directory sync also stops detached continuations.
#[derive(Clone, Default)]
pub(crate) struct StoreHealth(Rc<Cell<bool>>);

impl StoreHealth {
    // r[impl server.poison]
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.0.get() {
            Err("state durability uncertain; restart required".into())
        } else {
            Ok(())
        }
    }

    pub(crate) async fn drive<F: Future>(&self, work: F) -> Result<F::Output, String> {
        let mut work = std::pin::pin!(work);
        std::future::poll_fn(|cx| {
            self.check()?;
            let progress = work.as_mut().poll(cx);
            self.check()?;
            progress.map(Ok)
        })
        .await
    }
}

/// The lock spans the whole lifetime of this root, including every read and replacement of the primary inode.
pub struct Store {
    pub(crate) hands: crate::hands::Registry,
    path: PathBuf,
    _lock: File,
    root: Scope,
    published: tokio::sync::watch::Sender<Scope>,
    persisted: bool,
    last_checkpoint: Option<String>,
    pub(crate) health: StoreHealth,
    sync_directory: fn(&File) -> io::Result<()>,
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(err) if err.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            let name = path.file_name().ok_or(err)?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent.canonicalize()?.join(name))
        }
        result => result,
    }
}

pub(crate) fn tagged(reason: String) -> String {
    print(&Value::list([Value::sym("error"), Value::String(reason)]))
}

// r[impl server.recovery]
fn recovery(host: &Scope, path: &Path, reason: &str, backups: &[PathBuf]) -> String {
    for backup in backups {
        if fs::read_to_string(backup).is_ok_and(|text| Scope::load_state(host, &text).is_ok()) {
            return format!(
                "{}: {reason}; newest readable backup: {}",
                path.display(),
                backup.display()
            );
        }
    }
    format!("{}: {reason}; no readable backup found", path.display())
}

impl Store {
    // r[impl server.session] r[impl cli.commit] r[impl cli.initial]
    async fn load(path: &Path) -> Result<Self, String> {
        let path = canonical(path).map_err(|err| err.to_string())?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_added_extension("lock"))
            .map_err(|err| format!("state lock: {err}"))?;
        lock.lock().map_err(|err| format!("state lock: {err}"))?;
        let hands = crate::hands::Registry::default();
        let host = hands.install(crate::inference::host()?)?;
        let (root, persisted) = match fs::read_to_string(&path) {
            Ok(text) => {
                let (root, version) =
                    Scope::load_state_versioned(&host, &text).map_err(|reason| {
                        match snapshots::candidates(&path) {
                            Ok(backups) => recovery(&host, &path, &reason, &backups),
                            Err(err) => format!("{reason}; cannot list backups: {err}"),
                        }
                    })?;
                let root = hands.upgrade(root, &host).await?;
                let root = if version < 3 {
                    crate::inference::upgrade_hooks(root, &host).await?
                } else {
                    root
                };
                (root, true)
            }
            Err(err) => {
                let backups = snapshots::candidates(&path)
                    .map_err(|list_err| format!("{err}; cannot list backups: {list_err}"))?;
                if err.kind() != io::ErrorKind::NotFound || !backups.is_empty() {
                    return Err(recovery(&host, &path, &err.to_string(), &backups));
                }
                (eval::run(host, PRELUDE).await?.0, false)
            }
        };
        Ok(Self {
            hands,
            path,
            _lock: lock,
            published: tokio::sync::watch::channel(root.clone()).0,
            root,
            persisted,
            last_checkpoint: None,
            health: StoreHealth::default(),
            sync_directory: File::sync_all,
        })
    }

    // r[impl server.session]
    pub async fn open(path: &Path) -> Result<Self, String> {
        let mut store = Self::load(path).await?;
        if store.persisted {
            snapshots::prune(&store.path)
                .map_err(|err| format!("cannot prune snapshots: {err}"))?;
        } else {
            store.commit(&store.root.write_state()?)?;
        }
        Ok(store)
    }

    pub fn root(&self) -> &Scope {
        &self.root
    }

    pub fn published(&self) -> tokio::sync::watch::Receiver<Scope> {
        self.published.subscribe()
    }

    pub(crate) fn save(&mut self, candidate: Scope) -> Result<(), String> {
        self.commit(&crate::inference::durable_state(&candidate)?)?;
        self.published.send_replace(candidate.clone());
        self.root = candidate;
        Ok(())
    }

    // r[impl minds.scheduler]
    #[cfg(test)]
    pub async fn infer_until_idle(&mut self) -> Result<(), String> {
        while let Some(next) =
            crate::inference::next(&self.root.clone(), |root| self.save(root)).await?
        {
            self.save(next)?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    // r[impl cli.commit] r[impl server.durability] r[impl server.retention]
    fn commit(&mut self, text: &str) -> Result<(), String> {
        self.health.check()?;
        let parent = self.path.parent().expect("absolute primary has a parent");
        let dir = File::open(parent).map_err(|err| format!("open state directory: {err}"))?;
        let mut temp =
            NamedTempFile::new_in(parent).map_err(|err| format!("create new state: {err}"))?;
        writeln!(temp, "{text}").map_err(|err| format!("write new state: {err}"))?;
        if self.persisted {
            let mode = fs::metadata(&self.path)
                .map_err(|err| format!("read primary permissions: {err}"))?
                .permissions();
            temp.as_file()
                .set_permissions(mode)
                .map_err(|err| format!("copy primary permissions: {err}"))?;
        }
        temp.as_file()
            .sync_all()
            .map_err(|err| format!("sync new state: {err}"))?;
        if self.persisted {
            snapshots::archive(&self.path)
                .map_err(|err| format!("archive previous state: {err}"))?;
        }
        temp.persist(&self.path)
            .map_err(|err| format!("replace primary: {err}"))?;
        if let Err(err) = (self.sync_directory)(&dir) {
            self.health.0.set(true);
            return Err(format!(
                "primary replaced but directory sync failed; durability uncertain, restart required: {err}"
            ));
        }
        self.persisted = true;
        self.last_checkpoint = Some(text.to_owned());
        // Pruning is housekeeping. Once the primary is durable, rolling back or reporting an abort would be incorrect.
        if let Err(err) = snapshots::prune(&self.path) {
            eprintln!(
                "{}: committed; snapshot pruning will retry: {err}",
                self.path.display()
            );
        }
        Ok(())
    }

    // r[impl server.session] r[impl cli.form] r[impl cli.abort] r[impl server.durability]
    // r[impl minds.history-authority]
    pub(crate) fn accept(&mut self, candidate: Scope) -> Result<(), String> {
        self.health.check()?;
        if !self.persisted || !self.root.same_root(&candidate) {
            self.save(candidate)?;
        }
        Ok(())
    }

    pub(crate) fn driven(self) -> (SharedStore, mpsc::UnboundedReceiver<Job>) {
        let store = Rc::new(RefCell::new(self));
        let current = Rc::downgrade(&store);
        let weak = current.clone();
        let (send, receive) = mpsc::unbounded_channel();
        let health = store.borrow().health.clone();
        let root = store
            .borrow()
            .root
            .clone()
            .with_driver(Rc::new(move |job| {
                let health = health.clone();
                let guarded: Job = Box::pin(async move {
                    let _ = health.drive(job).await;
                });
                let _ = send.send(guarded);
            }))
            .with_current_root(Rc::new(move || {
                current.upgrade().map(|store| store.borrow().root.clone())
            }))
            .with_updates(Rc::new(move |before, after| {
                let store = weak.upgrade().ok_or("store closed")?;
                let mut store = store.borrow_mut();
                let merged = store.root.merge_updates(&before, &after);
                store.accept(merged)
            }));
        store.borrow_mut().root = root.clone();
        store.borrow().published.send_replace(root);
        (store, receive)
    }

    pub(crate) async fn submit(store: &SharedStore, source: &str) -> Result<Value, String> {
        let health = store.borrow().health.clone();
        health.check()?;
        let root = store.borrow().root.clone();
        let (candidate, value) = health
            .drive(eval::submit(root, clave_core::read(source)?))
            .await??;
        store.borrow_mut().accept(candidate)?;
        Ok(value)
    }

    pub(crate) fn checkpoint(&mut self) -> Result<(), String> {
        self.health.check()?;
        let Some(previous) = &self.last_checkpoint else {
            return Ok(());
        };
        let current = crate::inference::durable_state(&self.root)?;
        if previous != &current {
            self.commit(&current)?;
            self.published.send_replace(self.root.clone());
        }
        Ok(())
    }

    #[cfg(test)]
    pub async fn eval(&mut self, source: &str) -> Result<String, String> {
        self.health.check().map_err(tagged)?;
        let (candidate, result) =
            eval::submit(self.root.clone(), clave_core::read(source).map_err(tagged)?)
                .await
                .map_err(tagged)?;
        self.accept(candidate).map_err(tagged)?;
        eval::settle(result)
            .await
            .map(|v| print(&v))
            .map_err(tagged)
    }
}

// r[impl cli.probe] r[impl cli.commit]
pub async fn probe(path: &Path, source: &str) -> Result<String, String> {
    let (store, mut jobs) = Store::load(path).await?.driven();
    let value = Store::submit(&store, source).await.map_err(tagged)?;
    let health = store.borrow().health.clone();
    let mut completion = std::pin::pin!(health.drive(eval::settle(value)));
    let mut active = FuturesUnordered::new();
    let mut result = None;
    loop {
        health.check().map_err(tagged)?;
        while let Ok(job) = jobs.try_recv() {
            active.push(job);
        }
        if result.is_some() && active.is_empty() {
            break;
        }
        tokio::select! {
            value = &mut completion, if result.is_none() => result = Some(value.map_err(tagged)?),
            Some(job) = jobs.recv() => active.push(job),
            Some(()) = active.next(), if !active.is_empty() => {}
        }
    }
    store.borrow_mut().checkpoint().map_err(tagged)?;
    result.unwrap().map(|v| print(&v)).map_err(tagged)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
