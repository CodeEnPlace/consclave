use crate::{
    journal::{self, Journal},
    snapshots,
};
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
    journal: Option<Journal>,
    write_journal: bool,
    pub(crate) health: StoreHealth,
    sync_directory: fn(&File) -> io::Result<()>,
}

pub(crate) fn lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_added_extension("lock"))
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
        if read_snapshot(backup, None, host).is_ok() {
            return format!(
                "{}: {reason}; newest readable backup: {}",
                path.display(),
                backup.display()
            );
        }
    }
    format!("{}: {reason}; no readable backup found", path.display())
}

pub(crate) fn read_snapshot(
    path: &Path,
    revision: Option<u64>,
    host: &Scope,
) -> Result<Scope, String> {
    if journal::is_database(path).map_err(|e| e.to_string())? {
        journal::snapshot(path, revision, host).map_err(|e| e.to_string())
    } else if revision.is_some() {
        Err("historical revisions require a Clave journal".into())
    } else {
        Scope::load_state(host, &fs::read_to_string(path).map_err(|e| e.to_string())?)
    }
}

/// The previous bundled UI registered its shortcut map in this list. Removing the marker
/// makes the migration one-shot, so later manual edits and GC decisions remain authoritative.
// r[impl cli.inline-upgrade]
async fn upgrade_inline_composer(root: Scope, host: &Scope) -> Result<(Scope, bool), String> {
    let Some(Value::Map(mut keep)) = root.global("clave-gc-keep") else {
        return Ok((root, false));
    };
    let Some(Value::List(group)) = keep.get_mut(&Value::String("state".into())) else {
        return Ok((root, false));
    };
    let old = Value::sym("clave/human/shortcuts");
    const HELPER: &str = "clave/human/inline-sexp-helper-completions";
    let migrate_shortcuts = group.contains(&old);
    let migrate_model =
        group.contains(&Value::sym("mind/new")) && !group.contains(&Value::sym("with-mind"));
    let matches_definition = |name: &str, previous: &[&str]| {
        if let Some(v @ Value::Function(_)) = root.global(name)
            && let Ok(source) = clave_core::write_source(&v)
            && let Ok(form) = clave_core::read(&source)
        {
            previous
                .iter()
                .any(|s| clave_core::read(s).is_ok_and(|old| old == form))
        } else {
            false
        }
    };
    let upgrade_helper = matches_definition(
        HELPER,
        &[
            include_str!("store/legacy-inline-helper.clave"),
            include_str!("store/skill-inline-helper.clave"),
            include_str!("store/ranked-inline-helper.clave"),
        ],
    );
    let migrate_spawn =
        group.contains(&Value::sym("mind/new")) && !group.contains(&Value::sym("mind/spawn"));
    let upgrade_setter = migrate_spawn
        && matches_definition(
            "set-model",
            &[r#"(fn (provider model level) (error "no current mind"))"#],
        );
    let previous_options = root.global("mind/model-options");
    let upgrade_options = [
        include_str!("store/legacy-model-options.clave"),
        include_str!("store/ranked-model-options.clave"),
    ]
    .iter()
    .any(|source| clave_core::read(source).ok() == previous_options);
    let migrate_catalog = group.contains(&Value::sym("mind/model-options"))
        && !group.contains(&Value::sym("clave/models/options"));
    if !migrate_shortcuts
        && !migrate_model
        && !upgrade_helper
        && !upgrade_options
        && !migrate_spawn
        && !migrate_catalog
    {
        return Ok((root, false));
    }

    let defaults = eval::run(host.clone(), PRELUDE).await?.0;
    let mut root = root;
    if upgrade_options {
        root = root.with_binding("mind/model-options", clave_core::model_catalog::options())?;
    }
    let mut install = Vec::new();
    if migrate_catalog || migrate_model {
        if let Some(options) = root.global("mind/model-options") {
            root = root.with_binding("clave/models/options", options)?;
        }
        install.push("clave/models/options");
    }
    if migrate_shortcuts {
        install.extend(["skill", HELPER]);
    }
    if migrate_model {
        install.extend([
            "mind/model-options",
            "mind/set-model",
            "set-model",
            "with-mind",
        ]);
    }
    if migrate_spawn {
        install.push("mind/spawn");
    }
    for (upgrade, name) in [(upgrade_helper, HELPER), (upgrade_setter, "set-model")] {
        if upgrade {
            root = root.with_binding(
                name,
                defaults
                    .global(name)
                    .ok_or("missing bundled composer binding")?,
            )?;
        }
    }
    for name in install {
        if root.global(name).is_none() {
            root = root.with_binding(
                name,
                defaults
                    .global(name)
                    .ok_or("missing bundled composer binding")?,
            )?;
        }
        if !group.contains(&Value::sym(name)) {
            group.push_back(Value::sym(name));
        }
    }
    if migrate_shortcuts {
        group.retain(|k| k != &old);
        if root
            .global("clave/human/shortcuts")
            .is_some_and(|v| !matches!(v, Value::Map(m) if m.is_empty()))
        {
            // Retain the custom registry as data without retaining the old migration marker.
            group.push_back(Value::list([old]));
        }
    }
    Ok((root.with_binding("clave-gc-keep", Value::Map(keep))?, true))
}

impl Store {
    // r[impl server.session] r[impl cli.commit] r[impl cli.initial]
    async fn load(path: &Path, serve: bool) -> Result<Self, String> {
        let path = canonical(path).map_err(|err| err.to_string())?;
        let lock = lock_file(&path).map_err(|err| format!("state lock: {err}"))?;
        lock.lock().map_err(|err| format!("state lock: {err}"))?;
        let hands = crate::hands::Registry::default();
        let host = hands.install(crate::inference::host()?)?;
        let mut journal = None;
        let binary = match journal::is_database(&path) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.to_string()),
        };
        let (root, persisted) = if binary {
            let opened = if serve {
                Journal::open(&path).and_then(|j| Ok((j.latest(&host)?, Some(j))))
            } else {
                journal::load_for_probe(&path, &host).map(|root| (root, None))
            };
            let (root, j) = opened.map_err(|e| {
                recovery(
                    &host,
                    &path,
                    &e.to_string(),
                    &snapshots::candidates(&path).unwrap_or_default(),
                )
            })?;
            journal = j;
            (root, true)
        } else {
            match fs::read_to_string(&path) {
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
                    (eval::run(host.clone(), PRELUDE).await?.0, false)
                }
            }
        };
        let (root, upgraded) = upgrade_inline_composer(root, &host).await?;
        let mut store = Self {
            write_journal: binary
                || (!persisted && path.extension().is_some_and(|ext| ext == "redb")),
            journal,
            hands,
            path,
            _lock: lock,
            published: tokio::sync::watch::channel(root.clone()).0,
            root,
            persisted,
            last_checkpoint: None,
            health: StoreHealth::default(),
            sync_directory: File::sync_all,
        };
        if upgraded && serve && store.journal.is_some() {
            store.persist_scope(&store.root.clone())?;
        }
        Ok(store)
    }

    // r[impl server.session]
    pub async fn open(path: &Path) -> Result<Self, String> {
        let mut store = Self::load(path, true).await?;
        store.write_journal = true;
        if let Some(journal) = &store.journal {
            snapshots::prune_committed(
                &store.path,
                chrono::Utc::now(),
                journal.committed_at().map_err(|e| e.to_string())?,
            )
            .map_err(|err| format!("cannot prune snapshots: {err}"))?;
        } else {
            store.persist_scope(&store.root.clone())?;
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
        self.persist_scope(&candidate)?;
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

    fn persist_scope(&mut self, scope: &Scope) -> Result<(), String> {
        if !self.write_journal {
            return self.commit(&crate::inference::durable_state(scope)?);
        }
        self.health.check()?;
        if self.persisted
            && self.journal.is_none()
            && journal::is_database(&self.path).map_err(|e| e.to_string())?
        {
            // An offline probe takes a writer only once a candidate actually needs publishing.
            self.journal = Some(Journal::open(&self.path).map_err(|e| e.to_string())?);
        }
        let scope = crate::inference::durable_scope(scope)?;
        let parent = self.path.parent().expect("canonical state path");
        let dir = File::open(parent).map_err(|e| e.to_string())?;
        if let Some(journal) = &self.journal {
            let stamp = journal.committed_at().map_err(|e| e.to_string())?;
            snapshots::archive_at(&self.path, stamp)
                .map_err(|e| format!("archive previous state: {e}"))?;
        } else if self.persisted {
            snapshots::archive(&self.path).map_err(|e| format!("archive previous state: {e}"))?;
        }
        if let Some(journal) = &mut self.journal {
            journal.append(&scope).map_err(|err| {
                if err.is::<redb::CommitError>() {
                    self.health.0.set(true);
                    format!("journal durability uncertain; restart required: {err}")
                } else {
                    err.to_string()
                }
            })?;
        } else {
            // Build and sync the entire first revision under a private name before replacing a legacy primary.
            let temp = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            let mut journal = Journal::create(temp.path()).map_err(|e| e.to_string())?;
            journal.append(&scope).map_err(|e| e.to_string())?;
            if self.persisted {
                temp.as_file()
                    .set_permissions(
                        fs::metadata(&self.path)
                            .map_err(|e| e.to_string())?
                            .permissions(),
                    )
                    .map_err(|e| e.to_string())?;
            }
            temp.as_file().sync_all().map_err(|e| e.to_string())?;
            temp.persist(&self.path).map_err(|e| e.to_string())?;
            self.journal = Some(journal);
        }
        self.finish_commit(&dir)
    }

    fn finish_commit(&mut self, dir: &File) -> Result<(), String> {
        if let Err(err) = (self.sync_directory)(dir) {
            self.health.0.set(true);
            return Err(format!(
                "directory sync failed; durability uncertain, restart required: {err}"
            ));
        }
        self.persisted = true;
        // The root is already durable. Housekeeping failures must never be reported as a rollback.
        let pruned = match &self.journal {
            Some(journal) => journal
                .committed_at()
                .map_err(|e| io::Error::other(e.to_string()))
                .and_then(|stamp| {
                    snapshots::prune_committed(&self.path, chrono::Utc::now(), stamp)
                }),
            None => snapshots::prune(&self.path),
        };
        if let Err(err) = pruned {
            eprintln!(
                "{}: committed; snapshot pruning will retry: {err}",
                self.path.display()
            );
        }
        Ok(())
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
        self.finish_commit(&dir)?;
        self.last_checkpoint = Some(text.to_owned());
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
        if let Some(journal) = &self.journal {
            if journal.needs_checkpoint() {
                self.persist_scope(&self.root.clone())?;
                self.published.send_replace(self.root.clone());
            }
            return Ok(());
        }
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
    let (store, mut jobs) = Store::load(path, false).await?.driven();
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
