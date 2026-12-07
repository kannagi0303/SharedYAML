use serde::{Serialize, de::DeserializeOwned};
use yaml_serde::Mapping;

use crate::{Error, Result, Value};

/// A working copy of the current document, committed when its callback
/// returns successfully and only when the document has changed.
pub struct Transaction {
    pub(crate) root: Option<Value>,
}

impl Transaction {
    /// Read a value in the working copy. An empty path selects the root.
    pub fn get<T: DeserializeOwned>(&self, path: &[&str]) -> Result<Option<T>> {
        deserialize_at(self.root.as_ref(), path)
    }

    /// Set a value and create missing mapping ancestors. An empty path
    /// replaces the root. A non-mapping ancestor returns an error.
    pub fn set<T: Serialize>(&mut self, path: &[&str], value: T) -> Result<()> {
        let value = yaml_serde::to_value(value)?;
        let Some((key, parents)) = path.split_last() else {
            self.root = Some(value);
            return Ok(());
        };
        let mut current = self.root.get_or_insert_with(empty_mapping);
        for parent in parents {
            let map = current.as_mapping_mut().ok_or(Error::ExpectedMapping)?;
            current = map
                .entry(Value::String((*parent).into()))
                .or_insert_with(empty_mapping);
        }
        let map = current.as_mapping_mut().ok_or(Error::ExpectedMapping)?;
        map.insert(Value::String((*key).into()), value);
        Ok(())
    }

    /// Remove a mapping entry if present. The root is replaced with
    /// `set(&[], value)`; transactions do not unlink the document.
    pub fn remove(&mut self, path: &[&str]) -> Result<bool> {
        let (key, parents) = path.split_last().ok_or(Error::RemoveRoot)?;
        let mut node = self.root.as_mut();
        for parent in parents {
            let Some(current) = node else {
                return Ok(false);
            };
            let map = current.as_mapping_mut().ok_or(Error::ExpectedMapping)?;
            node = map.get_mut(Value::String((*parent).into()));
        }
        let Some(current) = node else {
            return Ok(false);
        };
        let map = current.as_mapping_mut().ok_or(Error::ExpectedMapping)?;
        Ok(map.remove(Value::String((*key).into())).is_some())
    }
}

fn empty_mapping() -> Value {
    Value::Mapping(Mapping::new())
}

pub(crate) fn value_at(
    root: Option<&Value>,
    path: impl IntoIterator<Item = impl AsRef<str>>,
) -> Option<&Value> {
    path.into_iter().try_fold(root?, |current, key| {
        current
            .as_mapping()?
            .get(Value::String(key.as_ref().into()))
    })
}

pub(crate) fn deserialize_at<T: DeserializeOwned>(
    root: Option<&Value>,
    path: &[&str],
) -> Result<Option<T>> {
    value_at(root, path)
        .cloned()
        .map(yaml_serde::from_value)
        .transpose()
        .map_err(Into::into)
}
