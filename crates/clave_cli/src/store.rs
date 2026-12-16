use crate::snapshots;
use clave_core::{PRELUDE, Scope, Value, eval, print};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

/// The lock spans the whole lifetime of this root, including every read and replacement of the primary inode.
pub struct Store {
    path: PathBuf,
    _lock: File,
    root: Scope,
    published: tokio::sync::watch::Sender<Scope>,
    persisted: bool,
    poisoned: bool,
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

fn tagged(reason: String) -> String {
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
        let host = crate::inference::host()?;
        let (root, persisted) = match fs::read_to_string(&path) {
            Ok(text) => {
                let root =
                    Scope::load_state(&host, &text).map_err(
                        |reason| match snapshots::candidates(&path) {
                            Ok(backups) => recovery(&host, &path, &reason, &backups),
                            Err(err) => format!("{reason}; cannot list backups: {err}"),
                        },
                    )?;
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
            path,
            _lock: lock,
            published: tokio::sync::watch::channel(root.clone()).0,
            root,
            persisted,
            poisoned: false,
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

    fn save(&mut self, candidate: Scope) -> Result<(), String> {
        self.commit(&candidate.write_state()?)?;
        self.published.send_replace(candidate.clone());
        self.root = candidate;
        Ok(())
    }

    // r[impl minds.scheduler]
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

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    // r[impl cli.commit] r[impl server.durability] r[impl server.retention]
    fn commit(&mut self, text: &str) -> Result<(), String> {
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
        if let Err(err) = dir.sync_all() {
            self.poisoned = true;
            return Err(format!(
                "primary replaced but directory sync failed; durability uncertain, restart required: {err}"
            ));
        }
        self.persisted = true;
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
    pub async fn eval(&mut self, source: &str) -> Result<String, String> {
        if self.poisoned {
            return Err(tagged(
                "state durability uncertain; restart required".into(),
            ));
        }
        let (candidate, result) = eval::run(self.root.clone(), source).await.map_err(tagged)?;
        if !self.persisted || !self.root.same_root(&candidate) {
            crate::inference::protect_tool_history(&self.root, &candidate).map_err(tagged)?;
            self.save(candidate).map_err(tagged)?;
        }
        Ok(print(&result))
    }
}

// r[impl cli.probe] r[impl cli.commit]
pub async fn probe(path: &Path, source: &str) -> Result<String, String> {
    Store::load(path).await?.eval(source).await
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
