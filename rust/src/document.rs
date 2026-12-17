use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(unix)]
use crate::unix::open_snapshot;
#[cfg(windows)]
use crate::windows::{
    create_stage, discard_stage, file_identity, open_snapshot, replace_snapshot, stage_for_rename,
};
use crate::{
    Cancellation, Error, Result, Transaction, Value, transaction::deserialize_at, writer::Writer,
};
use serde::{Serialize, de::DeserializeOwned};
#[cfg(windows)]
use std::{io::Write, os::windows::fs::MetadataExt};

const STAGE_PREFIX: &str = ".shared-yaml-";
const STAGE_SUFFIX: &str = ".pending";
const STAGE_NAME: &str = ".shared-yaml-v4.pending";
#[cfg(windows)]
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
    let target = parent.join(name);
    verify_plain_file(&target)?;
    // Resolve aliases only to reject reserved names. A concurrent replacement can
    // move the old handle into NTFS $Deleted while we resolve it.
    #[cfg(windows)]
    match target.canonicalize() {
        Ok(resolved) => {
            let resolved_name = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(Error::InvalidPath("Expected a Unicode YAML filename"))?;
            verify_document_name(resolved_name)?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Reader { path: target })
}

fn verify_document_name(name: &str) -> Result<()> {
    let lower = name.to_lowercase();
    if lower == ".shared-yaml.lock"
        || name.contains(':')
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
    _guard: Writer,
    _scope: TransactionScope,
}

impl TextTransaction {
    /// Return the original bytes without parsing or checking UTF-8.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.baseline.as_deref()
    }

    /// Return the latest snapshot as UTF-8, without parsing YAML.
    pub fn read(&self) -> Result<Option<&str>> {
        decode_snapshot(self.bytes())
    }

    /// Validate and atomically publish this exact UTF-8 YAML text.
    /// A prior invalid file is replaced only after this explicit call.
    /// A failed write leaves the previous snapshot available.
    pub fn write(&mut self, yaml: &str) -> Result<()> {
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
    pub fn read(&self) -> Result<Option<String>> {
        Ok(decode_snapshot(read_bytes(&self.path)?.as_deref())?.map(str::to_owned))
    }

    /// Acquire exclusive writer admission and retain the exact snapshot.
    pub fn edit(&self) -> Result<TextTransaction> {
        self.begin_text(|key| Writer::acquire(key, false))?
            .ok_or_else(|| io::Error::other("Directory writer lock unavailable").into())
    }

    /// Try to acquire writer admission without waiting.
    pub fn try_edit(&self) -> Result<Option<TextTransaction>> {
        self.begin_text(|key| Writer::acquire(key, true))
    }

    /// Wait for writer admission until the timeout or cancellation.
    /// The deadline bounds lock admission. The snapshot read follows admission.
    pub fn edit_for(
        &self,
        timeout: Duration,
        cancellation: &Cancellation,
    ) -> Result<Option<TextTransaction>> {
        if cancellation.is_stopped() {
            return Ok(None);
        }
        if timeout.is_zero() {
            return self.try_edit();
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Timeout out of range"))?;
        self.begin_text(|key| Writer::acquire_until(key, deadline, cancellation))
    }

    fn begin_text(
        &self,
        admit: impl FnOnce(&Path) -> io::Result<Option<Writer>>,
    ) -> Result<Option<TextTransaction>> {
        let scope = TransactionScope::enter()?;
        let Some(guard) = admit(self.path.parent().expect("validated parent"))? else {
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
        #[cfg(windows)]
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
        self.tx(|tx| tx.set(path, value))
    }

    /// Commit removal of a mapping entry, returning whether it existed.
    pub fn rm(&self, path: &[&str]) -> Result<bool> {
        self.tx(|tx| tx.rm(path))
    }

    /// Read and update the latest snapshot with exclusive writer admission.
    /// Returning an error discards the working copy.
    pub fn tx<T>(&self, operation: impl FnOnce(&mut Transaction) -> Result<T>) -> Result<T> {
        self.run_transaction(self.edit()?, operation)
    }

    /// Return None without calling the operation if a writer is active.
    pub fn try_tx<T>(
        &self,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<Option<T>> {
        self.try_edit()?
            .map(|guard| self.run_transaction(guard, operation))
            .transpose()
    }

    fn run_transaction<T>(
        &self,
        guard: TextTransaction,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let before = parse_snapshot(guard.bytes())?;
        let mut tx = Transaction {
            root: before.clone(),
        };
        let output = operation(&mut tx)?;
        if let Some(root) = tx.root.filter(|root| before.as_ref() != Some(root)) {
            let yaml = yaml_serde::to_string(&root)?;
            self.commit(&guard.stage, guard.bytes(), yaml.as_bytes())?;
        }
        Ok(output)
    }

    /// Validate and publish an entire YAML document under the writer lock.
    pub fn write(&self, yaml: &str) -> Result<()> {
        self.edit()?.write(yaml)
    }

    #[cfg(unix)]
    fn commit(&self, _: &Path, baseline: Option<&[u8]>, bytes: &[u8]) -> Result<()> {
        crate::unix::publish(&self.path, baseline, bytes)
    }

    #[cfg(windows)]
    fn commit(&self, stage: &Path, baseline: Option<&[u8]>, bytes: &[u8]) -> Result<()> {
        let staged_for_rename = prepare_stage(stage, bytes)?;
        let result = (|| -> Result<()> {
            // Keep a read handle that denies in-place writes through a
            // POSIX replace. Rename-based editors can still change the pathname.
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
            match replace_snapshot(&staged_for_rename, &self.path, current) {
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

#[cfg(windows)]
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
    #[cfg(windows)]
    let link = metadata.file_attributes() & REPARSE_POINT != 0;
    #[cfg(unix)]
    let link = metadata.is_symlink();
    if !metadata.is_file() || link {
        return Err(Error::InvalidPath(
            "Expected a regular file without a reparse point",
        ));
    }
    Ok(())
}

#[cfg(windows)]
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
