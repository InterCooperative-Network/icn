//! Unix publication for encrypted stores in a trusted, single-writer directory.
//! Atomic replacement does not serialize concurrent read-modify-write operations.
use anyhow::{ensure, Context, Result};
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use tempfile::NamedTempFile;

pub(super) fn publish(path: &Path, contents: &[u8], create_only: bool) -> Result<()> {
    stage(path, create_only, |file| {
        file.write_all(contents)?;
        Ok(())
    })
}

fn existing(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.nlink() == 1,
                "expected a single-link regular file"
            );
            ensure!(meta.mode() & 0o200 != 0, "keystore is read-only");
            Ok(Some(meta))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn stage(
    path: &Path,
    create_only: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = File::open(parent)?;
    let old = existing(path)?;
    ensure!(!create_only || old.is_none(), "keystore already exists");
    let mut tmp = NamedTempFile::new_in(parent)?;
    let staged = tmp.as_file().metadata()?;
    let mode = if let Some(before) = &old {
        // Do not use directory write access to bypass a file write restriction.
        let writable = OpenOptions::new().write(true).open(path)?;
        let meta = writable.metadata()?;
        ensure!(
            meta.dev() == before.dev() && meta.ino() == before.ino(),
            "store changed"
        );
        ensure!(
            before.uid() == staged.uid() && before.gid() == staged.gid(),
            "owner mismatch"
        );
        before.mode() & 0o7700
    } else {
        0o600
    };
    tmp.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    let ready = tmp.as_file().metadata()?;
    ensure!(ready.mode() & 0o7777 == mode, "staged permissions changed");
    if let Some(before) = old {
        let now = existing(path)?.context("keystore disappeared")?;
        ensure!(
            now.dev() == before.dev()
                && now.ino() == before.ino()
                && now.mode() == before.mode()
                && now.uid() == before.uid()
                && now.gid() == before.gid(),
            "keystore changed during write"
        );
        tmp.persist(path).map_err(|err| err.error)?;
    } else {
        tmp.persist_noclobber(path).map_err(|err| err.error)?;
    }
    dir.sync_all()
        .context("keystore published but directory sync failed, check before retrying")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgeKeyStore, KeyStore};

    #[test]
    fn partial_write_keeps_original_identity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("identity.age");
        let password = b"synthetic-only";
        let original = AgeKeyStore::init(&path, password)?;
        let did = original.get_keypair()?.did().clone();
        drop(original);
        let before = fs::read(&path)?;
        let mut injected = false;
        let result = stage(&path, false, |file| {
            file.write_all(b"incomplete")?;
            injected = true;
            anyhow::bail!("injected failure")
        });
        assert!(injected && result.is_err());
        assert!(fs::read(&path)? == before);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        let mut reopened = AgeKeyStore::open(&path)?;
        reopened.unlock(password)?;
        assert_eq!(reopened.get_keypair()?.did(), &did);
        Ok(())
    }

    #[test]
    fn competing_creator_wins_without_being_overwritten() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("store");
        let result = stage(&path, true, |file| {
            file.write_all(b"candidate")?;
            fs::write(&path, b"winner")?;
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path)?, b"winner");
        assert!(publish(&path, b"late", true).is_err());
        assert_eq!(fs::read(&path)?, b"winner");
        Ok(())
    }

    #[test]
    fn replacement_keeps_open_reader_and_refuses_aliases() -> Result<()> {
        use std::io::Read;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("store");
        publish(&path, b"old", true)?;
        let mut reader = File::open(&path)?;
        publish(&path, b"new", false)?;
        let mut previous = Vec::new();
        reader.read_to_end(&mut previous)?;
        assert_eq!(previous, b"old");
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(publish(&link, b"bad", false).is_err());
        fs::hard_link(&path, dir.path().join("hard"))?;
        assert!(publish(&path, b"bad", false).is_err());
        assert_eq!(fs::read(path)?, b"new");
        Ok(())
    }
}
