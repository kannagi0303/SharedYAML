use crate::{Cancellation, windows::file_identity};
use std::{
    fs::OpenOptions,
    io,
    marker::PhantomData,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle},
    },
    path::Path,
    ptr,
    rc::Rc,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS,
    System::Threading::{
        CreateMutexW, INFINITE, ReleaseMutex, WaitForMultipleObjects, WaitForSingleObject,
    },
};

pub(super) struct Writer {
    handle: HANDLE,
    _thread: PhantomData<Rc<()>>,
}

impl Writer {
    pub(super) fn acquire(directory: &Path, nonblocking: bool) -> io::Result<Option<Self>> {
        Self::acquire_with_wait(directory, if nonblocking { 0 } else { INFINITE }, None)
    }

    pub(super) fn acquire_until(
        directory: &Path,
        deadline: Instant,
        cancellation: &Cancellation,
    ) -> io::Result<Option<Self>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        let millis = remaining
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(INFINITE - 1));
        let guard = Self::acquire_with_wait(directory, millis as u32, Some(cancellation))?;
        Ok(guard.filter(|_| !cancellation.is_stopped() && Instant::now() < deadline))
    }

    fn acquire_with_wait(
        directory: &Path,
        timeout: u32,
        cancellation: Option<&Cancellation>,
    ) -> io::Result<Option<Self>> {
        let key = directory_key(directory)?;
        let name: Vec<_> = format!("Global\\shared-yaml.local.{key}.writer")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let (wait, index) = if let Some(cancellation) = cancellation {
            let handles = [cancellation.as_handle().as_raw_handle(), handle];
            (
                unsafe {
                    WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, timeout)
                },
                1,
            )
        } else {
            (unsafe { WaitForSingleObject(handle, timeout) }, 0)
        };
        if wait == WAIT_OBJECT_0 + index || wait == WAIT_ABANDONED + index {
            return Ok(Some(Self {
                handle,
                _thread: PhantomData,
            }));
        }
        let error = io::Error::last_os_error();
        unsafe {
            CloseHandle(handle);
        }
        if wait == WAIT_TIMEOUT || (cancellation.is_some() && wait == WAIT_OBJECT_0) {
            Ok(None)
        } else {
            Err(error)
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.handle);
            CloseHandle(self.handle);
        }
    }
}

/// The directory identity exists before any of its document entries do.
fn directory_key(path: &Path) -> io::Result<String> {
    use std::fmt::Write;
    let directory = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let (volume, identifier) = file_identity(&directory)?;
    let mut key = format!("{volume:016x}");
    for byte in identifier {
        write!(key, "{byte:02x}").expect("formatting into a String is infallible");
    }
    Ok(key)
}
