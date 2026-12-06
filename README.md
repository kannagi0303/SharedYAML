# SharedYAML

SharedYAML stores readable YAML documents with serialized transactions and cross-process change notifications. The Rust crate currently targets the local NTFS filesystems on Windows. Writers and listeners should run with the same account in the same Windows logon session.

## Quick start

```rust,no_run
use shared_yaml::open;

fn main() -> shared_yaml::Result<()> {
    let reader = open("settings.yaml")?;
    let _subscription = reader.watch(&["music", "volume"], |change| {
        println!("{change:?}");
    })?;

    reader.set(&["music", "volume"], 80)?;
    reader.transaction(|tx| {
        let count: u64 = tx.get(&["play_count"])?.unwrap_or_default();
        tx.set(&["play_count"], count + 1)?;
        Ok(())
    })?;

    let volume: Option<u32> = reader.get(&["music", "volume"])?;
    println!("{volume:?}");
    Ok(())
}
```

Use `shared-yaml = { path = "../SharedYAML" }` in another local Rust project. The crate uses a standard Cargo manifest. See [Rust storage contract](spec/storage.md) for supported paths, commit behavior and notification semantics and the upgrade boundary. The [Windows coordination protocol](spec/windows-protocol.md) defines the wire layout.

The Windows coordination implementation draws on the MIT-licensed yt-dlp-gui-v2 project. The inherited copyright and license appear in [LICENSE.txt](LICENSE.txt).
