# Windows notification and recovery study

The baseline was SharedYAML 0.2.0 at `2dfba2e`. The candidate was verified on Windows x64 build 26200 and local NTFS using standalone Rust processes and temporary directories.

## Notification architecture

| Candidate | Findings |
| --- | --- |
| Existing named-event broadcast | Low API-commit latency. The writer had to open and signal subscription events before replacement. External saves bypassed that path. The session-local shared registry imposed a 128-slot limit and required dead-slot reuse. |
| Named events plus native notifications | Can preserve a fast path for cooperating commits. External saves still need settling, reading, error recovery, and semantic comparison. Duplicate hints can be deduplicated by comparing selected values. Keeps two notification lifecycles and the shared registry. |
| Native directory hints with file-based reconciliation | Covers internal and external file operations and decouples delivery from whether the writer reaches another instruction after rename. Arms before the first read and rearms before reconciliation. Each hint samples the current file. The chosen API coalesces without a per-record buffer to manage. The settlement window adds latency and changes to siblings can still cause extra reads. |

`FindFirstChangeNotificationW` supplies a waitable directory hint and `FindNextChangeNotification` rearms it. Windows records intervening changes between arms. This is sufficient when every hint means reconcile the current file and individual operation details are dispensable. `ReadDirectoryChangesW` can identify which file changed and is a candidate if directory churn warrants filtering. It requires processing asynchronous completion and handling zero bytes or `ERROR_NOTIFY_ENUM_DIR` by rereading affected documents. The current implementation does not use that record buffer. [Windows directory notifications](https://learn.microsoft.com/en-us/windows/win32/fileio/obtaining-directory-change-notifications) · [Rearm behavior](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findnextchangenotification) · [Record buffer overflow](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)

The revision comment and registry were removed. External saves that kept an existing revision comment and later removed it both produced the expected selected values. Raw bytes are useful to detect a drifting snapshot and a changed transaction baseline. A file hash would also require reading the bytes first and would not distinguish semantic changes from formatting. Comparing the parsed selected value filters formatting, same-document changes outside the selected key, and unrelated directory hints.

## Regression review

| Item | Result |
| --- | --- |
| R08-A · Writer gate | Keep the directory ID and mutex. Readers opened before creating a Greek-case alias agreed through 150 transactions and subsequent reopens. The prior review also verified ASCII aliases and different-directory admission. An inaccessible document returned a sharing error and a healthy sibling committed. Four concurrent threads made 30 writes each to distinct files. Three same-directory runs took 733–818 ms, and separate-directory runs took 384–399 ms. This is the contention cost of one gate under sustained load. |
| R08-B · Broadcast | Replace named broadcasts with native directory hints. An unrelated YAML commit and a formatting-only save did not cause a data callback. A 140-subscriber run registered in 124 ms, delivered an update in 109 ms, and released listeners in 5 ms. One thread and two Windows handles per subscription remain. Large documents, hot directories, and repeated parsing by many subscriptions are workloads for further measurement. |
| R08-C · Stage and protocol | Keep a mutex-protected sibling stage per directory. A child killed while holding the actual writer mutex over a controlled partial stage left the prior snapshot intact. The next sibling transaction removed the orphan. A child that exited immediately after a successful commit still triggered a notification. Closing the stage write handle before rename lets new readers open the published snapshot. See the targeted follow-up below for protection across that handoff. The Windows identity, mutex and stage rules are documented for future native implementations. |
| R09-A and R09-B · External saves | Verified create, direct write with an unchanged revision comment, revision removal, formatting-only editing, temporary-file replacement, delete and recreate, semantic filtering, and convergence after 7,200 unrelated create/delete events queued while the callback was paused. The latter validates coalesced reconciliation, as the chosen API exposes hints instead of a record buffer. |
| R09-C · Recovery | A truncated document kept open by the writer was not exported as a valid intermediate snapshot. A persistent sharing conflict emitted `Invalidated` and recovered with no later write. Invalid YAML kept the last valid value and recovered after correction, including on first subscription. Cancellation worked while idle and while retrying. A missing directory at notification startup emitted `Stopped`. |
| R09-D · Competing editors | Read and delete sharing without write sharing excludes an active in-place writer during a protected read. Initial creation fails instead of overwriting an external file that appeared late. A rename during a transaction was surfaced as `Conflict`. A native primitive experiment showed that a rename-based editor can still replace the pathname after the identity check despite an open old-file handle. The old handle stays valid while the pathname resolves to the new file. Disallowing delete sharing would also block the library's required atomic replacement. A later save of stale editor text is observable and can still overwrite newer data. [Windows sharing modes](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) · [POSIX replacement semantics](https://learn.microsoft.com/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information) |
| R09-E · Metadata | Standard YAML is the only data source. The native hint plus current-snapshot comparison takes over the crash-after-commit, startup race, and duplicate suppression roles of the previous revision and registry. Existing revision comments are ordinary YAML comments. New commits do not require them. |

## Single-machine comparison

The same external debug program measured 32 subscriptions per implementation. The idle interval was 750 ms. Notification latency was measured over twelve small commits with one listener, from immediately before the transaction call to receipt of the callback.

| Measurement | 0.2.0 | Native candidate |
| --- | ---: | ---: |
| Additional process handles for 32 subscriptions | 96 | 64 |
| Additional handles after cancellation | 0 | 0 |
| Measured process CPU during idle | 0 ms | 0 ms |
| End-to-end notification latency median / max | 19.7 / 21.4 ms | 95.2 / 96.2 ms |
| One commit delivered to all 32 | 30 ms | 119 ms |

The deliberate settling interval trades immediate notification for fewer observations of incomplete editor saves. Both candidates still use one worker per subscription. A bounded set of typical editor saves does not justify adding a shared dispatcher or filtered asynchronous I/O at this stage.

## Test boundaries

Three existing multiprocess regression runs each completed 120 transactions with four writers and a continuous reader. They also exercised rollback, a semantic no-op, denied replacement, malformed YAML preservation, missing versus null, stage recovery, and writer exit. Additional tests used controlled external write and replacement patterns. An interactive editor save was attempted through Windows Computer Use, but the desktop input API returned `GetCursorPos` access denied. No GUI editor result is claimed.

Older Windows releases, other file systems, network storage, cross-language round trips, a forced exit inside the kernel replacement call, and power-loss durability were outside the validation environment.

## R10 · Stage handoff

On Windows 26200 and NTFS, a temporary-file probe confirmed that Rust's default shares let another handle obtain write or delete access. Restricting shares during writes prevented both, and a read/delete publication handle prevented concurrent writes while allowing compatible readers. The handoff now verifies the file identity and exact serialized bytes. Cleanup marks the verified file for removal by handle. The reserved name still belongs to the writer protocol and the next transaction can reclaim an ordinary abandoned stage. [Rust OpenOptionsExt](https://doc.rust-lang.org/std/os/windows/fs/trait.OpenOptionsExt.html) · [Windows file disposition](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_disposition_info)
