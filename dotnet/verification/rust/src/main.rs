use shared_yaml::{Value, open};
use std::{env, path::Path};

fn main() -> shared_yaml::Result<()> {
    let args: Vec<_> = env::args_os().collect();
    let path = Path::new(&args[2]).join("settings.yaml");
    let reader = open(&path)?;
    if args[1] == "export" {
        reader.write("# portable\r\nname: 繁體中文 🎵\r\ncount: 7\r\n")?;
        drop(reader);
        assert_eq!(std::fs::read_dir(&args[2])?.count(), 1);
        return Ok(());
    }
    if args[1] == "busy" {
        assert!(reader.try_edit()?.is_none());
        return Ok(());
    }
    if args[1] == "hold" {
        let _guard = reader.edit()?;
        std::fs::write(path.with_file_name("rust-ready"), "ready")?;
        std::thread::sleep(std::time::Duration::from_secs(20));
        return Ok(());
    }
    if args[1] == "verify-mapping" {
        let typed = open(Path::new(&args[2]).join("typed.yaml"))?;
        assert_eq!(typed.get::<u64>(&["counter"])?, Some(41));
        assert_eq!(typed.get::<String>(&["1"])?.as_deref(), Some("string-key"));
        assert_eq!(
            typed.get::<String>(&["nested", "value"])?.as_deref(),
            Some("1")
        );
        assert_eq!(typed.get::<u64>(&["source", "n"])?, Some(8));
        assert_eq!(typed.get::<u64>(&["alias", "n"])?, Some(7));
        assert_eq!(typed.get::<Value>(&["present-null"])?, Some(Value::Null));
        assert_eq!(typed.get::<Vec<f64>>(&["decimals"])?, Some(vec![1.5, 2.5]));
        assert_eq!(typed.get::<u64>(&["big"])?, Some(u64::MAX));
        assert_eq!(typed.get::<i64>(&["small"])?, Some(i64::MIN));
        return Ok(());
    }
    if args[1] == "read-typed" {
        let typed = open(Path::new(&args[2]).join("typed.yaml"))?;
        assert_eq!(typed.get::<u64>(&["counter"])?, Some(52));
        typed.tx(|tx| {
            let count = tx.get::<u64>(&["counter"])?.unwrap();
            tx.set(&["counter"], count + 1)
        })?;
        return Ok(());
    }
    assert_eq!(args[1], "increment");
    for _ in 0..30 {
        reader.tx(|tx| {
            let count = tx.get::<u64>(&["count"])?.unwrap_or_default();
            tx.set(&["count"], count + 1)
        })?;
    }
    Ok(())
}
