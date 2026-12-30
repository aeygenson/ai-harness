//! Reading and writing the eval's files, with errors that name the file.

use std::fs;
use std::path::Path;

use super::EvalError;

pub(super) fn to_json<T: serde::Serialize>(value: &T) -> Result<String, EvalError> {
    serde_json::to_string_pretty(value).map_err(|e| EvalError::BadPlan(e.to_string()))
}

pub(super) fn read(path: &Path) -> Result<String, EvalError> {
    fs::read_to_string(path).map_err(|source| io_error(path, source))
}

pub(super) fn write(path: &Path, text: &str) -> Result<(), EvalError> {
    fs::write(path, text).map_err(|source| io_error(path, source))
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> EvalError {
    EvalError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub(super) fn broken(path: &Path, why: String) -> EvalError {
    EvalError::Broken {
        path: path.to_path_buf(),
        why,
    }
}

/// Removes `dir` with everything in it; nothing to do when it is not there.
pub(super) fn remove_dir(dir: &Path) -> Result<(), EvalError> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|source| io_error(dir, source))?;
    }
    Ok(())
}
