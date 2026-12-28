//! Windows file drops carry paths, not separate display names. Give each
//! exported attachment an isolated copy, never a link into the private store.
use crate::store::{valid_file_name, Attachment};
use anyhow::{ensure, Context, Result};
use std::{fs, io, path::PathBuf};

pub(crate) struct Export {
    _directory: tempfile::TempDir,
    pub paths: Vec<PathBuf>,
}

impl Export {
    pub fn prepare(files: &[Attachment]) -> Result<Self> {
        let dir = tempfile::Builder::new().prefix("Stash-").tempdir()?;
        let mut paths = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            valid_file_name(&file.name)?;
            let meta = fs::symlink_metadata(&file.path)?;
            ensure!(
                meta.is_file() && meta.len() == file.size,
                "Вложение изменилось"
            );
            // Two notes or two attachments can legitimately share a filename.
            let slot = dir.path().join(index.to_string());
            fs::create_dir(&slot)?;
            let path = slot.join(&file.name);
            let size = io::copy(
                &mut fs::File::open(&file.path)?,
                &mut fs::File::create_new(&path)?,
            )
            .with_context(|| format!("Не удалось подготовить «{}»", file.name))?;
            ensure!(
                size == file.size,
                "Не удалось полностью скопировать вложение"
            );
            paths.push(path);
        }
        Ok(Self {
            _directory: dir,
            paths,
        })
    }
}

// Windows may read a file later, at paste time. A user can also paste a
// file back into Stash and then copy another note before saving that draft.
#[cfg(windows)]
thread_local! {
    static CLIPBOARD: std::cell::RefCell<Vec<Export>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(windows)]
pub(crate) fn copy_files(files: &[Attachment]) -> Result<()> {
    let export = Export::prepare(files)?;
    arboard::Clipboard::new()?.set().file_list(&export.paths)?;
    CLIPBOARD.with_borrow_mut(|copies| copies.push(export));
    Ok(())
}

#[cfg(windows)]
pub(crate) fn retire_copies(held: impl Fn(&std::path::Path) -> bool) {
    CLIPBOARD.with_borrow_mut(|copies| {
        if copies.len() > 1 {
            let latest = copies.pop().unwrap();
            copies.retain(|copy| copy.paths.iter().any(|path| held(path)));
            copies.push(latest);
        }
    });
}

#[cfg(windows)]
pub(crate) fn clear() {
    CLIPBOARD.with_borrow_mut(Vec::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_receives_named_isolated_copies_and_cannot_escape_the_staging_area() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("1.log");
        fs::write(&path, b"content")?;
        let mut file = Attachment {
            path,
            name: "Отчёт.log".into(),
            size: 7,
            width_pct: None,
        };
        let export = Export::prepare(&[file.clone(), file.clone()])?;
        let out = export.paths[0].clone();
        assert_eq!(out.file_name().unwrap(), "Отчёт.log");
        assert_ne!(out, export.paths[1]);
        fs::write(&out, b"changed")?;
        assert_eq!(fs::read(&file.path)?, b"content");
        assert_eq!(fs::read(&export.paths[1])?, b"content");
        drop(export);
        assert!(!out.exists());
        file.name = "../outside.log".into();
        assert!(Export::prepare(&[file]).is_err());
        Ok(())
    }
}
