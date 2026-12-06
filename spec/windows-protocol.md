# Windows coordination protocol v3

This describes the current Rust implementation. Storage formats and coordination rules may change between development builds. Define compatibility guarantees when preparing the first public release.

- Open the resolved parent directory and read `FILE_ID_INFO` via `GetFileInformationByHandleEx`. The coordination key is the volume serial as 16 lowercase hexadecimal digits followed by the 16 file identifier bytes in returned order, each formatted as two lowercase hexadecimal digits.
- The writer mutex is `Global\shared-yaml.v3.{key}.writer` and uses the default Windows security descriptor. A successful or abandoned mutex wait grants admission, with the calling thread releasing the mutex. The supported deployment is one user and logon session.
- While holding the mutex, reclaim the reserved sibling `.shared-yaml-v3.pending` if it is a regular file. Create the stage exclusively, write standard UTF-8 YAML, and flush its data. Open a separate delete-access handle for the stage and close the write handle before publication. The document contains YAML alone.
- Read the target with read and delete sharing, compare its bytes with the transaction baseline, and recheck whether the pathname still resolves to that file ID. Keep the protected read handle through the atomic replacement. Use `FileRenameInfoEx` with replace-existing and POSIX flags for an existing target. Use no replacement flag when the target was absent.
- Observe the nonrecursive parent directory with Windows' native change notification. A change is a hint to re-read the document, with no cross-language event layout, shared-memory registry, fixed subscriber slots, or in-file revision. An implementation may use equivalent native APIs if it arms before the initial read, handles coalescence or missing details by reading the current file, and converges after supported editor saves.
- Compare last valid selected values. Missing values and YAML null are distinct. The Rust crate uses `yaml_serde`. Numeric ranges, tagged values, mapping keys, and cross-language round trips still need conformance fixtures before claiming C# interoperability.

See the [storage contract](storage.md) for external writers, errors, and support boundaries.
