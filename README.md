# SharedYAML

SharedYAML lets Rust and C# applications read, update, and watch the same UTF-8 YAML files on Windows, Linux, and macOS.

![Two apps read, update, and watch the same YAML file. A text editor can also open and save it.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/dcc4f22d94aa12660d050489eb334ae39dce2344/docs/shared-yaml-overview.png)

## Overview

- Simple YAML operations
- Cross-process data access
- Transactions & atomic writes
- Native directory change notifications
- File-level & value-level watching
- External editor support
- Standalone (no server required)
- Human-readable YAML storage

## Quick Start

Use SharedYAML 0.4.1 in each application that writes to the same directory.

### Rust

Add the [crates.io package](https://crates.io/crates/shared-yaml/0.4.1) to `Cargo.toml`.

```toml
[dependencies]
shared-yaml = "0.4.1"
```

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

For .NET 8 or later, install [SharedYAML from NuGet](https://www.nuget.org/packages/SharedYAML/0.4.1).

```sh
dotnet add package SharedYAML --version 0.4.1
```

```csharp
using SharedYaml;

var file = YamlFile.open("settings.yaml");
string[] path = ["music", "volume"];

file.set(path, 80);
var volume = file.get<int>(path);
Console.WriteLine(volume.Value);
```

## API at a glance

| Operation | Rust | C# |
| --- | --- | --- |
| Open | `shared_yaml::open(path)?` | `YamlFile.open(path)` |
| Values | `get`, `set`, `rm` | `get`, `set`, `rm` |
| Batch value changes | `tx`, `try_tx` | `tx`, `try_tx` |
| Exact YAML text | `read`, `write` | `read`, `write` |
| Hold an exclusive editor | `edit`, `try_edit`, `edit_for` | `edit`, `try_edit`, `edit_for` |
| Inside the editor | `bytes`, `read`, `write` | `bytes`, `read`, `write` |
| Observe values | `watch(keys, callback)` | `watch(keys, callback)` |

Use an empty key list for the root. A missing key gives Rust `None` or C# `Found == false`. YAML null is a present value. `rm` removes one key. C# also accepts `watch(callback)` for changes to the exact valid text.

A synchronous `tx` commits changes together after success. Rust `Err` and C# exceptions discard the working copy. Returning `false` normally still commits. Use `try_tx` or `try_edit` to skip a busy directory. Use `edit_for` with a Rust `Duration` or C# `TimeSpan` to limit how long the editor waits for the lock. Each editor `write` publishes immediately and refreshes its snapshot. Release editors on the acquiring thread and keep subscriptions alive until done (Rust drop, C# Dispose).

## Platform scope

[Native CI tests](https://github.com/kannagi0303/SharedYAML/actions/workflows/local-files.yml) cover Windows, Ubuntu Linux, and macOS. They verify Rust and C# writer exclusion, concurrent updates, change notifications, and recovery on local filesystems. On Windows, the tests also cover FAT32 and exFAT volumes, including notifications after file deletion and recreation. On these volumes, an open reader can prevent replacement. SMB and other network shares remain unsupported.

Use a stable, trusted directory under one account. Writers in the same directory take turns, even for different YAML files. SharedYAML creates no lock file. It uses a named mutex on Windows and locks the parent directory directly on Linux and macOS. External editors do not participate.

After closing all applications using the settings, move just the UTF-8 YAML file to a writable local directory on another supported platform and call `open` with its new path. Application-specific values such as absolute paths may still need adjustment. During a save, a temporary `.pending` file may appear. It is never needed for transfer.

## Docs

- [Storage rules](https://github.com/kannagi0303/SharedYAML/blob/main/spec/storage.md)
- [Rust package](https://crates.io/crates/shared-yaml) · [Rust API docs](https://docs.rs/shared-yaml) · [NuGet package](https://www.nuget.org/packages/SharedYAML)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE)
