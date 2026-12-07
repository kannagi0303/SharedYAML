//! Windows writer admission, snapshot handles, and same-volume replacement.
use std::{
    fs::{File, OpenOptions},
    io,
    marker::PhantomData,
    os::windows::{
        ffi::OsStrExt,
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
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_RENAME_INFO, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FileDispositionInfo, FileIdInfo, FileRenameInfoEx,
        GetFileInformationByHandleEx, SetFileInformationByHandle,
    },
    System::{
        Threading::{
            CreateMutexW, INFINITE, ReleaseMutex, WaitForMultipleObjects, WaitForSingleObject,
        },
        WindowsProgramming::{
            FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
        },
    },
};

use crate::Cancellation;

pub(super) struct MutexGuard {
    handle: HANDLE,
    _thread: PhantomData<Rc<()>>,
}

impl MutexGuard {
    pub(super) fn acquire(key: &str, nonblocking: bool) -> io::Result<Option<Self>> {
        Self::acquire_with_wait(key, if nonblocking { 0 } else { INFINITE }, None)
    }

    pub(super) fn acquire_until(
        key: &str,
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
        Self::acquire_with_wait(key, millis as u32, Some(cancellation))
    }

    fn acquire_with_wait(
        key: &str,
        timeout: u32,
        cancellation: Option<&Cancellation>,
    ) -> io::Result<Option<Self>> {
        let name: Vec<_> = format!("Global\\shared-yaml.v3.{key}.writer")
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

impl Drop for MutexGuard {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.handle);
            CloseHandle(self.handle);
        }
    }
}

/// The directory identity exists before any of its document entries do.
pub(super) fn directory_key(path: &Path) -> io::Result<String> {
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

pub(super) fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut identity = FILE_ID_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            ptr::from_mut(&mut identity).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((identity.VolumeSerialNumber, identity.FileId.Identifier))
}

/// Exclude active in-place writers while reading. Delete sharing lets a
/// compatible atomic replacement proceed while a reader holds the old data.
pub(super) fn open_snapshot(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn create_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(FILE_SHARE_READ)
        .create_new(true)
        .open(path)
}

/// The writer must be closed before publication so snapshot readers can open
/// the renamed document. This handle denies writes and allows read/delete sharing.
pub(super) fn stage_for_rename(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Mark only the file represented by this handle for removal on close.
pub(super) fn discard_stage(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let removed = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if removed == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn replace_snapshot(source: &File, destination: &Path, exists: bool) -> io::Result<()> {
    let name: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let name_bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>()
        .max(std::mem::offset_of!(FILE_RENAME_INFO, FileName) + name_bytes + size_of::<u16>());
    let size_bytes = u32::try_from(size).map_err(io::Error::other)?;
    // A zeroed, pointer-aligned buffer holds the header and the full UTF-16
    // filename, including the terminator beyond the byte count in the header.
    let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let replaced = unsafe {
        if exists {
            (*info).Anonymous.Flags =
                FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS;
        }
        (*info).FileNameLength = name_bytes as u32;
        let filename = ptr::addr_of_mut!((*info).FileName).cast::<u16>();
        ptr::copy_nonoverlapping(name.as_ptr(), filename, name.len());
        SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfoEx,
            info.cast(),
            size_bytes,
        )
    };
    if replaced == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
