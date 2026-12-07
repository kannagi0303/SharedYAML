use crate::{
    Error, Reader, Result, Value,
    document::{parse_snapshot, read_bytes},
    transaction::value_at,
    windows_notify::{DirectoryChanges, StopEvent},
};
use std::{io, sync::Arc, thread};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DELETE_PENDING, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
};

const SETTLE_MS: u32 = 40;
const RETRY_MS: [u32; 4] = [80, 240, 800, 2_000];

/// Observations of the current valid YAML or one of its mapping entries.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The first valid value, or confirmation that a previously invalidated
    /// value is readable again and has the same contents.
    Snapshot(Option<Value>),
    Changed {
        previous: Option<Value>,
        current: Option<Value>,
    },
    /// A read or parse failure. The worker keeps observing the document.
    Invalidated(String),
    /// Windows could not start or maintain the directory notification.
    Stopped(String),
}

/// Drop requests shutdown. A callback may still be in flight.
pub struct Subscription {
    stop: Arc<StopEvent>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl Reader {
    /// Subscribe asynchronously. Callbacks run on a dedicated thread.
    pub fn watch(
        &self,
        path: &[&str],
        mut callback: impl FnMut(Change) + Send + 'static,
    ) -> Result<Subscription> {
        let stop = Arc::new(StopEvent::new()?);
        let worker_stop = Arc::clone(&stop);
        let reader = self.clone();
        let path: Vec<String> = path.iter().map(|key| (*key).to_owned()).collect();
        thread::Builder::new()
            .name("shared-yaml-watch".into())
            .spawn(move || {
                if let Err(error) = observe(reader, &path, &worker_stop, &mut callback)
                    && !worker_stop.wait_timeout(0).unwrap_or(false)
                {
                    callback(Change::Stopped(error.to_string()));
                }
            })?;
        Ok(Subscription { stop })
    }
}

fn observe(
    reader: Reader,
    path: &[String],
    stop: &StopEvent,
    callback: &mut impl FnMut(Change),
) -> Result<()> {
    // The filesystem starts recording changes before the first read.
    let directory = reader.path.parent().expect("Reader has a canonical parent");
    let changes = DirectoryChanges::open(directory)?;
    let mut previous: Option<Option<Value>> = None;
    let mut invalidated = false;
    let mut consecutive_retries = 0;

    loop {
        let snapshot = stable_snapshot(&reader, stop);
        if stop.wait_timeout(0)? {
            return Ok(());
        }
        let retry = match snapshot {
            Ok(Some(snapshot)) => {
                let current = value_at(snapshot.as_ref(), path).cloned();
                match &previous {
                    Some(old) if old != &current => callback(Change::Changed {
                        previous: old.clone(),
                        current: current.clone(),
                    }),
                    None => callback(Change::Snapshot(current.clone())),
                    Some(_) if invalidated => callback(Change::Snapshot(current.clone())),
                    Some(_) => {}
                }
                previous = Some(current);
                invalidated = false;
                consecutive_retries = 0;
                None
            }
            Ok(None) => return Ok(()),
            Err(error) => {
                let retry = if retryable(&error) {
                    let delay = RETRY_MS[consecutive_retries];
                    consecutive_retries = (consecutive_retries + 1).min(RETRY_MS.len() - 1);
                    Some(delay)
                } else {
                    consecutive_retries = 0;
                    None
                };
                let changing =
                    matches!(&error, Error::Io(io) if io.kind() == io::ErrorKind::WouldBlock);
                if !changing
                    && !invalidated
                    && (retry.is_none() || consecutive_retries == RETRY_MS.len() - 1)
                {
                    callback(Change::Invalidated(error.to_string()));
                    invalidated = true;
                }
                retry
            }
        };
        if !changes.wait(stop, retry)? {
            return Ok(());
        }
    }
}

fn retryable(error: &Error) -> bool {
    matches!(
        error,
        Error::Io(error) if error.kind() == io::ErrorKind::WouldBlock
            || matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_DELETE_PENDING | ERROR_LOCK_VIOLATION | ERROR_SHARING_VIOLATION)
            )
    )
}

fn stable_snapshot(reader: &Reader, stop: &StopEvent) -> Result<Option<Option<Value>>> {
    if stop.wait_timeout(SETTLE_MS)? {
        return Ok(None);
    }
    let first = read_bytes(&reader.path)?;
    if stop.wait_timeout(SETTLE_MS)? {
        return Ok(None);
    }
    let second = read_bytes(&reader.path)?;
    if first != second {
        return Err(io::Error::new(io::ErrorKind::WouldBlock, "YAML is still changing").into());
    }
    parse_snapshot(second.as_deref()).map(Some)
}
