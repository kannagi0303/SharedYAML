# Windows coordination protocol v3

> Historical reference for 0.3.x. See [storage](storage.md) for the current protocol. Never mix writers from these versions.

Rust and C# use the same writer mutex, file identity, stage name, and replacement rules.

- Open the resolved parent directory and read `FILE_ID_INFO` via `GetFileInformationByHandleEx`. The coordination key is the volume serial as 16 lowercase hexadecimal digits followed by the 16 file identifier bytes in returned order, each formatted as two lowercase hexadecimal digits.
- The writer mutex is `Global\shared-yaml.v3.{key}.writer` and uses the default Windows security descriptor. A successful or abandoned mutex wait grants admission, with the calling thread releasing the mutex. The supported deployment is one user and logon session.
- While holding the mutex, reclaim the reserved sibling `.shared-yaml-v3.pending` if it is a regular file. Create the stage exclusively, write standard UTF-8 YAML, and flush its data. The writing handle denies write and delete sharing. Record its file identity, close it, and reopen the stage with read and delete access while denying write sharing. Verify that the file identity and serialized bytes still match before using that handle to publish. Mark a failed stage for removal through a verified handle and leave an unexpected replacement untouched. The document contains YAML alone.
- Read the target with read and delete sharing, compare its bytes with the transaction baseline, and recheck whether the pathname still resolves to that file ID. Keep the protected read handle through the atomic replacement. Use `FileRenameInfoEx` with replace-existing and POSIX flags for an existing target. Use no replacement flag when the target was absent.
- Observe the nonrecursive parent directory with Windows' native change notification. A change is a hint to re-read the document, with no cross-language event layout, shared-memory registry, fixed subscriber slots, or in-file revision. An implementation may use equivalent native APIs if it arms before the initial read, handles coalescence or missing details by reading the current file, and converges after supported editor saves.
- Rust and C# value subscriptions compare the last valid selected value. C# also provides a text subscription for exact formatting changes. The implementations use different YAML libraries. Standard mappings, sequences and core scalars are the interoperability target. Integer values span signed 64-bit negatives and unsigned 64-bit nonnegative values. Custom tags and language-specific serialization remain library-dependent.

See the [storage contract](storage.md) for external writers, errors, and support boundaries.
