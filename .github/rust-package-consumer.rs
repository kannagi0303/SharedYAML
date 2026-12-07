use std::{env, fs, path::Path, process::Command, sync::mpsc, time::Duration};

use shared_yaml::{Change, Value, open};

fn main() -> shared_yaml::Result<()> {
    let args: Vec<_> = env::args_os().collect();
    let path = Path::new(&args[2]).join("settings.yaml");
    let reader = open(&path)?;
    if args[1] == "increment" {
        for _ in 0..30 {
            reader.transaction(|tx| {
                let count = tx.get::<u64>(&["count"])?.unwrap_or_default();
                tx.set(&["count"], count + 1)
            })?;
        }
        return Ok(());
    }

    let (sender, events) = mpsc::channel();
    let _subscription = reader.watch(&["count"], move |event| {
        let _ = sender.send(event);
    })?;
    let wait = Duration::from_secs(10);
    assert_eq!(events.recv_timeout(wait).unwrap(), Change::Snapshot(None));
    reader.set(&["count"], 0u64)?;
    assert_eq!(
        events.recv_timeout(wait).unwrap(),
        Change::Changed {
            previous: None,
            current: Some(Value::from(0u64)),
        }
    );

    let program = env::current_exe()?;
    let mut writers = (0..4)
        .map(|_| {
            Command::new(&program)
                .arg("increment")
                .arg(&args[2])
                .spawn()
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    for writer in &mut writers {
        assert!(writer.wait()?.success());
    }
    assert_eq!(reader.get::<u64>(&["count"])?, Some(120));
    loop {
        match events.recv_timeout(wait).unwrap() {
            Change::Changed { current, .. } if current == Some(Value::from(120u64)) => break,
            Change::Changed { .. } => {}
            unexpected => panic!("unexpected change: {unexpected:?}"),
        }
    }

    let editor_stage = path.with_file_name("editor.tmp");
    fs::write(&editor_stage, "count: 121\n")?;
    fs::rename(&editor_stage, &path)?;
    assert_eq!(
        events.recv_timeout(wait).unwrap(),
        Change::Changed {
            previous: Some(Value::from(120u64)),
            current: Some(Value::from(121u64)),
        }
    );
    println!("Archive consumer verified 120 cross-process writes and an external save.");
    Ok(())
}
