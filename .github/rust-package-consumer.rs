use std::{env, fs, path::Path, process::Command, sync::mpsc, time::Duration};

use shared_yaml::{Change, Value, open};

fn main() -> shared_yaml::Result<()> {
    let args: Vec<_> = env::args_os().collect();
    if args.len() < 3 || args[1] != "increment" && args[1] != "verify" {
        let root = env::temp_dir().join(format!(
            "shared-yaml-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let result = Command::new(env::current_exe()?)
            .arg("verify")
            .arg(&root)
            .status()?;
        assert!(result.success());
        fs::remove_dir_all(root)?;
        return Ok(());
    }
    let path = Path::new(&args[2]).join("settings.yaml");
    let reader = open(&path)?;
    if args[1] == "increment" {
        for _ in 0..30 {
            open(&path)?.tx(|tx| {
                let count = tx.get::<u64>(&["count"])?.unwrap_or_default();
                tx.set(&["count"], count + 1)
            })?;
        }
        return Ok(());
    }

    let lock_path = path.with_file_name(".shared-yaml.lock");
    assert!(open(&lock_path).is_err());
    assert!(!lock_path.try_exists()?);
    let sibling_dir = path.with_file_name("other-directory");
    fs::create_dir(&sibling_dir)?;
    let independent = open(sibling_dir.join("settings.yaml"))?;
    let other = open(path.with_file_name("song.yaml"))?;
    other.write("# keep\ncover: old\nempty: null\n")?;
    let initial = other.read()?;
    assert_eq!(other.get::<Value>(&["empty"])?, Some(Value::Null));
    assert_eq!(other.get::<Value>(&["missing"])?, None);
    assert!(!other.tx(|tx| {
        if tx.get::<String>(&["cover"])?.as_deref() != Some("expected") {
            return Ok(false);
        }
        tx.set(&["cover"], "new")?;
        Ok(true)
    })?);
    assert_eq!(other.read()?, initial);
    assert!(
        other
            .tx::<()>(|tx| {
                tx.set(&["cover"], "new")?;
                Err(shared_yaml::Error::Conflict)
            })
            .is_err()
    );
    assert_eq!(other.read()?, initial);
    {
        let mut guard = other.edit()?;
        assert!(!lock_path.try_exists()?);
        guard.write("cover: published\n")?;
        assert_eq!(guard.read()?, Some("cover: published\n"));
        assert_eq!(other.read()?.as_deref(), guard.read()?);
        let peer = reader.clone();
        std::thread::spawn(move || -> shared_yaml::Result<()> {
            assert!(independent.try_edit()?.is_some());
            assert_eq!(peer.try_tx::<()>(|_| panic!("busy callback ran"))?, None);
            assert!(peer.try_edit()?.is_none());
            let cancel = shared_yaml::Cancellation::new()?;
            assert!(peer.edit_for(Duration::from_millis(30), &cancel)?.is_none());
            cancel.stop();
            assert!(peer.edit_for(Duration::from_secs(1), &cancel)?.is_none());
            Ok(())
        })
        .join()
        .unwrap()?;
    }
    assert!(reader.try_edit()?.is_some());
    assert!(other.rm(&["cover"])?);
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
    fs::write(&path, [255, 254])?;
    assert!(matches!(
        events.recv_timeout(wait).unwrap(),
        Change::Invalidated(_)
    ));
    let mut recovery = reader.edit()?;
    assert_eq!(recovery.bytes(), Some(&[255, 254][..]));
    recovery.write("count: 121\n")?;
    drop(recovery);
    assert_eq!(
        events.recv_timeout(wait).unwrap(),
        Change::Snapshot(Some(Value::from(121u64)))
    );
    assert!(!lock_path.try_exists()?);
    assert_eq!(fs::read_dir(sibling_dir)?.count(), 0);
    println!("Archive consumer verified 120 cross-process writes and an external save.");
    Ok(())
}
