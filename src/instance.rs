//! A tray window can be activated only after initialization. An OS lock
//! covers the earlier gap, other sessions, and profiles sharing a library.
//! Keep the tiny marker in place: deleting it would race a new lock holder.
use anyhow::{ensure, Context, Result};
use stash::location::Location;
use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
};

fn claim(root: &Path) -> Result<Option<File>> {
    let path = root.join(".stash-writer.lock");
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .attributes(FILE_ATTRIBUTE_HIDDEN)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(&path)
        .with_context(|| format!("Не удалось открыть блокировку хранилища {}", root.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "Некорректная блокировка хранилища"
    );
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

pub struct Writer {
    _profile: File,
    home: PathBuf,
    library: Option<File>,
    pending: Option<File>,
}

impl Writer {
    pub fn acquire(location: &Location) -> Result<Option<Self>> {
        fs::create_dir_all(location.default_dir())?;
        let Some(profile) = claim(location.default_dir())? else {
            return Ok(None);
        };
        let home = location.default_dir().canonicalize()?;
        let root = location.resolve()?.canonicalize()?;
        let library = if root == home {
            None
        } else {
            let Some(lock) = claim(&root)? else {
                return Ok(None);
            };
            Some(lock)
        };
        Ok(Some(Self {
            _profile: profile,
            home,
            library,
            pending: None,
        }))
    }

    pub fn reserve(&mut self, path: &Path) -> Result<()> {
        self.pending = if path.canonicalize()? == self.home {
            None
        } else {
            Some(claim(path)?.context("Папка уже занята другим экземпляром Stash.")?)
        };
        Ok(())
    }

    pub fn finish_move(&mut self, committed: bool) {
        let target = self.pending.take();
        if committed {
            self.library = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stash::store::Store;

    #[test]
    fn exclusive_through_startup_move_rollback_and_return_home() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("home");
        let target = root.path().join("other");
        fs::create_dir(&target)?;
        let profile = Location::new(&dir)?;
        let mut writer = Writer::acquire(&profile)?.unwrap();
        assert!(Writer::acquire(&profile)?.is_none());
        let mut store = Store::open_profile(&profile)?;
        let second = Location::new(&target)?;
        writer.reserve(&target)?;
        assert!(Writer::acquire(&second)?.is_none());
        writer.finish_move(false);
        assert!(Writer::acquire(&second)?.is_some());
        assert!(Writer::acquire(&profile)?.is_none());
        writer.reserve(&target)?;
        store.move_to(&profile, &target)?;
        writer.finish_move(true);
        assert!(Writer::acquire(&second)?.is_none());
        let alias = Location::new(&root.path().join("third"))?;
        alias.save(&target)?;
        assert!(Writer::acquire(&alias)?.is_none());
        writer.reserve(&dir)?;
        store.move_to(&profile, &dir)?;
        writer.finish_move(true);
        assert!(Writer::acquire(&second)?.is_some());
        assert!(Writer::acquire(&profile)?.is_none());
        drop(store);
        drop(writer);
        assert!(Writer::acquire(&profile)?.is_some());
        Ok(())
    }
}
