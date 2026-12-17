//! Native cancellation for Windows multi-object waits.
use std::{
    io,
    os::windows::io::{AsHandle, BorrowedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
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
