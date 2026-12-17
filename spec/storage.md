# SharedYAML local storage protocol

## Scope

Use an existing, stable local directory controlled by one account. Use ordinary files and a single spelling for each path. Exclude links, reparse points, aliases, moving directories, network filesystems and cloud synchronization. Native interoperability tests cover local filesystems on Windows, Ubuntu Linux and macOS. Older 0.3.x clients use [a different lock](windows-protocol.md). Stop **all** old writers before upgrading or reverting a shared directory.

## Coordination

Every participating writer opens the same empty `.shared-yaml.lock` in the parent directory without truncation. Leave it in place, even after shutdown. Removing or replacing it can split the lock across different file objects. Reads need no lock. Writers in separate directories may proceed independently.

Rust uses standard File locks. C# uses LockFileEx at offset zero on Windows and flock on Unix. Only lock contention means busy. Other errors fail admission. Timed acquisition retries while contended and checks cancellation between attempts. The timeout applies to admission. It cannot interrupt an OS call or an active transaction. Editors are thread-bound. Nested transactions on the same thread are rejected.

## Data and publication

- UTF-8 YAML contains only application data. Paths are sequences of literal mapping keys. An empty path selects the root. Missing and YAML null are different. Use an appropriate nullable type or YAML value type.
- `set` and `rm` run one transaction each. A `tx` reads the latest snapshot after locking. Changes are published together only after the callback succeeds. A semantic no-op preserves all bytes. Serializing a changed value can rewrite formatting and comments.
- `read` returns unparsed UTF-8. `edit` retains bytes even for damaged files. Each `write` validates and immediately publishes exact text if changed. Further reads on that editor see the new baseline. Releasing an editor only releases its lock.
- Stage in the same directory, flush file data, compare baseline bytes and atomically publish. First creation must fail if the name was taken. Windows verifies file identities and denies concurrent in-place writes while reading. Unix uses exclusive temporary files and local rename or no-clobber publication. New Unix snapshots use owner-only access. Existing permissions and external metadata may change.
- Names matching `.shared-yaml-*.pending` are reserved. Windows recovers the fixed v4 stage under lock. Unix uses unique stages. A crash can leave an orphan there. Clean those only with writers stopped.
- External editors do not participate. A concurrent external rename or write may race the last check. Use trusted directories. Atomic visibility does not guarantee power-loss durability.

## Subscriptions

Rust uses notify and C# uses FileSystemWatcher. Register the parent directory before reading. Treat directory activity and overflow as prompts to sample again. Stable reads compare two snapshots 40 ms apart after settling. Multiple saves may coalesce. Value watches ignore formatting-only changes. C# can also observe the exact valid text.

Snapshot reports initial state or recovery with the same value. Changed compares with the last valid observation. Invalidated reports a sustained failure. Stopped reports a terminal watcher failure. Dropping or disposing a subscription requests shutdown. A callback may still be in flight.
