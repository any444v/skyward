//! The file page's tools that take a while: a file's SHA-256 and a zip
//! extracted beside it, each worked out on its own thread, the runtime
//! taking what each ends with as it goes round.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

/// What a tool ended with.
pub enum Done {
    /// The file at the path, and its sum in hex or why it has none.
    Hash(String, Result<String, String>),
    /// The folder a zip went into, or why it did not, and the folder that
    /// holds it.
    Unzip(Result<String, String>, PathBuf),
}

pub struct Tools {
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl Tools {
    pub fn new() -> Tools {
        let (tx, rx) = mpsc::channel();
        Tools { tx, rx }
    }

    /// What has ended since the last call.
    pub fn done(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }

    pub fn hash(&self, path: String) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let sum = sha256(Path::new(&path)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Done::Hash(path, sum));
        });
    }

    pub fn unzip(&self, path: String) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let zip = PathBuf::from(&path);
            let parent = zip.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
            let into = unzip(&zip, &parent).map(|p| p.display().to_string()).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Done::Unzip(into, parent));
        });
    }
}

/// The SHA-256 of the file at `path`, in hex.
pub fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Extract the zip at `zip` into a new folder in `parent` named after it,
/// numbered where that name is taken; gives the folder.
pub fn unzip(zip: &Path, parent: &Path) -> Result<PathBuf> {
    let stem = zip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "zip".into());
    let into = (1..)
        .map(|n| if n == 1 { parent.join(&stem) } else { parent.join(format!("{stem} ({n})")) })
        .find(|p| !p.exists())
        .expect("some name is free");
    let file = File::open(zip).with_context(|| format!("open {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).with_context(|| format!("read {} as a zip", zip.display()))?;
    fs::create_dir(&into).with_context(|| format!("make {}", into.display()))?;
    // Entries are only ever written inside the folder: a name that would
    // climb out of it is refused by the archive.
    archive.extract(&into).with_context(|| format!("extract {} into {}", zip.display(), into.display()))?;
    Ok(into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_zip_goes_into_a_folder_named_after_it_and_the_next_is_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.zip");
        let mut w = zip::ZipWriter::new(File::create(&path).unwrap());
        w.start_file("a/b.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"hello").unwrap();
        w.finish().unwrap();
        let first = unzip(&path, dir.path()).unwrap();
        assert_eq!(first, dir.path().join("pack"));
        assert_eq!(fs::read_to_string(first.join("a/b.txt")).unwrap(), "hello");
        assert_eq!(unzip(&path, dir.path()).unwrap(), dir.path().join("pack (2)"));
        assert_eq!(sha256(&first.join("a/b.txt")).unwrap(), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    }
}
