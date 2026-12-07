//! Native directory hints. A hint triggers a current-file read, regardless of
//! how many changes Windows coalesced or which spelling was used on disk.
use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsHandle, BorrowedHandle},
    },
    path::Path,
    ptr,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    },
    System::Threading::{
        CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    },
};

/// A Windows manual-reset event that can cancel a waiting writer.
#[derive(Debug)]
pub struct StopEvent(HANDLE);
// Safe to share the owned event handle. Its lifetime is managed by Arc and
// none of the event operations depends on the calling thread.
unsafe impl Send for StopEvent {}
unsafe impl Sync for StopEvent {}

impl StopEvent {
    /// Create an unsignalled event.
    pub fn new() -> io::Result<Self> {
        let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Signal the event. All current and future waits are cancelled.
    pub fn stop(&self) {
        unsafe {
            SetEvent(self.0);
        }
    }

    /// Check whether the event has been signalled.
    pub fn is_stopped(&self) -> bool {
        matches!(self.wait_timeout(0), Ok(true))
    }

    pub(super) fn wait_timeout(&self, millis: u32) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.0, millis) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl AsHandle for StopEvent {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        // The borrow is tied to this event, which owns the handle.
        unsafe { BorrowedHandle::borrow_raw(self.0) }
    }
}

impl Drop for StopEvent {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(super) struct DirectoryChanges(HANDLE);

impl DirectoryChanges {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mask = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_ATTRIBUTES;
        let handle = unsafe { FindFirstChangeNotificationW(name.as_ptr(), 0, mask) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Returns false on cancellation. A timeout leaves the native wait
    /// armed; a signalled change is re-armed before the next snapshot read.
    pub(super) fn wait(&self, stop: &StopEvent, retry: Option<u32>) -> io::Result<bool> {
        let handles = [stop.0, self.0];
        match unsafe {
            WaitForMultipleObjects(
                handles.len() as u32,
                handles.as_ptr(),
                0,
                retry.unwrap_or(INFINITE),
            )
        } {
            WAIT_OBJECT_0 => Ok(false),
            1 => {
                if unsafe { FindNextChangeNotification(self.0) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(true)
            }
            WAIT_TIMEOUT => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for DirectoryChanges {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}
