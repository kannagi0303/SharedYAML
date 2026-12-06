use std::{
    cell::Cell,
    fs,
    io::{self, ErrorKind, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use crate::{
    Error, Result, Transaction, Value,
    transaction::deserialize_at,
    windows::{MutexGuard, create_stage, replace_snapshot, signal_subscribers},
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

const REVISION_PREFIX: &str = "# shared-yaml-revision: ";
const STAGE_PREFIX: &str = ".shared-yaml-";
const STAGE_SUFFIX: &str = ".pending";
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
    pub(crate) key: String,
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
    let target = parent.canonicalize()?.join(name);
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
    let identity = path
        .to_str()
        .ok_or(Error::InvalidPath("Expected a Unicode Windows path"))?;
    let key = format!("{:x}", Sha256::digest(identity.to_lowercase().as_bytes()));
    Ok(Reader { path, key })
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

impl Reader {
    /// Read a committed value. An empty path selects the document root.
    pub fn get<T: DeserializeOwned>(&self, path: &[&str]) -> Result<Option<T>> {
        let snapshot = read_snapshot(&self.path)?;
        deserialize_at(snapshot.root.as_ref(), path)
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
        let guard = MutexGuard::acquire(&self.key, false)?
            .ok_or_else(|| io::Error::other("Document mutex unavailable"))?;
        self.run_transaction(guard, operation)
    }

    /// Like `transaction`, returning `Ok(None)` if another writer is active.
    pub fn try_transaction<T>(
        &self,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<Option<T>> {
        let _scope = TransactionScope::enter()?;
        let Some(guard) = MutexGuard::acquire(&self.key, true)? else {
            return Ok(None);
        };
        self.run_transaction(guard, operation).map(Some)
    }

    fn run_transaction<T>(
        &self,
        _guard: MutexGuard,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let stage = self
            .path
            .with_file_name(format!("{STAGE_PREFIX}{}{STAGE_SUFFIX}", self.key));
        remove_stage(&stage)?;
        let bytes = read_bytes(&self.path)?;
        let before = parse_snapshot(bytes.as_deref())?;
        let mut tx = Transaction {
            root: before.root.clone(),
        };
        let output = operation(&mut tx)?;
        if let Some(root) = tx.root.filter(|root| before.root.as_ref() != Some(root)) {
            self.commit(&stage, bytes.as_deref(), &root)?;
        }
        Ok(output)
    }

    fn commit(&self, stage: &Path, baseline: Option<&[u8]>, root: &Value) -> Result<()> {
        let yaml = yaml_serde::to_string(root)?;
        let mut revision = [0u8; 16];
        getrandom::fill(&mut revision).map_err(|error| io::Error::other(error.to_string()))?;
        let payload = format!(
            "{REVISION_PREFIX}{:032x}\n{yaml}",
            u128::from_le_bytes(revision)
        );
        let mut staged = create_stage(stage)?;
        let written = staged
            .write_all(payload.as_bytes())
            .and_then(|()| staged.sync_all());
        let result = (|| -> Result<()> {
            written?;
            if read_bytes(&self.path)?.as_deref() != baseline {
                return Err(Error::Conflict);
            }
            // Readers reacquire the mutex. Signalling here also covers an
            // immediate process exit after a successful replacement.
            signal_subscribers(&self.key)?;
            replace_snapshot(&staged, &self.path)?;
            Ok(())
        })();
        drop(staged);
        if result.is_err() {
            let _ = remove_stage(stage);
        }
        result
    }
}

pub(crate) struct Snapshot {
    pub(crate) root: Option<Value>,
    pub(crate) revision: Option<String>,
}

pub(crate) fn read_snapshot(path: &Path) -> Result<Snapshot> {
    parse_snapshot(read_bytes(path)?.as_deref())
}

fn parse_snapshot(bytes: Option<&[u8]>) -> Result<Snapshot> {
    let Some(bytes) = bytes else {
        return Ok(Snapshot {
            root: None,
            revision: None,
        });
    };
    let text = std::str::from_utf8(bytes)
        .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
    let revision = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(REVISION_PREFIX))
        .filter(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .map(str::to_owned);
    Ok(Snapshot {
        root: Some(yaml_serde::from_str(text)?),
        revision,
    })
}

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    verify_plain_file(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn verify_plain_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.file_attributes() & REPARSE_POINT == 0 => {
            Ok(())
        }
        Ok(_) => Err(Error::InvalidPath(
            "Expected a regular file without a reparse point",
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_stage(path: &Path) -> Result<()> {
    verify_plain_file(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
