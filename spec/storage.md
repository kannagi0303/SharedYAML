# Rust storage contract

## Document identity and values

- `open` resolves an existing parent directory and addresses a regular file by its directory entry. It creates the file on the first successful write. File links and reparse points are rejected. The supported scope is a stable local NTFS directory on Windows, with participating processes using the same account and logon session. Hard-link aliases, case-sensitive directories, SMB, and external file or directory renames are outside this scope.
- Keys in `&[&str]` are literal mapping keys. Dots have no special meaning. An empty path addresses the root. Read a sequence as a whole value. Transaction writes create missing mapping ancestors and reject existing non-mapping ancestors.
- `get` returns `None` for a missing node or document. A present YAML null can be read as `Some(Value::Null)` or deserialized into an appropriate nullable type. Use `set(&[], value)` to replace the root. Removing a mapping entry returns whether it existed.
- The Rust implementation uses `yaml_serde` to read and write UTF-8 YAML values. Commits reserialize the full document. Formatting, comments and anchor spelling may change. Invalid input returns an error and ordinary transactions leave the existing file intact.

## Transactions and recovery

- Writers in the same directory share a mutex derived from its Windows file identity. This lets NTFS decide whether different filename spellings address the same document, even when both Readers open before creation. Writers in separate directories can proceed concurrently.
- A transaction reads the latest snapshot under the mutex, runs a synchronous callback and commits changed data when the callback succeeds. Returning an error discards the working copy. The library cannot undo side effects performed by the callback. Keep callbacks short and use the transaction object to read its working copy.
- `try_transaction` returns `Ok(None)` when the directory writer mutex is busy. Nested transactions on the same thread return an error. Reads through the Reader observe the committed file.
- The writer stages new contents in the same directory, syncs the staged file and atomically replaces the destination. It checks for an intervening external write before replacement. Editors and other non-participants can still race with a commit. Coordinate external edits by stopping writers first.
- A failed commit keeps the prior snapshot. The next transaction in the directory removes an abandoned stage with the writer mutex held. Until then, a stage left by a terminated process can remain in an unused directory. Names that begin with `.shared-yaml-` and end with `.pending` are reserved for staging.
- The replacement path has been exercised on Windows build 26200 x64 and local NTFS. Tests cover first creation, high-frequency concurrent reads, an open read handle that permits delete sharing, a denied replacement that preserves the prior bytes, and a notification received after the writing process exits. Microsoft documents the underlying rename information class starting with Windows 10 version 1607 and Windows Server 2016. The minimum version of the full crate, power-loss durability, and forced termination during the replacement call have not been verified. [Microsoft platform notes](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/d4bc551b-7aaf-4b4f-ba0e-3a75e7c528f0)

## Notifications

- A subscription registers and attempts its initial read under the directory mutex. Its dedicated thread invokes callbacks outside that mutex. There are up to 128 active subscriptions per directory in one Windows session.
- A writer signals the directory's subscribers before replacing the file and releases the mutex afterward. Subscribers acquire the mutex, reset their event and read their own document. They compare the committed revision and selected value. A successful write to a different document can wake a subscriber without producing a callback.
- Temporary Windows sharing and byte-range lock failures get up to four cancellable retries, with delays of 40, 120, 360 and 1,000 milliseconds. A successful retry delivers the current snapshot or change without waiting for another write. A final failure during initial registration or reading emits `Invalidated` and ends the worker. After the initial snapshot, a final snapshot read failure emits `Invalidated` and resumes waiting for a later commit. Callers can use `get` or resubscribe after the error clears. A terminal event wait failure also ends the worker.
- Updates can coalesce. External editors do not signal. Dropping a subscription requests shutdown, and a callback already in flight may finish.

## Integration with yt-dlp-gui-v2

Any future integration needs a v2-owned adapter to preserve its sparse settings codec, generated comments, unknown settings and GUI/Host merge. The root `Value` API can preserve data fields, while exact generated text requires an explicit codec boundary.

v2's tool publication needs its existing authorization scope through the final filesystem operation. Its background maintenance also waits on a document commit, resource release, process exit, cancellation and deadline together. Keep those resource decisions and the existing event wait in v2 until an integration verifies equivalent behavior.

v2's Cookie exports, host manifests, and music cache use raw atomic file replacement. Its startup maintenance also sweeps application-owned directories. These workflows can keep their current storage paths and cleanup policy. SharedYAML's `Reader` works with YAML documents.
