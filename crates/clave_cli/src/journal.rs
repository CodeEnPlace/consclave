//! Immutable object records and revision roots. One redb transaction publishes the complete graph delta.
use clave_core::{Scope, Value, eval::RevisionEncoder, print, read};
use redb::{
    ConcurrencyMode, Database, Durability, ReadTransaction, ReadableDatabase, ReadableTable,
    TableDefinition,
};
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    fs::File,
    io::{self, Read},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const ROOTS: TableDefinition<u64, (u64, i64, &str)> = TableDefinition::new("clave.v1.roots");
const NODES: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("clave.v1.nodes");
const BLOCKS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("clave.v1.blocks");
const BLOCK: usize = 1024;

pub fn is_database(path: &Path) -> io::Result<bool> {
    let mut magic = [0; 9];
    match File::open(path)?.read_exact(&mut magic) {
        Ok(()) => Ok(magic == *b"redb\x1a\x0a\xa9\x0d\x0a"),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(err) => Err(err),
    }
}

pub struct Journal {
    db: Database,
    encoder: RevisionEncoder,
    watched: Vec<std::rc::Weak<clave_core::eval::Invocation>>,
    epoch_bytes: usize,
}

fn builder() -> redb::Builder {
    let mut builder = Database::builder();
    builder
        .set_concurrency_mode(ConcurrencyMode::SingleWriter)
        .set_cache_size(32 * 1024 * 1024);
    builder
}

impl Journal {
    pub fn create(path: &Path) -> Result<Self> {
        Ok(Self::new(builder().create(path)?))
    }

    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self::new(builder().open(path)?))
    }

    fn new(db: Database) -> Self {
        Self {
            db,
            encoder: RevisionEncoder::default(),
            watched: Vec::new(),
            epoch_bytes: 0,
        }
    }

    pub fn needs_checkpoint(&self) -> bool {
        self.watched
            .iter()
            .filter_map(|w| w.upgrade())
            .any(|job| job.terminal().is_some())
    }
    pub fn committed_at(&self) -> Result<chrono::DateTime<chrono::Utc>> {
        let tx = self.db.begin_read()?;
        let roots = tx.open_table(ROOTS)?;
        let (_, last) = roots.last()?.ok_or("empty Clave journal")?;
        chrono::DateTime::from_timestamp_millis(last.value().1)
            .ok_or_else(|| "invalid commit timestamp".into())
    }
    pub fn latest(&self, host: &Scope) -> Result<Scope> {
        restore(self.db.begin_read()?, None, host)
    }

    // r[impl server.revisions]
    pub fn append(&mut self, scope: &Scope) -> Result<()> {
        // A pending handle can change beneath the same parent pointer. Starting a fresh epoch
        // also drops observations of jobs removed by the candidate. Only commit updates watched.
        if !self.watched.is_empty() {
            self.encoder = RevisionEncoder::default();
        }
        let result = self.write(scope);
        // A fresh epoch is safe on retry even if discovery failed after assigning object IDs.
        if result.is_err() {
            self.encoder = RevisionEncoder::default();
        }
        result
    }
    fn write(&mut self, scope: &Scope) -> Result<()> {
        let mut tx = self.db.begin_write()?;
        tx.set_durability(Durability::Immediate)?;
        tx.set_quick_repair(true);
        let watched;
        let mut bytes = 0;
        {
            let mut roots = tx.open_table(ROOTS)?;
            let revision = match roots.last()? {
                Some((r, _)) => r.value().checked_add(1).ok_or("revision overflow")?,
                None => 0,
            };
            let delta = self.encoder.encode(revision.try_into()?, scope)?;
            let epoch = delta.epoch as u64;
            if epoch == revision {
                self.epoch_bytes = 0;
            }
            watched = delta.pending;
            let mut nodes = tx.open_table(NODES)?;
            let mut blocks = tx.open_table(BLOCKS)?;
            for (id, def) in delta.definitions {
                let body = print(&def);
                bytes += body.len();
                let mut record = Vec::new();
                if body.len() <= BLOCK {
                    record.push(0);
                    record.extend(body.bytes());
                } else {
                    record.push(1);
                    for part in body.as_bytes().chunks(BLOCK) {
                        let hash = blake3::hash(part);
                        let key = hash.as_bytes().as_slice();
                        record.extend(key);
                        if blocks.get(key)?.is_none() {
                            blocks.insert(key, part)?;
                        }
                    }
                }
                nodes.insert((epoch, id as u64), record.as_slice())?;
            }
            roots.insert(
                revision,
                (
                    epoch,
                    chrono::Utc::now().timestamp_millis(),
                    print(&delta.root).as_str(),
                ),
            )?;
        }
        tx.commit()?;
        self.watched = watched;
        self.epoch_bytes = self.epoch_bytes.saturating_add(bytes);
        if self.epoch_bytes >= 8 * 1024 * 1024 {
            self.encoder = RevisionEncoder::default();
        }
        Ok(())
    }
}
// A byte clone of a live writer carries its recovery flag. Close the independent copy cleanly
// before publishing it, so offline read-only exports never need to repair a backup.
pub fn seal_backup(path: &Path) -> Result<()> {
    builder().open(path)?.close()?;
    Ok(())
}

// A stopped writer can leave a valid committed head that redb must repair before a read-only
// open. Recover a disposable copy under Clave's shared path lock; keep exports side-effect free.
fn with_read<T>(
    path: &Path,
    locked: bool,
    read: impl FnOnce(ReadTransaction) -> Result<T>,
) -> Result<T> {
    match builder().open_read_only(path) {
        Ok(db) => read(db.begin_read()?),
        Err(redb::DatabaseError::RepairAborted) => {
            let path = path.canonicalize()?;
            let _guard = if locked {
                None
            } else {
                let file = crate::store::lock_file(&path)?;
                file.try_lock_shared()
                    .map_err(|e| format!("journal recovery needs the state lock: {e}"))?;
                Some(file)
            };
            let temp = tempfile::tempdir()?;
            let copy = temp.path().join("state");
            reflink_copy::reflink_or_copy(&path, &copy)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600))?;
            }
            let db = builder().open(copy)?;
            read(db.begin_read()?)
        }
        Err(e) => Err(e.into()),
    }
}

pub fn revisions(path: &Path, mut output: impl std::io::Write) -> Result<()> {
    with_read(path, false, |tx| {
        for row in tx.open_table(ROOTS)?.iter()? {
            let (id, root) = row?;
            let stamp = chrono::DateTime::from_timestamp_millis(root.value().1)
                .ok_or("invalid commit timestamp")?;
            writeln!(
                output,
                "{} {}",
                id.value(),
                stamp.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            )?;
        }
        Ok(())
    })
}

pub fn snapshot(path: &Path, revision: Option<u64>, host: &Scope) -> Result<Scope> {
    with_read(path, false, |tx| restore(tx, revision, host))
}

pub fn load_for_probe(path: &Path, host: &Scope) -> Result<Scope> {
    with_read(path, true, |tx| restore(tx, None, host))
}

// Only slots defined by the object format are expressions. Literal symbols named ref or quote
// can also occur in frame and argument lists and must never be interpreted as record tags.
fn visit_def(def: &mut Value, mut expr: impl FnMut(&mut Value) -> Result<()>) -> Result<()> {
    let Value::List(parts) = def else {
        return Err("invalid object".into());
    };
    let Some(Value::Symbol(tag)) = parts.front() else {
        return Err("missing object tag".into());
    };
    match tag.as_str() {
        "list" | "map" => {
            for v in parts.iter_mut().skip(1) {
                expr(v)?;
            }
        }
        "closure" if parts.len() == 5 => {
            expr(&mut parts[2])?;
            let Value::List(frames) = &mut parts[3] else {
                return Err("invalid frames".into());
            };
            for frame in frames.iter_mut() {
                let Value::List(fields) = frame else {
                    return Err("invalid frame".into());
                };
                for field in fields.iter_mut() {
                    expr(field)?;
                }
            }
            let Value::List(args) = &mut parts[4] else {
                return Err("invalid supplied arguments".into());
            };
            for arg in args.iter_mut() {
                expr(arg)?;
            }
        }
        "fault" | "gensym" => {}
        _ => return Err("unknown object format".into()),
    }
    Ok(())
}

fn restore(tx: ReadTransaction, revision: Option<u64>, host: &Scope) -> Result<Scope> {
    let roots = tx.open_table(ROOTS)?;
    let head = match revision {
        Some(r) => roots.get(r)?,
        None => roots.last()?.map(|(_, v)| v),
    }
    .ok_or("unknown Clave revision")?;
    let (epoch, _, root) = head.value();
    let mut root = read(root)?;
    let nodes = tx.open_table(NODES)?;
    let blocks = tx.open_table(BLOCKS)?;
    let mut queue = Vec::new();
    let mut ids = HashMap::new();
    fn relocate(v: &mut Value, queue: &mut Vec<u64>, ids: &mut HashMap<u64, usize>) -> Result<()> {
        let Value::List(xs) = v else { return Ok(()) };
        if xs.front() != Some(&Value::sym("ref")) {
            return Ok(());
        }
        let Some(Value::Number(n)) = xs.get(1) else {
            return Err("invalid reference".into());
        };
        if xs.len() != 2 || !(0.0..=9_007_199_254_740_991.).contains(&n.0) || n.0.fract() != 0. {
            return Err("invalid object id".into());
        }
        let id = n.0 as u64;
        let local = *ids.entry(id).or_insert_with(|| {
            queue.push(id);
            queue.len() - 1
        });
        xs.set(1, Value::num(local as f64));
        Ok(())
    }
    relocate(&mut root, &mut queue, &mut ids)?;
    let mut defs = vec![];
    let mut ranks = [BTreeMap::new(), BTreeMap::new()];
    while let Some(&id) = queue.get(defs.len()) {
        let entry = nodes.get((epoch, id))?.ok_or("missing revision object")?;
        let bytes = match entry.value().split_first() {
            Some((0, bytes)) => bytes.to_vec(),
            Some((1, hashes)) if !hashes.is_empty() && hashes.len() % 32 == 0 => {
                let mut data = Vec::new();
                for hash in hashes.as_chunks::<32>().0 {
                    let part = blocks
                        .get(hash.as_slice())?
                        .ok_or("missing revision block")?;
                    if blake3::hash(part.value()).as_bytes() != hash {
                        return Err("invalid revision block".into());
                    }
                    data.extend(part.value());
                }
                data
            }
            _ => return Err("invalid object encoding".into()),
        };
        let mut def = read(std::str::from_utf8(&bytes)?)?;
        if let Value::List(fields) = &def
            && let Some(Value::Symbol(tag)) = fields.front()
            && let Some(kind) = ["closure", "gensym"].iter().position(|t| *t == tag)
        {
            let Some(Value::String(key)) = fields.get(1) else {
                return Err("invalid identity".into());
            };
            if ranks[kind].insert(key.clone(), defs.len()).is_some() {
                return Err("duplicate identity".into());
            }
        }
        visit_def(&mut def, |v| relocate(v, &mut queue, &mut ids))?;
        defs.push(def);
    }
    for group in ranks {
        for (rank, i) in group.into_values().enumerate() {
            if let Value::List(fields) = &mut defs[i] {
                fields.set(1, Value::num(rank as f64));
            }
        }
    }
    Ok(Scope::from_revision(host, Value::list(defs), root)?)
}
