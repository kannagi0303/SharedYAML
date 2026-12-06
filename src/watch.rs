use crate::{
    Reader, Result, Value,
    document::read_snapshot,
    transaction::value_at,
    windows::{Listener, MutexGuard, StopEvent},
};
use std::{sync::Arc, thread};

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
    let Some(initial_guard) = MutexGuard::acquire_until_stop(&reader.key, stop)? else {
        return Ok(());
    };
    let listener = Listener::register(&reader.key)?;
    let initial = read_snapshot(&reader.path)?;
    let mut revision = initial.revision;
    let mut previous = value_at(initial.root.as_ref(), path).cloned();
    drop(initial_guard);
    if stop.is_stopped() {
        return Ok(());
    }
    callback(Change::Snapshot(previous.clone()));

    while listener.wait(stop)? {
        let Some(guard) = MutexGuard::acquire_until_stop(&reader.key, stop)? else {
            break;
        };
        listener.reset()?;
        let snapshot = read_snapshot(&reader.path);
        drop(guard);
        if stop.is_stopped() {
            break;
        }
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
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
