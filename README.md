# SharedYAML

SharedYAML lets Rust and C# applications read, update, and watch the same UTF-8 YAML files on Windows, Linux, and macOS.

![Two apps read, update, and watch the same YAML file. A text editor can also open and save it.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/dcc4f22d94aa12660d050489eb334ae39dce2344/docs/shared-yaml-overview.png)

> **Upgrading to 0.4.0** — Stop all 0.3.x writers before switching a shared directory to 0.4.0. The two versions use independent locks and can overwrite each other's changes. Existing YAML files need no conversion.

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

These examples use [SharedYAML 0.4.0](https://github.com/kannagi0303/SharedYAML/releases/tag/v0.4.0). Check the version when installing from a package registry.

### Rust

To use the GitHub release directly, add this dependency to `Cargo.toml`.

```toml
[dependencies]
shared-yaml = { git = "https://github.com/kannagi0303/SharedYAML.git", tag = "v0.4.0" }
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

For .NET 8 or later, download the source archive from the release, extract it, and reference the library project.

```sh
dotnet add reference ../SharedYAML-0.4.0/dotnet/SharedYAML.csproj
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

A synchronous `tx` commits changes together after success. Rust `Err` and C# exceptions discard the working copy. Returning `false` normally still commits. Use `try_tx` or `try_edit` to skip a busy directory. Each editor `write` publishes immediately and refreshes its snapshot. Release editors on the acquiring thread and keep subscriptions alive until done (Rust drop, C# Dispose).

## Migrating from 0.3.x

- Replace `transaction` and `try_transaction` with `tx` and `try_tx`. Use `rm` for `remove` and `read` for `read_text`. Use the same lowercase names in C#.
- Replace `lock_text` with `edit` and its `text` / `replace` methods with `read` / `write`. For unconditional full replacement use `file.write(yaml)` directly.
- For timed admission use `edit_for(timeout, cancellation)` with a Rust Duration or C# TimeSpan. For an existing Rust deadline pass the remaining duration and stop retrying on expiry. Zero attempts immediate admission. Cancellation returns no editor in Rust and throws in C#.
- C# callers can replace `ReadDocument()` with `get<YamlNode>([])` for the root. For `UpdateText` and `TryUpdateText`, use a scoped editor and call `write` only when the callback produces new text.

## Platform scope

[Native CI tests](https://github.com/kannagi0303/SharedYAML/actions/workflows/local-files.yml) cover Windows, Ubuntu Linux, and macOS. They verify Rust and C# writer exclusion, concurrent updates, change notifications, and recovery on local filesystems. SMB and other network shares remain unsupported.

Use a stable, trusted directory under one account. Writers in the same directory share one empty `.shared-yaml.lock` file. Leave it in place, even after shutdown. External editors do not participate in the lock.

## Docs

- [Storage rules for 0.4.0](https://github.com/kannagi0303/SharedYAML/blob/v0.4.0/spec/storage.md)
- [Rust package](https://crates.io/crates/shared-yaml) · [Rust API docs](https://docs.rs/shared-yaml) · [NuGet package](https://www.nuget.org/packages/SharedYAML)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE)
