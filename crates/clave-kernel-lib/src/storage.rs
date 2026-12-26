use crate::{natives, snapshot, wire::message};
use clave_lang::{Object, Value};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

// r[impl server.session]
pub struct Storage {
    dir: PathBuf,
    _lock: File,
}
// r[impl server.session]
impl Storage {
    // r[impl server.retention]
    pub fn hour() -> io::Result<u64> {
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs()
            / 3600)
    }
    // r[impl server.recovery]
    // r[impl kernel.initial]
    pub fn open(dir: &Path) -> Result<(Self, Object), String> {
        fs::create_dir_all(dir).map_err(message)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("kernel.lock"))
            .map_err(message)?;
        lock.try_lock().map_err(message)?;
        let root = match fs::read_to_string(dir.join("state.clave")) {
            Ok(text) => {
                // r[impl kernel.list-upgrade]
                let mut saved = snapshot::load(&text)?;
                if matches!(saved.entries.get(&Value::sym("list")), Some(Value::Native(name, _)) if name == "list")
                {
                    for (key, native) in natives::initial().entries {
                        if matches!(&key, Value::Symbol(name) if matches!(name.as_str(), "string-lines" | "uneval" | "last" | "append" | "concat" | "fresh-id" | "now-ms" | "string-append" | "string-prefix?" | "symbol->string" | "type-of" | "clave/binding-names"))
                        {
                            saved.entries.entry(key).or_insert(native);
                        }
                    }
                }
                saved
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => natives::initial(),
            Err(e) => return Err(message(e)),
        };
        root.validate_admin_keys().map_err(message)?;
        Ok((
            Self {
                dir: dir.into(),
                _lock: lock,
            },
            root,
        ))
    }
    // r[impl server.durability]
    // r[impl server.retention]
    pub async fn write(&self, root: &Object) -> Result<(), String> {
        let text = snapshot::save(root)?;
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            let mut file = NamedTempFile::new_in(&dir)?;
            writeln!(file, "{text}")?;
            file.as_file().sync_all()?;
            file.persist(dir.join("state.clave"))?;
            let backups = dir.join("hourly");
            fs::create_dir_all(&backups)?;
            let hour = Self::hour()?;
            let backup = backups.join(format!("{hour}.clave"));
            if !backup.try_exists()? {
                let mut copy = NamedTempFile::new_in(&backups)?;
                copy.write_all(text.as_bytes())?;
                copy.write_all(b"\n")?;
                copy.as_file().sync_all()?;
                copy.persist_noclobber(backup)?;
                File::open(backups)?.sync_all()?;
            }
            File::open(dir)?.sync_all()
        })
        .await
        .map_err(message)?
        .map_err(message)
    }
}
