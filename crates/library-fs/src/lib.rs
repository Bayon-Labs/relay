//! File-system adapter for the vidpipe core's [`LibraryFiles`] port: measures
//! the Library folder and deletes the files a confirmed cleanup names.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use vidpipe_core::{LibraryError, LibraryFiles};

/// The Library on the local disk.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskLibrary;

impl DiskLibrary {
    pub fn new() -> Self {
        Self
    }
}

impl LibraryFiles for DiskLibrary {
    fn usage(&mut self, folder: &Path) -> Result<u64, LibraryError> {
        match folder_size(folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
            other => other.map_err(|e| LibraryError::new(format!("{}: {e}", folder.display()))),
        }
    }

    fn size(&mut self, file: &Path) -> Option<u64> {
        let metadata = std::fs::symlink_metadata(file).ok()?;
        metadata.is_file().then_some(metadata.len())
    }

    fn delete(&mut self, file: &Path) -> Result<(), LibraryError> {
        match std::fs::remove_file(file) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(LibraryError::new(format!("{}: {error}", file.display())))
            }
            _ => Ok(()),
        }
    }

    fn files(&mut self, folder: &Path) -> Result<Vec<PathBuf>, LibraryError> {
        let entries = match std::fs::read_dir(folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.map_err(|e| LibraryError::new(format!("{}: {e}", folder.display())))?,
        };
        let mut files = Vec::new();
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_file()) {
                files.push(entry.path());
            }
        }
        files.sort();
        Ok(files)
    }
}

/// The bytes of every file under `folder`. Symbolic links aren't followed,
/// so nothing outside the folder is counted.
fn folder_size(folder: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            total += folder_size(&entry.path())?;
        } else if kind.is_file() {
            total += entry.metadata()?.len();
        }
    }
    Ok(total)
}
