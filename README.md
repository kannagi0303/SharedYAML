# SharedYAML

SharedYAML is a Windows library for reading, updating, and watching standard UTF-8 YAML files.

![Two apps read, update, and watch the same YAML file. A text editor can also open and save it.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/dcc4f22d94aa12660d050489eb334ae39dce2344/docs/shared-yaml-overview.png)

## Overview

- Simple YAML operations
- Cross-process data access
- Transactions & atomic writes
- Real-time change notifications
- File-level & value-level watching
- External editor support
- Standalone (no server required)
- Human-readable YAML storage

## Quick Start

### Rust

[crates.io](https://crates.io/crates/shared-yaml)

```rust,no_run
fn main() -> shared_yaml::Result<()> {
    let file = shared_yaml::open("settings.yaml")?;
    let path = &["music", "volume"];

    file.set(path, 80_u32)?;
    let volume = file.get::<u32>(path)?;
    println!("Volume: {volume:?}");

    Ok(())
}
```

### C#

[NuGet.org](https://www.nuget.org/packages/SharedYAML)

```csharp
using SharedYaml;

var file = YamlFile.Open("settings.yaml");
string[] path = ["music", "volume"];

file.Set(path, 80);
var volume = file.Get<int>(path);
Console.WriteLine(volume.Value);
```

## API at a glance

| Task | Rust | C# |
| --- | --- | --- |
| Open a file | `shared_yaml::open(path)` | `YamlFile.Open(path)` |
| Read a value | `file.get::<T>(path)` | `file.Get<T>(path)` |
| Set or remove a value | `file.set()`, `file.remove()` | `file.Set()`, `file.Remove()` |
| Save changes together | `file.transaction()` | `file.Transaction()` |
| Try a transaction without waiting | `file.try_transaction()` | `file.TryTransaction()` |
| Watch for value changes | `file.watch()` | `file.Watch()` |
| Read the original text | `file.read_text()` | `file.ReadText()` |
| Save your own YAML text | `file.lock_text()`, then `replace()` | `file.WriteText()` or `file.LockText()`, then `Replace()` |

- Use an empty key path to select the whole file.
- A missing key differs from YAML null. Rust returns `None` for a missing key. In C#, check `Found`.
- Keep the subscription while you need updates. Drop it in Rust. Dispose it in C#.

## Windows support

- Use an existing folder on a local NTFS drive.
- Run the apps under the same Windows account and sign-in session.
- Transactions coordinate writes made through SharedYAML. A text editor can still save an older copy over newer changes.
- Several writes can lead to one notification. Watchers report the latest valid value they read.
- Value updates may change comments and formatting. Use the text API to save exact text.

## Docs

- [Rust API docs](https://docs.rs/shared-yaml)
- [Storage rules](https://github.com/kannagi0303/SharedYAML/blob/main/spec/storage.md)
- [Windows protocol](https://github.com/kannagi0303/SharedYAML/blob/main/spec/windows-protocol.md)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE)
