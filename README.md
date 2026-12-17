# SharedYAML

SharedYAML is a Rust and C# library for reading, updating, and watching standard UTF-8 YAML files.

![Two apps read, update, and watch the same YAML file. A text editor can also open and save it.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/dcc4f22d94aa12660d050489eb334ae39dce2344/docs/shared-yaml-overview.png)

> Development API. Stop every 0.3.x writer before switching a directory to this version. Old and new writers use independent locks. The YAML data format is unchanged.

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

- Replace `transaction` with `tx`, `remove` with `rm`, and `read_text` with `read`. Use lowercase in C#.
- Replace `lock_text` with `edit` and its `text` / `replace` methods with `read` / `write`. For unconditional full replacement use `file.write(yaml)` directly.
- For timed admission use `edit_for(timeout, cancellation)` with a Rust Duration or C# TimeSpan. For an existing Rust deadline pass the remaining duration and stop retrying on expiry. Zero attempts immediate admission. Cancellation returns no editor in Rust and throws in C#.
- C# callers can replace `ReadDocument()` with `get<YamlNode>([])` for the root. For `UpdateText` and `TryUpdateText`, use a scoped editor and call `write` only when the callback produces new text.

## Platform scope

Windows NTFS has local interoperability tests. Linux and macOS have local filesystem implementations pending native verification. SMB and network shares are outside the supported scope. Use a stable, trusted folder under one account. Leave the empty `.shared-yaml.lock` file in place. Never copy, remove or replace it while writers may be active.

## Docs

- [Rust API docs](https://docs.rs/shared-yaml)
- [Storage rules](https://github.com/kannagi0303/SharedYAML/blob/main/spec/storage.md)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE)
