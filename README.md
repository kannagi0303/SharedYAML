# SharedYAML

SharedYAML stores standard UTF-8 YAML with serialized transactions and cross-process change notifications. The YAML file is the source of truth. A normal editor can save the document and subscribed applications refresh from the file. The Rust crate targets stable local NTFS directories on Windows.

## Quick start

```rust,no_run
use shared_yaml::{Change, open};

fn main() -> shared_yaml::Result<()> {
    let reader = open("settings.yaml")?;
    let _subscription = reader.watch(&["music", "volume"], |change| {
        match change {
            Change::Snapshot(value) => println!("Current value: {value:?}"),
            Change::Changed { current, .. } => println!("Updated value: {current:?}"),
            Change::Invalidated(error) => eprintln!("Settings need attention: {error}"),
            Change::Stopped(error) => eprintln!("Subscription stopped: {error}"),
        }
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

Use `shared-yaml = { path = "../SharedYAML" }` in a local Rust project. An external editor can save a copy it loaded before another process committed. Use SharedYAML transactions when multiple processes need coordinated writes.

See the [storage contract](spec/storage.md), [Windows coordination protocol](spec/windows-protocol.md), and [notification study](spec/windows-notification-study.md).

The Windows coordination implementation draws on the MIT-licensed yt-dlp-gui-v2 project. The inherited copyright and license appear in [LICENSE.txt](LICENSE.txt).
