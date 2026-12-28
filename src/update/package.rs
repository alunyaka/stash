//! Portable updates are separate from both the running EXE and the library.
//! Keep the Internet zone mark, never overwrite a file and hold a read-only
//! handle from the final hash check through the explicit ShellExecute request.
use super::{http::Client, Release};
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use tempfile::NamedTempFile;
use windows_sys::Win32::{
    Security::Cryptography::{
        BCryptCloseAlgorithmProvider, BCryptHash, BCryptOpenAlgorithmProvider,
        BCRYPT_SHA256_ALGORITHM,
    },
    Storage::FileSystem::{
        GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::WindowsProgramming::DRIVE_FIXED,
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub(super) fn sha256(bytes: &[u8]) -> Result<String> {
    let len = u32::try_from(bytes.len())?;
    let mut hash = [0u8; 32];
    let mut algorithm = null_mut();
    let error = "Не удалось вычислить SHA-256";
    // SAFETY: the provider is closed exactly once after a successful open,
    // with readable input and a 32-byte output for the synchronous SHA-256.
    unsafe {
        ensure!(
            BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, null(), 0) >= 0,
            error
        );
        let status = BCryptHash(
            algorithm,
            null(),
            0,
            bytes.as_ptr(),
            len,
            hash.as_mut_ptr(),
            32,
        );
        BCryptCloseAlgorithmProvider(algorithm, 0);
        ensure!(status >= 0, error);
    }
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn check_folder(folder: &Path) -> Result<()> {
    let bad = "Выберите обычную папку на локальном диске без ссылок";
    let mut parts = folder.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) => letter,
            _ => anyhow::bail!(bad),
        },
        _ => anyhow::bail!(bad),
    };
    ensure!(
        parts.next() == Some(Component::RootDir)
            && parts.all(|part| matches!(part, Component::Normal(_))),
        bad
    );
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    ensure!(unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED, bad);
    let path = folder.to_str().context(bad)?;
    ensure!(!path[2..].contains([':', '"', '\0', '\n', '\r']), bad);
    for parent in folder.ancestors() {
        let meta = fs::symlink_metadata(parent).context(bad)?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            bad
        );
    }
    Ok(())
}

pub(crate) struct Package {
    pub release: Release,
    pub path: PathBuf,
    pub hash: String,
}

fn zone_path(path: &Path) -> PathBuf {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    stream.into()
}

impl Package {
    fn mark(&self) -> String {
        format!(
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://github.com{}\r\n",
            self.release.exe.path
        )
    }

    pub(super) fn download(client: &Client<'_>, release: Release, folder: &Path) -> Result<Self> {
        check_folder(folder)?;
        let dir = folder.join(format!("Stash-{}-win-x64", release.version));
        let path = dir.join(&release.name);
        ensure!(
            path.as_os_str().encode_wide().count() < 248,
            "Выберите папку с более коротким путём"
        );
        let sums = client.asset(&release.sums)?;
        let hash = release.checksum(&sums)?;
        let package = Self {
            release,
            path,
            hash,
        };
        if dir.try_exists()? {
            check_folder(&dir)?;
            if package.path.try_exists()? {
                package
                    .validate()
                    .context("Файл уже есть и не прошёл проверку. Выберите другую папку.")?;
                return Ok(package);
            }
            ensure!(
                fs::read_dir(&dir)?.next().is_none(),
                "Папка этой версии не пуста. Выберите другую."
            );
        }
        let bytes = client.asset(&package.release.exe)?;
        ensure!(
            bytes.starts_with(b"MZ") && sha256(&bytes)? == package.hash,
            "Загрузка не прошла проверку SHA-256. Файл не сохранён."
        );
        client.active()?;
        check_folder(folder)?;
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        check_folder(&dir)?;
        package.stage(&bytes, || client.active())?;
        package.validate()?;
        Ok(package)
    }

    fn stage(&self, bytes: &[u8], active: impl FnOnce() -> Result<()>) -> Result<()> {
        let dir = self.path.parent().context("Нет папки обновления")?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        // Never strip or omit the Internet zone. If the destination cannot
        // retain it, leave the original executable alone and fail closed.
        let mut mark = File::create_new(zone_path(temp.path()))
            .context("Не удалось сохранить метку загрузки Windows. Выберите папку на NTFS.")?;
        mark.write_all(self.mark().as_bytes())?;
        mark.sync_all()?;
        drop(mark);
        active()?;
        drop(
            temp.persist_noclobber(&self.path)
                .context("Не удалось сохранить новую версию. Файлы не перезаписываются.")?,
        );
        Ok(())
    }

    pub fn validate(&self) -> Result<Launch> {
        let dir = self.path.parent().context("Нет папки обновления")?;
        check_folder(dir)?;
        let directory = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        ensure!(
            directory.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Папка обновления изменилась"
        );
        for entry in fs::read_dir(dir)? {
            ensure!(
                entry?.file_name() == self.release.name.as_str(),
                "В папке обновления появились другие файлы. Скачайте версию в новую папку."
            );
        }
        let mut exe = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        let meta = exe.metadata()?;
        ensure!(
            meta.is_file()
                && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && meta.len() == self.release.exe.size as u64,
            "Скачанный файл изменился"
        );
        let mut mark = String::new();
        File::open(zone_path(&self.path))
            .context("Отсутствует метка загрузки Windows")?
            .take(4096)
            .read_to_string(&mut mark)?;
        ensure!(mark == self.mark(), "Метка загрузки Windows изменилась");
        let mut bytes = Vec::with_capacity(self.release.exe.size);
        exe.read_to_end(&mut bytes)?;
        ensure!(
            bytes.starts_with(b"MZ") && sha256(&bytes)? == self.hash,
            "Скачанный файл не прошёл повторную проверку SHA-256"
        );
        Ok(Launch {
            path: self.path.clone(),
            _directory: directory,
            _exe: exe,
        })
    }
}

pub(crate) struct Launch {
    path: PathBuf,
    _directory: File,
    _exe: File,
}

impl Launch {
    // Called after the current tray window and its global shortcuts are gone.
    pub fn open(self) -> Result<()> {
        let path: Vec<_> = self.path.as_os_str().encode_wide().chain([0]).collect();
        let dir: Vec<_> = self
            .path
            .parent()
            .unwrap()
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: the zeroed optional fields of SHELLEXECUTEINFO are null,
        // both strings and locked handles stay alive for synchronous handling.
        // No command string, parameters, elevation or zone-check overrides.
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: windows_sys::core::w!("open"),
            lpFile: path.as_ptr(),
            lpDirectory: dir.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("Windows не запустила {}", self.path.display()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_preserves_zone_and_rejects_replaced_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let bytes = b"MZtestdata";
        let asset = crate::update::Asset {
            path: "/alunyaka/stash/releases/download/v1.0.0/stub.bin".into(),
            size: bytes.len(),
            digest: None,
        };
        let package = Package {
            path: folder.path().join("stub.bin"),
            release: Release {
                version: "1.0.0".into(),
                name: "stub.bin".into(),
                exe: asset.clone(),
                sums: asset,
            },
            hash: sha256(bytes)?,
        };
        assert!(package.stage(bytes, || anyhow::bail!("cancelled")).is_err());
        assert!(!package.path.exists());
        package.stage(bytes, || Ok(()))?;
        assert_eq!(
            fs::read_to_string(zone_path(&package.path))?,
            package.mark()
        );
        let locked = package.validate()?;
        assert!(fs::write(&package.path, b"MZtampered").is_err());
        drop(locked);
        assert!(package.stage(b"MZtampered", || Ok(())).is_err());
        assert_eq!(fs::read(&package.path)?, bytes);
        let other = folder.path().join("extra.txt");
        fs::write(&other, "extra")?;
        assert!(package.validate().is_err());
        fs::remove_file(other)?;
        fs::write(&package.path, b"MZtampered")?;
        assert!(package.validate().is_err());
        Ok(())
    }

    #[test]
    fn native_hash_and_unsafe_directories() {
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        for path in [
            r"relative",
            r"\\server\share\folder",
            r"\\?\C:\folder",
            r"C:\folder\..\data",
        ] {
            assert!(check_folder(Path::new(path)).is_err());
        }
    }
}
