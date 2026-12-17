use crate::{Error, Result, document::read_bytes};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Condvar, Mutex},
    time::Duration,
};

#[derive(Debug, Default)]
pub struct Cancellation {
    stopped: Mutex<bool>,
    wake: Condvar,
}
impl Cancellation {
    pub fn new() -> io::Result<Self> {
        Ok(Self::default())
    }
    pub fn stop(&self) {
        *self.stopped.lock().unwrap() = true;
        self.wake.notify_all();
    }
    pub fn is_stopped(&self) -> bool {
        *self.stopped.lock().unwrap()
    }
    pub(super) fn wait_timeout(&self, ms: u32) -> io::Result<bool> {
        let (stopped, _) = self
            .wake
            .wait_timeout_while(
                self.stopped.lock().unwrap(),
                Duration::from_millis(ms.into()),
                |s| !*s,
            )
            .unwrap();
        Ok(*stopped)
    }
}

pub(super) fn open_snapshot(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

pub(super) fn publish(path: &Path, baseline: Option<&[u8]>, bytes: &[u8]) -> Result<()> {
    let mut stage = tempfile::Builder::new()
        .prefix(".shared-yaml-")
        .suffix(".pending")
        .tempfile_in(path.parent().unwrap())?;
    stage.write_all(bytes)?;
    stage.as_file().sync_all()?;
    let original = stage.as_file().metadata()?;
    let current = open_snapshot(stage.path())?.metadata()?;
    if (original.dev(), original.ino()) != (current.dev(), current.ino())
        || read_bytes(stage.path())?.as_deref() != Some(bytes)
    {
        stage.into_temp_path().keep().map_err(|e| e.error)?;
        return Err(Error::Conflict);
    }
    if read_bytes(path)?.as_deref() != baseline {
        return Err(Error::Conflict);
    }
    if baseline.is_some() {
        stage.persist(path).map_err(|e| e.error)?;
    } else {
        stage.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                Error::Conflict
            } else {
                Error::Io(e.error)
            }
        })?;
    }
    Ok(())
}
