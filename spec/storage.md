# Rust storage contract

## Document identity and values

- `open` resolves an existing parent directory and identifies a regular file by its directory entry. It creates the file on the first successful write. File links and reparse points are rejected. Use a local path with a stable Unicode name on a case-insensitive Windows filesystem. Hard-link aliases, case-sensitive directories, network shares and external renames are outside the supported scope.
- Keys in `&[&str]` are literal mapping keys. Dots have no special meaning. An empty path addresses the root. Read a sequence as a whole value. Transaction writes create missing mapping ancestors and reject existing non-mapping ancestors.
- `get` returns `None` for a missing node or document. A present YAML null can be read as `Some(Value::Null)` or deserialized into an appropriate nullable type. Use `set(&[], value)` to replace the root. Removing a mapping entry returns whether it existed.
- The Rust implementation uses `yaml_serde` to read and write UTF-8 YAML values. Commits reserialize the full document. Formatting, comments and anchor spelling may change. Invalid input returns an error and ordinary transactions leave the existing file intact.

## Transactions and recovery

- Writers acquire one named Windows mutex per document. The transaction reads the latest snapshot under that mutex, runs a synchronous callback and commits changed data when the callback succeeds. Returning an error discards the working copy. The library cannot undo side effects performed by the callback. Keep callbacks short and use the transaction object to read its working copy.
- `try_transaction` returns `Ok(None)` when the mutex is busy. Nested transactions on the same thread return an error. Reads through the Reader observe the committed file.
- The writer stages new contents in the same directory, syncs the staged file and atomically replaces the destination. It checks for an intervening external write before replacement. Editors and other non-participants can still race with a commit. Coordinate external edits by stopping writers first.
- A failed commit keeps the prior snapshot. The next transaction removes an abandoned stage with the writer mutex held. Names that begin with `.shared-yaml-` and end with `.pending` are reserved for staging. Atomic replacement governs file visibility. Power-loss durability has not been verified.

## Notifications

- A subscription registers and reads its initial snapshot under the writer mutex. Its dedicated thread invokes callbacks outside that mutex. Registration errors are returned through `Invalidated` after the subscription starts. A document supports up to 128 active subscriptions in one Windows session.
- Each commit generates a revision in a YAML comment. The writer signals subscribers before replacing the file and releases the mutex afterward. Subscribers acquire that mutex before reading and compare committed revisions and selected values. A failed replacement leaves the revision unchanged.
- Updates can coalesce. A listener observes snapshots and relevant value changes. External editors do not signal. Dropping a subscription requests shutdown, and a callback already in flight may finish.
