use directories::BaseDirs;
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use std::{
    fs::{self, File},
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// r[impl server.identity]
pub(super) fn key(state: &Path) -> io::Result<SecretKey> {
    let path = state.with_added_extension("key");
    match fs::read(&path) {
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
                if fs::metadata(&path)?.permissions().mode() & 0o077 != 0 {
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
            temp.persist_noclobber(&path)?;
            File::open(dir)?.sync_all()?;
            Ok(secret)
        }
        Err(err) => Err(err),
    }
}

fn hint_dir() -> io::Result<PathBuf> {
    let dirs = BaseDirs::new().ok_or_else(|| io::Error::other("no user cache directory"))?;
    Ok(dirs
        .runtime_dir()
        .unwrap_or(dirs.cache_dir())
        .join("clave")
        .join("endpoints"))
}

// Local route hints allow offline, same-host dialing without broadcasting the endpoint ID over the LAN.
// iroh still authenticates the remote endpoint before the client submits an expression.
pub(super) fn publish_local(endpoint: &Endpoint) -> io::Result<tempfile::TempPath> {
    let dir = hint_dir()?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&dir)?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "local hint directory must be private",
            ));
        }
    }
    let mut temp = NamedTempFile::new_in(&dir)?;
    for mut addr in endpoint.bound_sockets() {
        if addr.ip().is_unspecified() {
            addr.set_ip(if addr.is_ipv4() {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                IpAddr::V6(Ipv6Addr::LOCALHOST)
            });
        }
        if addr.ip().is_loopback() {
            writeln!(temp, "{addr}")?;
        }
    }
    let path = dir.join(endpoint.id().to_string());
    temp.persist(&path)?;
    tempfile::TempPath::try_from_path(path)
}

pub(super) fn address(id: EndpointId) -> EndpointAddr {
    let addr = EndpointAddr::new(id);
    let Ok(hint) = hint_dir().and_then(|d| fs::read_to_string(d.join(id.to_string()))) else {
        return addr;
    };
    hint.lines()
        .filter_map(|s| s.parse::<SocketAddr>().ok())
        .filter(|s| s.ip().is_loopback())
        .fold(addr, EndpointAddr::with_ip_addr)
}
