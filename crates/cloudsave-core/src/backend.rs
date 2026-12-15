use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::config::Target;
use crate::webdav::WebdavBackend;
use crate::{BackupFile, TransferControl};

/// `Sync` allows the sync engine to run a bounded pool of transfers over one backend.
pub trait Backend: Sync {
    fn list(&self) -> io::Result<Vec<BackupFile>>;
    /// Read the files directly in a target directory for a delta sync.
    fn list_files(&self, parent: &Path, control: &TransferControl) -> io::Result<Vec<BackupFile>> {
        control.checkpoint()?;
        Ok(self
            .list()?
            .into_iter()
            .filter(|file| file.path.parent() == Some(parent))
            .collect())
    }
    fn download(&self, rel: &Path, writer: &mut dyn Write) -> io::Result<u64>;
    fn test_connection(&self) -> io::Result<()>;
    fn mkdirs(&self, rel: &Path) -> io::Result<()>;
    fn put(&self, rel: &Path, file: File, size: u64) -> io::Result<u64> {
        self.put_controlled(rel, Box::new(file), size, &TransferControl::default())
    }
    /// The body is usually wrapped in a hashing reader by the caller; byte
    /// measurement binds to the transfer started for `rel`.
    fn put_controlled(
        &self,
        rel: &Path,
        body: Box<dyn Read + Send>,
        size: u64,
        control: &TransferControl,
    ) -> io::Result<u64>;
    fn delete(&self, rel: &Path) -> io::Result<()>;
    /// List all files in a specific managed folder, with paths relative to the endpoint.
    fn list_folder(
        &self,
        _rel: &Path,
        _control: &TransferControl,
    ) -> io::Result<Option<Vec<BackupFile>>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Ordnerentfernung wird nicht unterstützt",
        ))
    }
    fn delete_folder(&self, _rel: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Ordnerentfernung wird nicht unterstützt",
        ))
    }
}

struct DigestWriter<'a, 'b> {
    file: &'a mut dyn Write,
    hash: blake3::Hasher,
    transfer: &'a crate::progress::FileTransfer<'b>,
}
impl Write for DigestWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.transfer.check_cancelled()?;
        let written = self.file.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.transfer.wrote(written);
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Stream a restore or verification through the same cancellable digest writer.
/// A fresh transfer and digest are created for every retry.
pub(crate) fn download_hashed(
    backend: &dyn Backend,
    path: &Path,
    size: Option<u64>,
    output: &mut dyn Write,
    control: &TransferControl,
) -> io::Result<(u64, String)> {
    let transfer = control.begin_file(path, size);
    let mut writer = DigestWriter {
        file: output,
        hash: blake3::Hasher::new(),
        transfer: &transfer,
    };
    let written = backend.download(path, &mut writer)?;
    control.check_cancelled()?;
    Ok((written, writer.hash.finalize().to_hex().to_string()))
}

pub struct LocalBackend {
    root: PathBuf,
}

impl LocalBackend {
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }
}

impl Backend for LocalBackend {
    fn list(&self) -> io::Result<Vec<BackupFile>> {
        let mut files = Vec::new();
        for entry in walkdir::WalkDir::new(&self.root).follow_links(false) {
            let entry = entry.map_err(io::Error::other)?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(&self.root)
                .map_err(io::Error::other)?
                .to_path_buf();
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".cloudsave-upload-")
                && entry.file_name().to_string_lossy().ends_with(".part")
            {
                continue;
            }
            files.push(BackupFile {
                path: relative,
                size: Some(entry.metadata().map_err(io::Error::other)?.len()),
            });
        }
        Ok(files)
    }

    fn list_files(&self, parent: &Path, control: &TransferControl) -> io::Result<Vec<BackupFile>> {
        let entries = if parent.as_os_str().is_empty() {
            fs::read_dir(&self.root)
        } else {
            crate::restore::safe_path(&self.root, parent, false).and_then(fs::read_dir)
        };
        let entries = match entries {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            result => result?,
        };
        let mut files = Vec::new();
        for entry in entries {
            control.checkpoint()?;
            let entry = entry?;
            if entry.file_type()?.is_file() {
                files.push(BackupFile {
                    path: parent.join(entry.file_name()),
                    size: Some(entry.metadata()?.len()),
                });
            }
        }
        Ok(files)
    }

    fn download(&self, rel: &Path, writer: &mut dyn Write) -> io::Result<u64> {
        let path = crate::restore::safe_path(&self.root, rel, false)?;
        io::copy(&mut File::open(path)?, writer)
    }

    fn test_connection(&self) -> io::Result<()> {
        // NamedTempFile exclusively creates a random path and cleans up on errors too.
        let mut tmp = tempfile::Builder::new()
            .prefix(".cloudsave-test-")
            .tempfile_in(&self.root)?;
        tmp.write_all(b"ok")?;
        tmp.as_file().sync_all()?;
        tmp.close()?;
        Ok(())
    }

    fn mkdirs(&self, rel: &Path) -> io::Result<()> {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(())
    }

    fn put_controlled(
        &self,
        rel: &Path,
        body: Box<dyn Read + Send>,
        size: u64,
        control: &TransferControl,
    ) -> io::Result<u64> {
        control.check_cancelled()?;
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let parent = p
            .parent()
            .ok_or_else(|| io::Error::other("Ziel hat keinen Elternordner"))?;
        let mut out = tempfile::Builder::new()
            .prefix(".cloudsave-upload-")
            .suffix(".part")
            .tempfile_in(parent)?;
        let written = io::copy(&mut control.reader_for(rel, body, true), &mut out)?;
        if written != size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Quelldatei hat sich während des Uploads verändert",
            ));
        }
        out.as_file().sync_all()?;
        control.check_cancelled()?;
        out.persist(&p).map_err(|error| error.error)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(written)
    }

    fn delete(&self, rel: &Path) -> io::Result<()> {
        let p = self.root.join(rel);
        if p.exists() {
            fs::remove_file(&p)?;
        }
        Ok(())
    }

    fn list_folder(
        &self,
        rel: &Path,
        control: &TransferControl,
    ) -> io::Result<Option<Vec<BackupFile>>> {
        let path = crate::restore::safe_path(&self.root, rel, false)?;
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(info) if info.is_dir() => {}
            Ok(_) => return Err(io::Error::other("Sicherungspfad ist kein Ordner")),
            Err(error) => return Err(error),
        }
        let mut files = Vec::new();
        for entry in walkdir::WalkDir::new(&path).follow_links(false) {
            control.checkpoint()?;
            let entry = entry.map_err(io::Error::other)?;
            if entry.file_type().is_dir() {
                continue;
            }
            if !entry.file_type().is_file() {
                return Err(io::Error::other(
                    "Sicherungsordner enthält einen Symlink oder eine Spezialdatei",
                ));
            }
            files.push(BackupFile {
                path: rel.join(entry.path().strip_prefix(&path).map_err(io::Error::other)?),
                size: Some(entry.metadata().map_err(io::Error::other)?.len()),
            });
        }
        Ok(Some(files))
    }

    fn delete_folder(&self, rel: &Path) -> io::Result<()> {
        let path = crate::restore::safe_path(&self.root, rel, false)?;
        match fs::remove_dir_all(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub fn backend_for(target: &Target) -> crate::Result<Box<dyn Backend>> {
    match target {
        Target::Local { path } => Ok(Box::new(LocalBackend::new(path.clone())?)),
        Target::Webdav { url, user } => {
            let password = crate::secrets::load_password(url, user)?.ok_or_else(|| crate::Error("Kein Passwort im Schlüsselbund gefunden. Zugangsdaten bitte erneut einrichten.".into()))?;
            Ok(Box::new(WebdavBackend::new(url, user, &password)?))
        }
    }
}
