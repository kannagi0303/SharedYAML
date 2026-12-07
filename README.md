# SharedYAML

SharedYAML is a Windows library for reading, updating, and watching standard UTF-8 YAML files.

![Two apps read, update, and watch the same YAML file. A text editor can also open and save it.](https://raw.githubusercontent.com/kannagi0303/SharedYAML/main/docs/shared-yaml-overview.png)

## Use cases

- **Settings in one app.** Read, set, or remove individual values. Use a transaction to save related changes together.
- **Shared state across apps.** Rust and C# apps can read and update the same file. Watch the whole file or one value, including changes saved by a text editor.

The apps share the file without a database server or a background service.

## Quick Start

Both examples save and read `music.volume` in `settings.yaml`.

### Rust

- In a Rust project, run `cargo add shared-yaml`.
- Put this in `src/main.rs` and run `cargo run`.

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

- In a project targeting `net8.0-windows` or later, run `dotnet add package SharedYAML`.
- Put this in `Program.cs` and run `dotnet run`.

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

- Use an empty key path for the whole file. The parent folder must exist.
- A missing key differs from YAML null. Rust returns `None` for a missing key. In C#, check `Found`.
- Keep a subscription alive while you need updates. Drop it in Rust or dispose it in C# when done.

## Windows support

- Use a local NTFS folder and run the apps under the same Windows account and sign-in session.
- Transactions coordinate writes made through SharedYAML. A text editor can still save an older copy over newer changes.
- Several writes can lead to one notification. Watchers report the latest valid value they read.
- Value updates may change comments and formatting. Use the text API to save exact text.

## Releases

- Find the packages on [crates.io](https://crates.io/crates/shared-yaml) and [NuGet.org](https://www.nuget.org/packages/SharedYAML).
- Pushes run checks. To publish, run [Rust crate](https://github.com/kannagi0303/SharedYAML/actions/workflows/rust-release.yml) or [C# NuGet package](https://github.com/kannagi0303/SharedYAML/actions/workflows/dotnet-release.yml) on `main` and select `publish`.

## More information

- [Rust API docs](https://docs.rs/shared-yaml)
- [Storage rules](https://github.com/kannagi0303/SharedYAML/blob/main/spec/storage.md)
- [Windows protocol](https://github.com/kannagi0303/SharedYAML/blob/main/spec/windows-protocol.md)

## License

[MIT](https://github.com/kannagi0303/SharedYAML/blob/main/LICENSE)
