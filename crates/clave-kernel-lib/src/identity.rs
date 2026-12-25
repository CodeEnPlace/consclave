use iroh::SecretKey;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
use tempfile::NamedTempFile;

// r[impl server.identity]
pub fn key(path: &Path) -> io::Result<SecretKey> {
    match fs::read(path) {
        Ok(bytes) => {
            let bytes = bytes.try_into().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "expected a 32-byte identity key",
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "restrict identity key permissions with chmod 600 on {}",
                            path.display()
                        ),
                    ));
                }
            }
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let secret = SecretKey::generate();
            // A partial key would permanently change this endpoint's ID on restart.
            let mut temp = NamedTempFile::new_in(dir)?;
            temp.write_all(&secret.to_bytes())?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(path)?;
            File::open(dir)?.sync_all()?;
            Ok(secret)
        }
        Err(err) => Err(err),
    }
}
