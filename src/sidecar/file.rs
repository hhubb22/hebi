use super::{
    Access, Entry, Error, Journal, Locator, MAX_IMAGE, Operation, Permission, Progress,
    ProgressWriter, Receipt, SaveQueue, Scope,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value.kind())
    }
}

/// One bounded journal per scope in a host-provisioned private directory.
/// All handles, including those in other processes, share a stable lock file.
pub struct FileStore {
    path: PathBuf,
    scope: Scope,
}

impl FileStore {
    /// The directory must be dedicated to sidecars, never publication files.
    /// This adapter does not implement encryption or key management.
    pub fn open(directory: impl AsRef<Path>, scope: Scope) -> Result<Self, Error> {
        scope.validate()?;
        let directory = directory.as_ref().canonicalize()?;
        let key = serde_json::to_vec(&scope).map_err(|_| Error::Invalid)?;
        let path = directory.join(format!("{:x}.hebi", Sha256::digest(key)));
        Ok(Self { path, scope })
    }

    pub fn history(&self, access: Access<'_>) -> Result<Vec<Entry>, Error> {
        let _lock = self.lock(access, Permission::Read)?;
        self.load()?.history(access)
    }

    pub fn receipt(
        &self,
        access: Access<'_>,
        operation_id: &str,
    ) -> Result<Option<Receipt>, Error> {
        let _lock = self.lock(access, Permission::Read)?;
        self.load()?.receipt(access, operation_id)
    }

    pub fn queue(&self, access: Access<'_>) -> Result<SaveQueue, Error> {
        let _lock = self.lock(access, Permission::Read)?;
        self.load()?.queue(access)
    }

    pub fn progress(&self, access: Access<'_>) -> Result<Option<Locator>, Error> {
        let _lock = self.lock(access, Permission::Read)?;
        self.load()?.progress(access)
    }

    pub fn start_progress(&self, access: Access<'_>) -> Result<ProgressWriter, Error> {
        self.update(access, Permission::Read, |journal| {
            Ok((journal.start_progress(access)?, true))
        })
    }

    pub fn save_progress(&self, access: Access<'_>, progress: &Progress) -> Result<bool, Error> {
        self.update(access, Permission::Read, |journal| {
            let advanced = journal.save_progress(access, progress)?;
            Ok((advanced, advanced))
        })
    }

    /// On an I/O error publication may have succeeded. Retry the identical
    /// operation, never a replacement operation ID, to reconcile the outcome.
    pub fn commit(&self, access: Access<'_>, operation: Operation) -> Result<Receipt, Error> {
        self.update(access, Permission::Annotate, |journal| {
            let before = journal.entries.len();
            let receipt = journal.apply(access, operation)?;
            Ok((receipt, journal.entries.len() != before))
        })
    }

    fn update<T>(
        &self,
        access: Access<'_>,
        permission: Permission,
        apply: impl FnOnce(&mut Journal) -> Result<(T, bool), Error>,
    ) -> Result<T, Error> {
        let _lock = self.lock(access, permission)?;
        let mut journal = self.load()?;
        let (result, changed) = apply(&mut journal)?;
        if changed {
            self.publish(access, permission, &journal)?;
        }
        // Also retry a directory sync that failed after a successful rename.
        #[cfg(unix)]
        File::open(self.path.parent().unwrap())?.sync_all()?;
        Ok(result)
    }

    fn lock(&self, access: Access<'_>, permission: Permission) -> Result<File, Error> {
        access.check(permission)?;
        // Do not lock the image itself: rename replaces its inode. Open a new
        // handle per call so threads using the same store also serialize.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))?;
        lock.lock()?;
        access.check(permission)?;
        // A dead writer may have left an incomplete image. Never promote it.
        match fs::remove_file(self.path.with_extension("tmp")) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        Ok(lock)
    }

    fn load(&self) -> Result<Journal, Error> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Journal::new(self.scope.clone());
            }
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE as u64 + 1).read_to_end(&mut bytes)?;
        Journal::from_image(&self.scope, &bytes)
    }

    fn publish(
        &self,
        access: Access<'_>,
        permission: Permission,
        journal: &Journal,
    ) -> Result<(), Error> {
        let bytes = journal.image()?;
        let tmp = self.path.with_extension("tmp");
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.write(true).create_new(true).open(&tmp)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            // Close both image handles before replacement on Windows.
            drop(file);
            access.check(permission)?;
            fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}
