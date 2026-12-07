use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Instant,
};

use crate::{
    Cancellation, Error, Result, Transaction, Value,
    transaction::deserialize_at,
    windows::{
        MutexGuard, create_stage, directory_key, discard_stage, file_identity, open_snapshot,
        replace_snapshot, stage_for_rename,
    },
};
use serde::{Serialize, de::DeserializeOwned};

const STAGE_PREFIX: &str = ".shared-yaml-";
const STAGE_SUFFIX: &str = ".pending";
const STAGE_NAME: &str = ".shared-yaml-v3.pending";
const REPARSE_POINT: u32 = 0x400;

thread_local! {
    static IN_TRANSACTION: Cell<bool> = const { Cell::new(false) };
}

struct TransactionScope;

impl TransactionScope {
    fn enter() -> Result<Self> {
        if IN_TRANSACTION.replace(true) {
            return Err(Error::NestedTransaction);
        }
        Ok(Self)
    }
}

impl Drop for TransactionScope {
    fn drop(&mut self) {
        IN_TRANSACTION.set(false);
    }
}

/// Access to a document by its resolved directory entry.
#[derive(Clone, Debug)]
pub struct Reader {
    pub(crate) path: PathBuf,
    pub(crate) directory_key: String,
}

/// Open a document in an existing directory. A missing file is created
/// by the first successful write.
pub fn open(path: impl AsRef<Path>) -> Result<Reader> {
    let path = path.as_ref();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::InvalidPath("Expected a Unicode YAML filename"))?;
    verify_document_name(name)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = parent.canonicalize()?;
    let directory_key = directory_key(&parent)?;
    let target = parent.join(name);
    verify_plain_file(&target)?;
    let path = match target.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => target,
        Err(error) => return Err(error.into()),
    };
    let resolved_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::InvalidPath("Expected a Unicode YAML filename"))?;
    if resolved_name != name {
        verify_document_name(resolved_name)?;
    }
    Ok(Reader {
        path,
        directory_key,
    })
}

fn verify_document_name(name: &str) -> Result<()> {
    let lower = name.to_lowercase();
    if name.contains(':')
        || name.ends_with(['.', ' '])
        || (lower.starts_with(STAGE_PREFIX) && lower.ends_with(STAGE_SUFFIX))
    {
        return Err(Error::InvalidPath("Invalid or reserved YAML filename"));
    }
    Ok(())
}

/// An exclusive document writer that preserves caller-provided YAML text.
/// A transaction retains the original bytes for conflict checks, even for an
/// invalid file. Callers decide whether a damaged document may be recovered.
pub struct TextTransaction {
    reader: Reader,
    stage: PathBuf,
    baseline: Option<Vec<u8>>,
    _guard: MutexGuard,
    _scope: TransactionScope,
}

impl TextTransaction {
    /// Return the original bytes without parsing or checking UTF-8.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.baseline.as_deref()
    }

    /// Return the latest snapshot as UTF-8, without parsing YAML.
    pub fn text(&self) -> Result<Option<&str>> {
        decode_snapshot(self.bytes())
    }

    /// Validate and atomically publish this exact UTF-8 YAML text.
    /// A prior invalid file is replaced only after this explicit call.
    /// A failed write leaves the previous snapshot available.
    pub fn replace(&mut self, yaml: &str) -> Result<()> {
        let bytes = yaml.as_bytes();
        parse_snapshot(Some(bytes))?;
        if self.bytes() == Some(bytes) {
            return Ok(());
        }
        self.reader.commit(&self.stage, self.bytes(), bytes)?;
        self.baseline = Some(bytes.to_vec());
        Ok(())
    }
}

impl Reader {
    /// Read the current UTF-8 text without parsing YAML.
    pub fn read_text(&self) -> Result<Option<String>> {
        Ok(decode_snapshot(read_bytes(&self.path)?.as_deref())?.map(str::to_owned))
    }

    /// Acquire exclusive writer admission and retain the exact snapshot.
    pub fn lock_text(&self) -> Result<TextTransaction> {
        self.begin_text(|key| MutexGuard::acquire(key, false))?
            .ok_or_else(|| io::Error::other("Directory writer mutex unavailable").into())
    }

    /// Try to acquire writer admission without waiting.
    pub fn try_lock_text(&self) -> Result<Option<TextTransaction>> {
        self.begin_text(|key| MutexGuard::acquire(key, true))
    }

    /// Wait for writer admission until the deadline or cancellation.
    /// The deadline bounds mutex admission. The snapshot read follows admission.
    pub fn lock_text_until(
        &self,
        deadline: Instant,
        cancellation: &Cancellation,
    ) -> Result<Option<TextTransaction>> {
        self.begin_text(|key| MutexGuard::acquire_until(key, deadline, cancellation))
    }

    fn begin_text(
        &self,
        admit: impl FnOnce(&str) -> io::Result<Option<MutexGuard>>,
    ) -> Result<Option<TextTransaction>> {
        let scope = TransactionScope::enter()?;
        let Some(guard) = admit(&self.directory_key)? else {
            return Ok(None);
        };
        let (stage, baseline) = self.begin_snapshot()?;
        Ok(Some(TextTransaction {
            reader: self.clone(),
            stage,
            baseline,
            _guard: guard,
            _scope: scope,
        }))
    }

    fn begin_snapshot(&self) -> Result<(PathBuf, Option<Vec<u8>>)> {
        let stage = self.path.with_file_name(STAGE_NAME);
        remove_stage(&stage)?;
        let bytes = read_bytes(&self.path)?;
        Ok((stage, bytes))
    }

    /// Read a committed value. An empty path selects the document root.
    pub fn get<T: DeserializeOwned>(&self, path: &[&str]) -> Result<Option<T>> {
        let snapshot = parse_snapshot(read_bytes(&self.path)?.as_deref())?;
        deserialize_at(snapshot.as_ref(), path)
    }

    /// Commit a single assignment.
    pub fn set<T: Serialize>(&self, path: &[&str], value: T) -> Result<()> {
        self.transaction(|tx| tx.set(path, value))
    }

    /// Commit removal of a mapping entry, returning whether it existed.
    pub fn remove(&self, path: &[&str]) -> Result<bool> {
        self.transaction(|tx| tx.remove(path))
    }

    /// Read and update the latest snapshot with exclusive writer admission.
    /// Returning an error discards the working copy.
    pub fn transaction<T>(
        &self,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let _scope = TransactionScope::enter()?;
        let guard = MutexGuard::acquire(&self.directory_key, false)?
            .ok_or_else(|| io::Error::other("Directory writer mutex unavailable"))?;
        self.run_transaction(guard, operation)
    }

    /// Like `transaction`, returning `Ok(None)` if a writer in this directory is active.
    pub fn try_transaction<T>(
        &self,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<Option<T>> {
        let _scope = TransactionScope::enter()?;
        let Some(guard) = MutexGuard::acquire(&self.directory_key, true)? else {
            return Ok(None);
        };
        self.run_transaction(guard, operation).map(Some)
    }

    fn run_transaction<T>(
        &self,
        _guard: MutexGuard,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let (stage, bytes) = self.begin_snapshot()?;
        let before = parse_snapshot(bytes.as_deref())?;
        let mut tx = Transaction {
            root: before.clone(),
        };
        let output = operation(&mut tx)?;
        if let Some(root) = tx.root.filter(|root| before.as_ref() != Some(root)) {
            let yaml = yaml_serde::to_string(&root)?;
            self.commit(&stage, bytes.as_deref(), yaml.as_bytes())?;
        }
        Ok(output)
    }

    fn commit(&self, stage: &Path, baseline: Option<&[u8]>, bytes: &[u8]) -> Result<()> {
        let staged_for_rename = prepare_stage(stage, bytes)?;
        let result = (|| -> Result<()> {
            // Keep a read handle that denies in-place writes through the
            // replace. Rename-based editors can still change the pathname.
            let mut current = snapshot_handle(&self.path)?;
            if read_handle(current.as_mut())?.as_deref() != baseline {
                return Err(Error::Conflict);
            }
            if let Some(current) = current.as_ref() {
                let latest = snapshot_handle(&self.path)?.ok_or(Error::Conflict)?;
                if file_identity(&latest)? != file_identity(current)? {
                    return Err(Error::Conflict);
                }
            }
            match replace_snapshot(&staged_for_rename, &self.path, current.is_some()) {
                Err(error) if baseline.is_none() && error.kind() == ErrorKind::AlreadyExists => {
                    return Err(Error::Conflict);
                }
                result => result?,
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = discard_stage(&staged_for_rename);
        }
        result
    }
}

fn prepare_stage(path: &Path, bytes: &[u8]) -> Result<File> {
    let mut writer = create_stage(path)?;
    let identity = match writer
        .write_all(bytes)
        .and_then(|()| writer.sync_all())
        .and_then(|()| file_identity(&writer))
    {
        Ok(identity) => identity,
        Err(error) => {
            let _ = discard_stage(&writer);
            return Err(error.into());
        }
    };
    drop(writer);

    // Windows sharing cannot deny writes on the published handle while the
    // writing handle is still open. Validate both identity and bytes across
    // the handoff before the staged handle is allowed to publish.
    let mut staged = stage_for_rename(path)?;
    if file_identity(&staged)? != identity {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "YAML transaction stage was replaced",
        )
        .into());
    }
    let mut actual = Vec::new();
    let read = (&mut staged)
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut actual);
    match read {
        Ok(_) if actual == bytes => Ok(staged),
        result => {
            let _ = discard_stage(&staged);
            result?;
            Err(io::Error::new(
                ErrorKind::InvalidData,
                "YAML transaction stage contents changed",
            )
            .into())
        }
    }
}

fn decode_snapshot(bytes: Option<&[u8]>) -> Result<Option<&str>> {
    bytes
        .map(|bytes| {
            std::str::from_utf8(bytes)
                .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
        })
        .transpose()
        .map_err(Error::from)
}

pub(crate) fn parse_snapshot(bytes: Option<&[u8]>) -> Result<Option<Value>> {
    Ok(decode_snapshot(bytes)?
        .map(yaml_serde::from_str)
        .transpose()?)
}

pub(crate) fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    read_handle(snapshot_handle(path)?.as_mut())
}

fn snapshot_handle(path: &Path) -> Result<Option<File>> {
    let file = match open_snapshot(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    verify_plain_metadata(&file.metadata()?)?;
    Ok(Some(file))
}

fn read_handle(file: Option<&mut File>) -> Result<Option<Vec<u8>>> {
    let Some(file) = file else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn verify_plain_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => verify_plain_metadata(&metadata),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn verify_plain_metadata(metadata: &fs::Metadata) -> Result<()> {
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(Error::InvalidPath(
            "Expected a regular file without a reparse point",
        ));
    }
    Ok(())
}

fn remove_stage(path: &Path) -> Result<()> {
    let orphan = match stage_for_rename(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    verify_plain_metadata(&orphan.metadata()?)?;
    discard_stage(&orphan)?;
    Ok(())
}
