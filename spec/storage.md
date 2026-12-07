# Rust storage contract

## Documents and values

- `open` resolves an existing parent directory. The first successful write creates a missing file. A document is a regular file. File links and reparse points are rejected. The supported scope is a stable local NTFS directory on Windows with participating processes using the same account and logon session. Hard-link aliases, case-sensitive directories, SMB, and moving the watched parent directory are outside this scope.
- Keys in `&[&str]` are literal mapping keys. An empty path addresses the root. Read a sequence as a whole value. Transaction writes create missing mapping ancestors and reject existing non-mapping ancestors.
- `get` returns `None` for a missing node or document. A present YAML null can be read as `Some(Value::Null)` or deserialized into an appropriate nullable type. `set(&[], value)` replaces the root. Removing a mapping entry returns whether it existed.
- Commits serialize standard UTF-8 YAML using `yaml_serde`. Formatting, comments, and anchor spelling may change on a semantic write. A no-op transaction keeps the prior bytes. Invalid YAML is returned as an error. Its contents stay available for manual correction.

## Transactions and external writers

- Writers in the same directory share a Windows mutex based on the directory's file identity. Different directories can proceed concurrently. `try_transaction` returns `Ok(None)` if the directory mutex is busy. Nested transactions on the same thread return an error.
- A transaction reads the latest snapshot under the mutex, runs the callback, and commits changed data when it succeeds. Returning an error discards the working copy. Callback side effects are the caller's responsibility.
- Snapshot reads temporarily deny in-place write sharing. A holding editor's compatible read handle can coexist with an atomic commit. If an editor has an active write handle, a transaction can return a sharing error before reading a partial save. Editors may briefly receive a sharing error while a protected read or final commit is in progress.
- A commit syncs its sibling stage, rechecks the target bytes, and verifies that the pathname still resolves to the same file as the final read. The final read handle denies in-place writes through replacement. First creation uses no-clobber rename. A detected intervening change returns `Error::Conflict`. A sharing or other filesystem failure returns its underlying error.
- Rename-based editors can still replace a pathname between the last check and the library's rename. An editor can also save previously loaded text after a SharedYAML transaction. Cross-process transaction isolation applies to participating writers. External operations converge to the latest readable YAML and may overwrite another writer's changes.
- A failed replacement preserves the prior snapshot. The next transaction in the directory reclaims an abandoned regular stage under the writer mutex. Names beginning with `.shared-yaml-` and ending in `.pending` are reserved. Replacement visibility was checked on Windows x64 build 26200 and local NTFS. Power-loss durability, the minimum supported Windows release, and termination inside the OS rename call were not verified.

## Text transactions

- `read_text` reads the current UTF-8 snapshot without parsing it. `lock_text`, `try_lock_text`, and `lock_text_until` use the same directory writer mutex as Value transactions. The deadline and cancellation event bound mutex admission. Snapshot I/O follows successful admission.
- `TextTransaction::bytes` can inspect an invalid UTF-8 or YAML snapshot. `text` requires UTF-8. `replace` validates new YAML and commits its exact text, including comments and line endings. Only an explicit replacement can replace an invalid snapshot. Snapshot I/O errors prevent admission and are never treated as corrupt content.
- A byte-identical replacement does no write. Other replacements check the captured byte baseline and use the same synced sibling stage and atomic publication as Value transactions. After a successful replacement, its bytes become the baseline for any further replacement on that guard.

## Subscriptions and recovery

- Windows signals directory changes for creates, deletes, renames, size, last-write time, or attributes. The worker subscribes before the initial read and rearms when signalled before sampling the file. Different files can wake the same directory's subscriptions. Callbacks compare the selected YAML value, so coalesced or duplicate hints, comments, and formatting-only saves cause no data callbacks if the data stays the same.
- The worker checks two snapshots 40 ms apart after a 40 ms settling delay. A brief missing file can coalesce with recreation. A sustained deletion produces a missing value. A writer that closes and reopens its file for separate fragments can leave an intermediate valid state long enough to be observed. A stable pair is a best-effort safeguard for editors.
- `Snapshot` reports the first valid observation, or recovery of the same selected value. `Changed` compares against the last valid observation. A sustained read or parse issue emits `Invalidated` once until recovery, and retains the last valid observation.
- Changing bytes and sharing-related I/O errors are retried with cancellable backoff of 80, 240, 800, and then at most once per 2,000 ms between native hints. The worker holds neither the writer mutex nor the file handle while waiting to retry. Initial failures can recover without resubscribing. Invalid YAML waits for another filesystem hint. `Stopped` reports that the worker could not start or maintain the native notification. Idle subscriptions wait for a Windows event.
- Each subscription owns a worker and two Windows handles. Dropping it requests shutdown, and a callback already in flight may finish. Keep callbacks short. Intermediate commits can coalesce, so use the file as the source of truth. See the [notification study](windows-notification-study.md) for measurements and tested scenarios.

## Integration with yt-dlp-gui-v2

v2 can keep its sparse settings codec, generated comments, unknown fields, and GUI/Host merge by using text transactions. The application supplies the encoded YAML and retains ownership of its schema and merge rules.

v2's tool publication requires its authorization scope through the final filesystem operation. Its background maintenance waits on a document commit, resource release, process exit, cancellation, and deadline together. Any future integration needs equivalent event-driven behavior.

v2's Cookie exports, host manifests, and music cache use raw atomic replacement and application-owned startup cleanup. Those workflows have their own storage lifecycle.
