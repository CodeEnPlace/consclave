use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// r[impl blob.store]
#[derive(Clone)]
pub struct BlobStore(PathBuf);
// r[impl blob.store]
impl BlobStore {
    // r[impl blob.store]
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        Ok(Self(dir.into()))
    }
    // r[impl blob.store]
    pub(crate) fn stage(&self) -> io::Result<NamedTempFile> {
        NamedTempFile::new_in(&self.0)
    }
    // r[impl blob.store]
    fn path(&self, id: [u8; 8]) -> PathBuf {
        self.0.join(format!("{:016x}", u64::from_be_bytes(id)))
    }
    // r[impl blob.store]
    fn digest(file: &mut File) -> io::Result<blake3::Hash> {
        file.rewind()?;
        let mut hash = blake3::Hasher::new();
        hash.update_reader(&mut *file)?;
        file.rewind()?;
        Ok(hash.finalize())
    }
    // r[impl blob.store]
    pub(crate) fn verified(&self, id: [u8; 8]) -> io::Result<File> {
        let mut file = File::open(self.path(id))?;
        Self::check_id(Self::digest(&mut file)?, id)?;
        Ok(file)
    }
    // r[impl blob.store]
    fn check_id(digest: blake3::Hash, id: [u8; 8]) -> io::Result<()> {
        if digest.as_bytes()[..8] != id {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "corrupt blob"));
        }
        Ok(())
    }
    // r[impl blob.store]
    pub fn get(&self, id: [u8; 8]) -> io::Result<Vec<u8>> {
        self.get_with_limit(id, u64::MAX)
    }
    // r[impl wasm.call]
    pub(crate) fn get_with_limit(&self, id: [u8; 8], max_bytes: u64) -> io::Result<Vec<u8>> {
        let file = File::open(self.path(id))?;
        let mut data = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut data)?;
        if data.len() as u64 > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob exceeds size limit",
            ));
        }
        Self::check_id(blake3::hash(&data), id)?;
        Ok(data)
    }
    // r[impl blob.store]
    pub fn put(&self, bytes: &[u8]) -> io::Result<[u8; 8]> {
        let mut file = self.stage()?;
        file.write_all(bytes)?;
        self.install(file, None)
    }
    // r[impl blob.store]
    pub fn receive(&self, id: [u8; 8], bytes: &[u8]) -> io::Result<()> {
        let mut file = self.stage()?;
        file.write_all(bytes)?;
        self.install(file, Some(id)).map(|_| ())
    }
    // r[impl blob.store]
    pub(crate) fn install(
        &self,
        mut file: NamedTempFile,
        expected: Option<[u8; 8]>,
    ) -> io::Result<[u8; 8]> {
        let digest = Self::digest(file.as_file_mut())?;
        let id = digest.as_bytes()[..8].try_into().unwrap();
        if expected.is_some_and(|expected| expected != id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob hash mismatch",
            ));
        }
        file.as_file().sync_all()?;
        match file.persist_noclobber(self.path(id)) {
            Ok(_) => File::open(&self.0)?.sync_all()?,
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                let mut existing = File::open(self.path(id))?;
                if Self::digest(&mut existing)? != digest {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "blob ID collision",
                    ));
                }
            }
            Err(e) => return Err(e.error),
        }
        Ok(id)
    }
}

use crate::wire::{self, Frame, Op, message};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// r[impl blob.transfer]
pub(crate) async fn receive_upload(
    store: BlobStore,
    mut upload: RecvStream,
) -> Result<[u8; 8], String> {
    let file = store.stage().map_err(message)?;
    let mut dest = tokio::fs::File::from_std(file.reopen().map_err(message)?);
    tokio::io::copy(&mut upload, &mut dest)
        .await
        .map_err(message)?;
    dest.flush().await.map_err(message)?;
    tokio::task::spawn_blocking(move || store.install(file, None))
        .await
        .map_err(message)?
        .map_err(message)
}
// r[impl blob.transfer]
pub async fn upload(conn: &Connection, path: &Path) -> Result<[u8; 8], String> {
    if conn.alpn() != wire::BLOB_ALPN {
        return Err("blob upload requires the blob protocol".into());
    }
    let mut file = tokio::fs::File::open(path).await.map_err(message)?;
    let (mut tx, mut rx) = conn.open_bi().await.map_err(message)?;
    tx.write_all(&[Op::BlobPut as u8]).await.map_err(message)?;
    tokio::io::copy(&mut file, &mut tx).await.map_err(message)?;
    tx.finish().map_err(message)?;
    match wire::blob_frame(&mut rx).await? {
        Frame::Done(id) => id.try_into().map_err(|_| "expected 8-byte blob ID".into()),
        Frame::Sample(_) => Err("unexpected upload sample".into()),
    }
}
// r[impl blob.transfer]
pub(crate) async fn send(file: File, reply: &mut SendStream) -> Result<(), String> {
    let mut file = tokio::fs::File::from_std(file);
    let mut chunk = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut chunk).await.map_err(message)?;
        if n == 0 {
            return Ok(());
        }
        wire::blob_sample(reply, &chunk[..n]).await?;
    }
}

// r[impl blob.transfer]
pub(crate) async fn fetch(
    conn: &Connection,
    id: [u8; 8],
    dest: &NamedTempFile,
) -> Result<(), String> {
    let mut rx = wire::request(conn, Op::BlobGet, &id).await?;
    let mut file = tokio::fs::File::from_std(dest.reopen().map_err(message)?);
    let mut digest = blake3::Hasher::new();
    loop {
        let frame = wire::frame(&mut rx).await?;
        let done = matches!(frame, Frame::Done(_));
        let bytes = match frame {
            Frame::Sample(b) | Frame::Done(b) => b,
        };
        digest.update(&bytes);
        file.write_all(&bytes).await.map_err(message)?;
        if done {
            break;
        }
    }
    file.flush().await.map_err(message)?;
    if digest.finalize().as_bytes()[..8] != id {
        return Err("blob hash mismatch".into());
    }
    Ok(())
}
// r[impl blob.transfer]
pub async fn download(conn: &Connection, id: [u8; 8], path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = NamedTempFile::new_in(parent).map_err(message)?;
    fetch(conn, id, &file).await?;
    file.persist(path).map_err(message)?;
    Ok(())
}
