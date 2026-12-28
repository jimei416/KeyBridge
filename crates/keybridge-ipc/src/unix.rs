use std::{
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::PathBuf,
};
use tokio::net::{UnixListener, UnixStream};

pub type Client = UnixStream;

fn uid() -> u32 {
    // SAFETY: geteuid 无参数，不访问用户传入的指针。
    unsafe { libc::geteuid() }
}

fn socket(name: &str) -> io::Result<PathBuf> {
    let dir = PathBuf::from(format!("/tmp/keybridge-{}", uid()));
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir) {
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir.join(format!("{name}.sock")))
}

fn verify(stream: UnixStream) -> io::Result<UnixStream> {
    if stream.peer_cred()?.uid() != uid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}

pub async fn connect(name: &str) -> io::Result<Client> {
    verify(UnixStream::connect(socket(name)?).await?)
}

pub struct Listener {
    socket: PathBuf,
    listener: UnixListener,
    _lock: File,
}

impl Listener {
    pub fn bind(name: &str) -> io::Result<Self> {
        let socket = socket(name)?;
        // 只有获得独占锁后才清除崩溃遗留的 socket，避免删除仍在工作的端点。
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(socket.with_extension("lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)?;
        match fs::symlink_metadata(&socket) {
            Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid() => {
                fs::remove_file(&socket)?
            }
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            socket,
            listener,
            _lock: lock,
        })
    }

    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        verify(self.listener.accept().await?.0)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}
