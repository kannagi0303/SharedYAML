# Windows coordination protocol v2

This describes the current Rust implementation. Cross-language conformance remains to be verified.

- Open the resolved parent directory and obtain `FILE_ID_INFO` using `GetFileInformationByHandleEx`. The key concatenates the volume serial as 16 lowercase hexadecimal digits with the 16 file identifier bytes in returned order, each encoded as two lowercase hexadecimal digits.
- The writer mutex is `Global\shared-yaml.v2.{key}.writer`. The registry is `Local\shared-yaml.v2.{key}.subscribers`. Objects use the default Windows security descriptor. The supported deployment is one account and logon session.
- The registry is a page-file-backed mapping with 128 contiguous 16-byte subscriber IDs. Access it with the writer mutex held. All zeros marks a free slot. A slot whose event no longer exists can be reused. Registry lifetime is governed by open Windows mapping handles.
- A subscriber creates a manual-reset, initially unsignaled event named `Local\shared-yaml.v2.{key}.event-{id}`. Encode the ID as a little-endian unsigned 128-bit integer formatted as 32 lowercase hexadecimal digits. Each subscriber owns its event and its registry handle.
- Use the reserved sibling stage `.shared-yaml-v2.pending`. Under the mutex, reclaim a leftover regular stage, write and sync the new UTF-8 contents, compare the current bytes with the transaction baseline, signal subscribers, then replace the destination by its staged file handle using `FileRenameInfoEx` with replace-existing and POSIX flags. The first line of a committed document is `# shared-yaml-revision: ` followed by 32 lowercase hexadecimal digits. A subscriber takes the same mutex before it resets and reads.
- YAML files written by the 0.1 line remain readable. Its mutex, registry and stage used different names and a different identity. Stop all 0.1 processes that use a directory before switching that directory to protocol v2.

The Rust data contract uses `yaml_serde` values and distinguishes a missing key from YAML null. Numeric ranges, mapping keys, tagged values and round trips must be specified and tested before claiming interoperability with another YAML implementation.
