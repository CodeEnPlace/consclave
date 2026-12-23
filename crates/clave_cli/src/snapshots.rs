//! Durable prior generations and calendar-based backup retention.

use chrono::{DateTime, Datelike, NaiveDateTime, Utc};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::tempdir_in;

const DATE_FORMAT: &str = "%Y%m%dT%H%M%S%.9fZ";
const WINDOWS: [i64; 6] = [60, 60, 24, 7, 5, 12];

fn directory(primary: &Path) -> PathBuf {
    primary.with_added_extension("snapshots")
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Use symlink_metadata so an unrelated directory cannot become a pruning target via a symlink.
fn exists(dir: &Path) -> io::Result<bool> {
    match dir.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::other(format!(
            "{} must be a snapshot directory",
            dir.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

struct Snapshot {
    time: DateTime<Utc>,
    generation: u64,
    path: PathBuf,
}

fn filename(time: DateTime<Utc>, generation: u64) -> String {
    format!(
        "snapshot-{}-{generation:020}.clave",
        time.format(DATE_FORMAT)
    )
}

impl Snapshot {
    fn from_path(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let (date, generation) = name
            .strip_prefix("snapshot-")?
            .strip_suffix(".clave")?
            .rsplit_once('-')?;
        let time = NaiveDateTime::parse_from_str(date, DATE_FORMAT)
            .ok()?
            .and_utc();
        let generation = generation.parse().ok()?;
        (name == filename(time, generation)).then_some(Self {
            time,
            generation,
            path,
        })
    }
}

fn snapshots(dir: &Path) -> io::Result<Vec<Snapshot>> {
    let mut files = Vec::new();
    if exists(dir)? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Some(snapshot) = Snapshot::from_path(entry.path())
            {
                files.push(snapshot);
            }
        }
    }
    // The generation advances even when the wall clock repeats or moves backwards.
    files.sort_unstable_by_key(|s| std::cmp::Reverse((s.generation, s.time)));
    Ok(files)
}

// r[impl server.recovery]
pub(crate) fn candidates(primary: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(snapshots(&directory(primary))?
        .into_iter()
        .map(|s| s.path)
        .collect())
}

fn same_bytes(path: &Path, other: &Path) -> io::Result<bool> {
    let mut left = File::open(path)?;
    let mut right = File::open(other)?;
    let mut remaining = left.metadata()?.len();
    if remaining != right.metadata()?.len() {
        return Ok(false);
    }
    let mut a = [0; 8192];
    let mut b = [0; 8192];
    while remaining > 0 {
        let n = remaining.min(a.len() as u64) as usize;
        left.read_exact(&mut a[..n])?;
        right.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
        remaining -= n as u64;
    }
    Ok(true)
}

// r[impl server.durability] r[impl server.retention]
pub(crate) fn archive(primary: &Path) -> io::Result<()> {
    archive_at(primary, primary.metadata()?.modified()?.into())
}

pub(crate) fn archive_at(primary: &Path, time: DateTime<Utc>) -> io::Result<()> {
    let dir = directory(primary);
    if !exists(&dir)? {
        fs::create_dir(&dir)?;
    }
    File::open(parent(&dir))?.sync_all()?;
    let files = snapshots(&dir)?;
    let generation = match files.first() {
        Some(s) if s.time == time && same_bytes(primary, &s.path)? => {
            return File::open(dir)?.sync_all();
        }
        Some(s) => s
            .generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("snapshot generations exhausted"))?,
        None => 1,
    };
    let staging = tempdir_in(&dir)?;
    let copy = staging.path().join("state");
    reflink_copy::reflink_or_copy(primary, &copy)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o600))?;
    }
    if crate::journal::is_database(&copy)? {
        crate::journal::seal_backup(&copy).map_err(|e| io::Error::other(e.to_string()))?;
    }
    File::open(&copy)?.sync_all()?;
    fs::hard_link(&copy, dir.join(filename(time, generation)))?;
    File::open(dir)?.sync_all()
}

fn buckets(time: DateTime<Utc>) -> [i64; 7] {
    let second = time.timestamp();
    let day = second.div_euclid(86400);
    let year = i64::from(time.year());
    // 1970-01-01 was Thursday, three days after the start of its UTC calendar week.
    [
        second,
        second.div_euclid(60),
        second.div_euclid(3600),
        day,
        (day + 3).div_euclid(7),
        year * 12 + i64::from(time.month0()),
        year,
    ]
}

pub(crate) fn prune(primary: &Path) -> io::Result<()> {
    prune_at(primary, Utc::now())
}

// r[impl server.retention]
fn prune_at(primary: &Path, now: DateTime<Utc>) -> io::Result<()> {
    prune_committed(primary, now, primary.metadata()?.modified()?.into())
}

pub(crate) fn prune_committed(
    primary: &Path,
    now: DateTime<Utc>,
    head: DateTime<Utc>,
) -> io::Result<()> {
    let dir = directory(primary);
    let files = snapshots(&dir)?;
    let current = buckets(now);
    let mut seen = HashSet::new();
    let mut claim = |time| {
        let mut keep = false;
        for (tier, bucket) in buckets(time).into_iter().enumerate() {
            let in_window = WINDOWS
                .get(tier)
                .is_none_or(|limit| (0..*limit).contains(&(current[tier] - bucket)));
            if in_window && seen.insert((tier, bucket)) {
                keep = true;
            }
        }
        keep
    };
    claim(head);
    let mut removed = false;
    for (index, file) in files.into_iter().enumerate() {
        // Keep one usable rollback even when the primary wins every tier occupied by its predecessor.
        if !claim(file.time) && index != 0 {
            fs::remove_file(file.path)?;
            removed = true;
        }
    }
    if removed {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn instant(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn primary(path: &Path, bytes: &[u8], stamp: DateTime<Utc>) {
        let mut f = File::create(path).unwrap();
        f.write_all(bytes).unwrap();
        f.set_modified(stamp.into()).unwrap();
    }

    // r[verify server.durability] r[verify server.recovery] r[verify server.retention]
    #[test]
    fn archive_retries_and_timestamp_collisions_preserve_commit_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.clave");
        let old = instant("2024-01-01T00:00:00Z");
        for bytes in [b"A", b"B", b"B"] {
            primary(&path, bytes, old);
            archive(&path).unwrap();
        }
        let found = candidates(&path).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(fs::read(&found[0]).unwrap(), b"B");
        assert_eq!(fs::read(&found[1]).unwrap(), b"A");
        let unrelated = directory(&path).join("notes.clave");
        fs::write(&unrelated, "leave me").unwrap();
        primary(&path, b"C", old);
        prune_at(&path, old).unwrap();
        assert_eq!(candidates(&path).unwrap(), vec![found[0].clone()]);
        assert_eq!(fs::read(&unrelated).unwrap(), b"leave me");
        assert_eq!(fs::read(&found[0]).unwrap(), b"B");
    }

    // r[verify server.recovery] r[verify server.retention]
    #[test]
    fn recovery_order_follows_commit_order_across_a_clock_adjustment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        for (data, time) in [
            (b"before", "2024-02-29T12:00:00Z"),
            (b"latest", "2024-02-28T11:00:00Z"),
        ] {
            primary(&path, data, instant(time));
            archive(&path).unwrap();
        }
        assert_eq!(fs::read(&candidates(&path).unwrap()[0]).unwrap(), b"latest");
        primary(&path, b"next", instant("2024-03-02T00:00:00Z"));
        prune(&path).unwrap();
        assert_eq!(fs::read(&candidates(&path).unwrap()[0]).unwrap(), b"latest");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_prune_through_directory_or_file_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let foreign = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let now = instant("2024-02-29T12:00:00Z");
        primary(&path, b"state", now);
        let impostor = foreign.path().join(filename(now, 1));
        fs::write(&impostor, "unrelated").unwrap();
        symlink(foreign.path(), directory(&path)).unwrap();
        assert!(prune_at(&path, now).is_err());
        fs::remove_file(directory(&path)).unwrap();
        fs::create_dir(directory(&path)).unwrap();
        symlink(&impostor, directory(&path).join(filename(now, 2))).unwrap();
        prune_at(&path, now).unwrap();
        assert!(candidates(&path).unwrap().is_empty());
        assert_eq!(fs::read(impostor).unwrap(), b"unrelated");
    }

    // r[verify server.retention]
    #[test]
    fn tier_boundaries_use_inclusive_current_utc_buckets() {
        let now = instant("2024-03-04T00:00:00Z"); // Monday, after a leap day.
        let current = buckets(now);
        for (tier, earliest, previous) in [
            (0, "2024-03-03T23:59:01Z", "2024-03-03T23:59:00Z"),
            (1, "2024-03-03T23:01:00Z", "2024-03-03T23:00:59Z"),
            (2, "2024-03-03T01:00:00Z", "2024-03-03T00:59:59Z"),
            (3, "2024-02-27T00:00:00Z", "2024-02-26T23:59:59Z"),
            (4, "2024-02-05T00:00:00Z", "2024-02-04T23:59:59Z"),
            (5, "2023-04-01T00:00:00Z", "2023-03-31T23:59:59Z"),
        ] {
            assert_eq!(
                current[tier] - buckets(instant(earliest))[tier],
                WINDOWS[tier] - 1
            );
            assert_eq!(
                current[tier] - buckets(instant(previous))[tier],
                WINDOWS[tier]
            );
        }
    }

    // r[verify server.retention]
    #[test]
    fn pruning_keeps_latest_in_each_populated_tier_without_duplicate_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let now = instant("2027-01-04T00:00:00Z");
        let dates = [
            "1999-02-01T00:00:00Z",
            "1999-12-31T23:59:59Z",
            "2024-01-01T00:00:00Z",
            "2024-12-31T23:59:59Z",
            "2026-02-01T00:00:00Z",
            "2026-02-03T00:00:00Z",
            "2026-12-07T13:00:00Z",
            "2026-12-08T13:00:00Z",
            "2027-01-03T23:59:57.100000000Z",
            "2027-01-03T23:59:57.200000000Z",
        ];
        for date in dates {
            primary(&path, date.as_bytes(), instant(date));
            archive(&path).unwrap();
        }
        primary(&path, b"now", now);
        prune_at(&path, now).unwrap();
        let saved: Vec<_> = candidates(&path)
            .unwrap()
            .into_iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect();
        assert_eq!(saved, [dates[9], dates[7], dates[5], dates[3], dates[1]]);
    }
}
