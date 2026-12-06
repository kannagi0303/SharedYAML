use crate::{
    Error, Reader, Result, Value,
    document::{Snapshot, read_snapshot},
    transaction::value_at,
    windows::{Listener, MutexGuard, StopEvent},
};
use std::{sync::Arc, thread};
use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};

/// Observations of a committed document or one of its mapping entries.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Snapshot(Option<Value>),
    Changed {
        previous: Option<Value>,
        current: Option<Value>,
    },
    Invalidated(String),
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
    /// Subscribe asynchronously. Callbacks run on a dedicated thread outside
    /// the mutex. The first callback reports the initial snapshot or its error.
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
                    && !worker_stop.is_stopped()
                {
                    callback(Change::Invalidated(error.to_string()));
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
    let Some(initial_guard) = MutexGuard::acquire_until_stop(&reader.directory_key, stop)? else {
        return Ok(());
    };
    let listener = Listener::register(&reader.directory_key)?;
    let initial = read_snapshot(&reader.path).map(Some);
    drop(initial_guard);
    let Some(initial) = read_with_retry(&reader, &listener, stop, initial)? else {
        return Ok(());
    };
    let mut revision = initial.revision;
    let mut previous = value_at(initial.root.as_ref(), path).cloned();
    if stop.is_stopped() {
        return Ok(());
    }
    callback(Change::Snapshot(previous.clone()));

    while listener.wait(stop)? {
        let snapshot = read_signalled_snapshot(&reader, &listener, stop);
        let snapshot = read_with_retry(&reader, &listener, stop, snapshot);
        if stop.is_stopped() {
            break;
        }
        let snapshot = match snapshot {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => break,
            Err(error) => {
                callback(Change::Invalidated(error.to_string()));
                continue;
            }
        };
        if snapshot.revision.is_none() || snapshot.revision == revision {
            continue;
        }
        revision = snapshot.revision;
        let current = value_at(snapshot.root.as_ref(), path).cloned();
        if previous != current {
            let old = std::mem::replace(&mut previous, current.clone());
            callback(Change::Changed {
                previous: old,
                current,
            });
        }
    }
    Ok(())
}

// Retry only short-lived Windows file sharing or byte-range lock errors.
// Waiting is interruptible and runs without a writer mutex.
fn read_with_retry(
    reader: &Reader,
    listener: &Listener,
    stop: &StopEvent,
    mut snapshot: Result<Option<Snapshot>>,
) -> Result<Option<Snapshot>> {
    for delay in [40, 120, 360, 1000] {
        let retryable = matches!(
            &snapshot,
            Err(Error::Io(error)) if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            )
        );
        if !retryable {
            break;
        }
        if stop.wait_timeout(delay)? {
            return Ok(None);
        }
        snapshot = read_signalled_snapshot(reader, listener, stop);
    }
    snapshot
}

fn read_signalled_snapshot(
    reader: &Reader,
    listener: &Listener,
    stop: &StopEvent,
) -> Result<Option<Snapshot>> {
    let Some(_guard) = MutexGuard::acquire_until_stop(&reader.directory_key, stop)? else {
        return Ok(None);
    };
    listener.reset()?;
    read_snapshot(&reader.path).map(Some)
}
