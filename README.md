# SharedYAML

SharedYAML lets Windows apps share a YAML file, update it in transactions, and watch it for changes.

![App A writes to settings.yaml, a text editor can save it, and App B is notified when the file changes.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/main/docs/shared-yaml-overview.png)

## Features

- Use standard UTF-8 YAML you can open and edit in a text editor.
- Group changes in a transaction. SharedYAML apps take turns writing.
- Watch the whole file or a single value. Saves from a text editor also trigger updates.
- Run without a database or background service.

## Quick Start

### Rust

In a Rust project, add the crate.

```sh
cargo add shared-yaml
```

Put this in `src/main.rs` and run `cargo run`. The example saves and reads `music.volume` in `settings.yaml`.

```rust,no_run
fn main() -> shared_yaml::Result<()> {
    let reader = shared_yaml::open("settings.yaml")?;
    let path = &["music", "volume"];

    reader.set(path, 80_u32)?;
    let volume = reader.get::<u32>(path)?;
    println!("Volume: {volume:?}");

    Ok(())
}
```

### C# preview

Target .NET 8 or later on Windows. Build the package from this repository.

```sh
dotnet pack dotnet/SharedYAML.csproj -c Release
```

Add `SharedYAML` from the local package in `dotnet/bin/Release`, then use it in a Windows project.

```csharp
using SharedYaml;

var file = YamlFile.Open("settings.yaml");
file.Set(["music", "volume"], 80);
var volume = file.Get<int>(["music", "volume"]);
Console.WriteLine(volume.Value);
```

## API

### Rust API

A path like `&["music", "volume"]` selects a nested key. Use `&[]` for the whole document. When reading as `shared_yaml::Value`, `None` means the key is missing and `Some(Value::Null)` means it holds YAML null.

| Call | What it does |
| --- | --- |
| [`open(file)`](https://docs.rs/shared-yaml/latest/shared_yaml/fn.open.html) | Open a YAML file. Its folder must exist. The first write creates the file. |
| [`reader.get::<T>(path)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.get) | Read a typed value. A missing key returns `Ok(None)`. |
| [`reader.set(path, value)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.set) | Save a value. Creates missing parent keys. |
| [`reader.remove(path)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.remove) | Remove a key and return whether it existed. The document root cannot be removed. |
| [`reader.transaction(callback)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.transaction) | Wait for the write lock and save changes together. |
| [`reader.try_transaction(callback)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.try_transaction) | Try the same without waiting. A busy lock returns `Ok(None)`. |
| [`reader.watch(path, callback)`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.watch) | Watch for changes. Keep the returned subscription alive. |

In a transaction, use `tx.get`, `tx.set`, and `tx.remove`. If the callback returns an error, the changes are discarded.

Use [`reader.read_text()`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.read_text) to read the original YAML text. Use [`reader.lock_text()`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.Reader.html#method.lock_text) when your app writes its own YAML comments or formatting. [`TextTransaction::replace`](https://docs.rs/shared-yaml/latest/shared_yaml/struct.TextTransaction.html#method.replace) checks the new YAML and saves the exact text.

### Watch events

| Event | Meaning |
| --- | --- |
| `Snapshot` | The first readable value, or the same value after recovery. |
| `Changed` | The selected value changed. Includes the old and new values. |
| `Invalidated` | The file could not be read or parsed. The watcher keeps running. |
| `Stopped` | The watcher could not start or continue. |

### C# preview API

| Call | What it does |
| --- | --- |
| `YamlFile.Open(path)` | Open a file in an existing directory. |
| `Get<T>(path)` | Read a typed value. `Found` tells a missing value from YAML null. |
| `Set(path, value)` / `Remove(path)` | Set or remove a value at a literal mapping path. |
| `Transaction(update)` / `TryTransaction(update, out result)` | Make several changes together. |
| `Watch(path, callback)` | Watch a value, including editor saves. Use an empty path for the whole document. |
| `ReadText()` / `ReadDocument()` | Read the original text or parse it as a YAML document. |
| `LockText()` / `WriteText(yaml)` | Use a custom YAML codec and preserve the exact text. |
| `WatchText(callback)` | Watch exact text, including comments and formatting. |

Dispose subscriptions and text writers when finished.

## Windows support

- Use a local NTFS folder. Run the apps under the same Windows account and sign-in session.
- A text editor can save an older copy over newer changes. Use SharedYAML transactions for writes that must stay in sync.

## Links

- [Rust package on crates.io](https://crates.io/crates/shared-yaml)
- [Full Rust API on docs.rs](https://docs.rs/shared-yaml)
- [Storage rules](https://github.com/kannagi0303/SharedYAML/blob/main/spec/storage.md)
- [Windows protocol](https://github.com/kannagi0303/SharedYAML/blob/main/spec/windows-protocol.md)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE). Some Windows code comes from yt-dlp-gui-v2.
