//! Per-directory writer mutex and in-memory broadcast registration.
//! One private manual-reset event per subscription; no files or polling.
//! The same writer mutex protects all mapping accesses and subscription admission.
use std::{ffi::c_void, io, marker::PhantomData, ptr, rc::Rc};

use std::{
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_RENAME_INFO,
        FileIdInfo, FileRenameInfoEx, GetFileInformationByHandleEx, SetFileInformationByHandle,
    },
    System::WindowsProgramming::{
        FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
    },
};

type Raw = *mut c_void;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;
const WAIT_TIMEOUT: u32 = 258;
const INFINITE: u32 = u32::MAX;
const SLOTS: usize = 128;
const SLOT_BYTES: usize = 16;
const MAPPING_BYTES: usize = SLOTS * SLOT_BYTES;
const EVENT_MODIFY_STATE: u32 = 2;
const FILE_MAP_WRITE: u32 = 2;
const PAGE_READWRITE: u32 = 4;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: Raw, initial_owner: i32, name: *const u16) -> Raw;
    fn ReleaseMutex(mutex: Raw) -> i32;
    fn CreateEventW(attributes: Raw, manual: i32, initial: i32, name: *const u16) -> Raw;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Raw;
    fn SetEvent(event: Raw) -> i32;
    fn ResetEvent(event: Raw) -> i32;
    fn WaitForSingleObject(handle: Raw, milliseconds: u32) -> u32;
    fn WaitForMultipleObjects(count: u32, handles: *const Raw, all: i32, milliseconds: u32) -> u32;
    fn CreateFileMappingW(
        file: Raw,
        attributes: Raw,
        protect: u32,
        high: u32,
        low: u32,
        name: *const u16,
    ) -> Raw;
    fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> Raw;
    fn MapViewOfFile(mapping: Raw, access: u32, high: u32, low: u32, bytes: usize) -> Raw;
    fn UnmapViewOfFile(address: *const c_void) -> i32;
    fn CloseHandle(handle: Raw) -> i32;
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(Some(0)).collect()
}
fn object_name(key: &str, suffix: &str) -> Vec<u16> {
    wide(&format!("Local\\shared-yaml.v2.{key}.{suffix}"))
}
// Writers must agree even in different Windows logon sessions. The event
// registry is session-local: Global file mappings require extra privileges.
fn writer_name(key: &str) -> Vec<u16> {
    wide(&format!("Global\\shared-yaml.v2.{key}.writer"))
}
fn last_error() -> io::Error {
    io::Error::last_os_error()
}

#[derive(Debug)]
struct Handle(Raw);
// Owned, non-inheritable kernel handles may be moved/shared across threads;
// the mutex owner guard itself must never move to another thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Handle {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() {
            Err(last_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(crate) struct MutexGuard {
    handle: Handle,
    _thread: PhantomData<Rc<()>>,
}
impl MutexGuard {
    pub(super) fn acquire(key: &str, nonblocking: bool) -> io::Result<Option<Self>> {
        Self::acquire_millis(key, if nonblocking { 0 } else { INFINITE })
    }
    fn acquire_millis(key: &str, millis: u32) -> io::Result<Option<Self>> {
        let name = writer_name(key);
        let handle = Handle::new(unsafe { CreateMutexW(ptr::null_mut(), 0, name.as_ptr()) })?;
        match unsafe { WaitForSingleObject(handle.0, millis) } {
            // Abandoned means ownership is granted, not that the last transaction committed.
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Self {
                handle,
                _thread: PhantomData,
            })),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(last_error()),
        }
    }
    pub(super) fn acquire_until_stop(key: &str, stop: &StopEvent) -> io::Result<Option<Self>> {
        Self::acquire_interruptible(key, stop, INFINITE)
    }
    fn acquire_interruptible(key: &str, stop: &StopEvent, millis: u32) -> io::Result<Option<Self>> {
        let name = writer_name(key);
        let handle = Handle::new(unsafe { CreateMutexW(ptr::null_mut(), 0, name.as_ptr()) })?;
        let handles = [stop.0.0, handle.0];
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis) } {
            0 | WAIT_TIMEOUT => Ok(None),
            1 | 0x81 => Ok(Some(Self {
                handle,
                _thread: PhantomData,
            })),
            _ => Err(last_error()),
        }
    }
}
impl Drop for MutexGuard {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.handle.0);
        }
    }
}

/// Mapping is page-file backed and lives only while a subscriber/publisher holds it.
struct Registry {
    view: Raw,
    _handle: Handle,
}
impl Registry {
    fn open(key: &str, create: bool) -> io::Result<Option<Self>> {
        let name = object_name(key, "subscribers");
        let raw = if create {
            unsafe {
                CreateFileMappingW(
                    (-1isize) as Raw,
                    ptr::null_mut(),
                    PAGE_READWRITE,
                    0,
                    MAPPING_BYTES as u32,
                    name.as_ptr(),
                )
            }
        } else {
            unsafe { OpenFileMappingW(FILE_MAP_WRITE, 0, name.as_ptr()) }
        };
        if raw.is_null() {
            let error = last_error();
            if !create && error.raw_os_error() == Some(2) {
                return Ok(None);
            }
            return Err(error);
        }
        let handle = Handle(raw);
        let view = unsafe { MapViewOfFile(handle.0, FILE_MAP_WRITE, 0, 0, MAPPING_BYTES) };
        if view.is_null() {
            return Err(last_error());
        }
        Ok(Some(Self {
            view,
            _handle: handle,
        }))
    }
    fn slot(&self, i: usize) -> [u8; SLOT_BYTES] {
        let mut id = [0; SLOT_BYTES];
        unsafe {
            ptr::copy_nonoverlapping(
                self.view.cast::<u8>().add(i * SLOT_BYTES),
                id.as_mut_ptr(),
                SLOT_BYTES,
            );
        }
        id
    }
    fn set_slot(&mut self, i: usize, id: [u8; SLOT_BYTES]) {
        unsafe {
            ptr::copy_nonoverlapping(
                id.as_ptr(),
                self.view.cast::<u8>().add(i * SLOT_BYTES),
                SLOT_BYTES,
            );
        }
    }
}
impl Drop for Registry {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

fn event_name(key: &str, id: [u8; SLOT_BYTES]) -> Vec<u16> {
    object_name(key, &format!("event-{:032x}", u128::from_le_bytes(id)))
}
fn open_subscriber(key: &str, id: [u8; SLOT_BYTES]) -> io::Result<Option<Handle>> {
    let name = event_name(key, id);
    let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if raw.is_null() {
        let error = last_error();
        if error.raw_os_error() == Some(2) {
            Ok(None)
        } else {
            Err(error)
        }
    } else {
        Ok(Some(Handle(raw)))
    }
}

/// Signal BEFORE rename while writer mutex is held. Receivers take the same
/// mutex before reading. This closes the crash-after-commit/before-signal gap.
/// Failed commits wake readers internally but never emit a committed event.
pub(super) fn signal_subscribers(key: &str) -> io::Result<()> {
    let Some(mut registry) = Registry::open(key, false)? else {
        return Ok(());
    };
    for i in 0..SLOTS {
        let id = registry.slot(i);
        if id == [0; SLOT_BYTES] {
            continue;
        }
        match open_subscriber(key, id)? {
            Some(event) => {
                if unsafe { SetEvent(event.0) } == 0 {
                    return Err(last_error());
                }
            }
            None => registry.set_slot(i, [0; SLOT_BYTES]),
        }
    }
    Ok(())
}

pub(super) struct Listener {
    event: Handle,
    _registry: Registry,
}
impl Listener {
    /// Caller holds writer mutex through registration and initial snapshot.
    pub(super) fn register(key: &str) -> io::Result<Self> {
        let mut registry = Registry::open(key, true)?
            .ok_or_else(|| io::Error::other("Missing YAML subscriber registry"))?;
        let mut available = None;
        for i in 0..SLOTS {
            let id = registry.slot(i);
            if id == [0; SLOT_BYTES] || open_subscriber(key, id)?.is_none() {
                registry.set_slot(i, [0; SLOT_BYTES]);
                available = Some(i);
                break;
            }
        }
        let i = available
            .ok_or_else(|| io::Error::other("YAML subscriber limit reached (128 per directory)"))?;
        let mut id = [0; SLOT_BYTES];
        getrandom::fill(&mut id).map_err(|e| io::Error::other(e.to_string()))?;
        if id == [0; SLOT_BYTES] {
            return Err(io::Error::other("Invalid random subscriber ID"));
        }
        let name = event_name(key, id);
        let event = Handle::new(unsafe { CreateEventW(ptr::null_mut(), 1, 0, name.as_ptr()) })?;
        if last_error().raw_os_error() == Some(183) {
            return Err(io::Error::other("Subscriber ID collision"));
        }
        registry.set_slot(i, id);
        Ok(Self {
            event,
            _registry: registry,
        })
    }
    pub(super) fn wait(&self, stop: &StopEvent) -> io::Result<bool> {
        let handles = [stop.0.0, self.event.0];
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } {
            WAIT_OBJECT_0 => Ok(false),
            1 => Ok(true),
            _ => Err(last_error()),
        }
    }
    // Reset after taking writer mutex; any commits before this snapshot are
    // covered by the snapshot, and future writers can signal after release.
    pub(super) fn reset(&self) -> io::Result<()> {
        if unsafe { ResetEvent(self.event.0) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }
}

#[derive(Debug)]
pub(crate) struct StopEvent(Handle);
impl StopEvent {
    pub(crate) fn new() -> io::Result<Self> {
        Handle::new(unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) }).map(Self)
    }
    pub(crate) fn stop(&self) {
        unsafe {
            SetEvent(self.0.0);
        }
    }
    pub(super) fn wait_timeout(&self, milliseconds: u32) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.0.0, milliseconds) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(last_error()),
        }
    }

    pub(crate) fn is_stopped(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.0, 0) == WAIT_OBJECT_0 }
    }
}

/// A directory already exists when a Reader is opened. NTFS supplies its
/// identity even when none of the target filenames exist yet.
pub(super) fn directory_key(path: &Path) -> io::Result<String> {
    use std::fmt::Write;

    let directory = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut identity = FILE_ID_INFO::default();
    // The handle refers to the directory, and identity is the buffer required
    // by FileIdInfo.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            directory.as_raw_handle(),
            FileIdInfo,
            ptr::from_mut(&mut identity).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_error());
    }
    let mut key = format!("{:016x}", identity.VolumeSerialNumber);
    for byte in identity.FileId.Identifier {
        write!(key, "{byte:02x}").expect("formatting into a String is infallible");
    }
    Ok(key)
}

pub(super) fn create_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .create_new(true)
        .open(path)
}

pub(super) fn replace_snapshot(source: &File, destination: &Path) -> io::Result<()> {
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
        (*info).Anonymous.Flags =
            FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS;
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
        return Err(last_error());
    }
    Ok(())
}
