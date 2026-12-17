use crate::Cancellation;
use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    marker::PhantomData,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

// Closing the only handle releases the lock, including on early returns.
// The thread-local nested transaction check makes the guard thread-bound.
pub(super) struct Writer {
    file: File,
    _owner: PhantomData<Rc<()>>,
}

impl Writer {
    fn open(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        Ok(Self {
            file,
            _owner: PhantomData,
        })
    }

    fn attempt(&self) -> io::Result<bool> {
        match self.file.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    pub(super) fn acquire(path: &Path, immediate: bool) -> io::Result<Option<Self>> {
        let guard = Self::open(path)?;
        if immediate {
            if !guard.attempt()? {
                return Ok(None);
            }
        } else {
            guard.file.lock()?;
        }
        Ok(Some(guard))
    }

    pub(super) fn acquire_until(
        path: &Path,
        deadline: Instant,
        cancel: &Cancellation,
    ) -> io::Result<Option<Self>> {
        if cancel.is_stopped() || Instant::now() >= deadline {
            return Ok(None);
        }
        let guard = Self::open(path)?;
        while Instant::now() < deadline && !cancel.is_stopped() {
            if guard.attempt()? {
                return Ok((!cancel.is_stopped() && Instant::now() < deadline).then_some(guard));
            }
            let delay = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(15));
            if cancel.wait_timeout(delay.as_millis().max(1) as u32)? {
                break;
            }
        }
        Ok(None)
    }
}
