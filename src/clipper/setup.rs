//! A single per-user Chrome/Edge host. The registry points at the profile,
//! not at the movable library. Only the settings button creates a registration.
use super::{HOST, ORIGIN};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use stash::location::Location;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use tempfile::NamedTempFile;
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        RegDeleteKeyW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    },
};

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

// Each browser owns a branch. Only touch the default value of our own host.
fn read(key: &str) -> io::Result<Option<PathBuf>> {
    let mut value = vec![0u16; 32768];
    let mut bytes = (value.len() * 2) as u32;
    // SAFETY: null selects the default value. RegGetValueW writes at most
    // 'bytes' to our UTF-16 buffer and ensures a terminating NUL for REG_SZ.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            null(),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            let end = value.iter().position(|c| *c == 0).unwrap_or(value.len());
            Ok(Some(OsString::from_wide(&value[..end]).into()))
        }
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn write(key: &str, value: Option<&Path>) -> io::Result<()> {
    let key = wide(key);
    // SAFETY: the key and the optional REG_SZ include their trailing NUL,
    // and remain valid for the synchronous registry calls.
    let result = unsafe {
        if let Some(path) = value {
            let data = wide(path);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                null(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr())
        }
    };
    match result {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if value.is_none() => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn manifest(location: &Location) -> PathBuf {
    location.default_dir().join(format!("{HOST}.json"))
}

fn description(exe: &Path) -> Result<Value> {
    let exe = exe.to_str().context("Путь к Stash должен быть в Юникоде")?;
    Ok(json!({
        "name": HOST,
        "description": "Stash Clipper",
        "path": exe,
        "type": "stdio",
        "allowed_origins": [ORIGIN]
    }))
}

fn write_manifest(path: &Path, exe: &Path) -> Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().context("Не найдена папка профиля")?)?;
    serde_json::to_writer(&mut temp, &description(exe)?)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

// Recognize only our own schema. A malformed or more permissive manifest
// must never authorize imports, even if it has our expected filename.
fn installed_exe(path: &Path) -> Option<PathBuf> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > 256 * 1024 {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let exe = PathBuf::from(manifest["path"].as_str()?);
    (exe.is_absolute() && manifest == description(&exe).ok()?).then_some(exe)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Off,
    Connected,
    Incomplete,
    OtherProfile,
}

struct Host {
    keys: [String; 2],
    exe: PathBuf,
}

impl Host {
    fn current() -> Result<Self> {
        Ok(Self {
            keys: [r"Google\Chrome", r"Microsoft\Edge"]
                .map(|browser| format!(r"Software\{browser}\NativeMessagingHosts\{HOST}")),
            exe: env::current_exe()?,
        })
    }

    fn entries(&self) -> Result<[Option<PathBuf>; 2]> {
        Ok([read(&self.keys[0])?, read(&self.keys[1])?])
    }

    fn status(&self, location: &Location) -> Result<Status> {
        let path = manifest(location);
        let entries = self.entries()?;
        if entries.iter().flatten().any(|p| p != &path) {
            return Ok(Status::OtherProfile);
        }
        if entries.iter().all(Option::is_none) && !path.try_exists()? {
            return Ok(Status::Off);
        }
        Ok(
            if entries.iter().all(Option::is_some)
                && installed_exe(&path).as_ref() == Some(&self.exe)
            {
                Status::Connected
            } else {
                Status::Incomplete
            },
        )
    }

    fn registered_location(&self) -> Result<Location> {
        let error = "Подключите Stash Clipper в настройках источников Stash";
        let [chrome, edge] = self.entries()?;
        let path = chrome.context(error)?;
        ensure!(path.is_absolute() && Some(&path) == edge.as_ref(), error);
        let location = Location::new(path.parent().context(error)?)?;
        ensure!(
            manifest(&location) == path && installed_exe(&path).as_ref() == Some(&self.exe),
            error
        );
        Ok(location)
    }

    fn connect(&self, location: &Location) -> Result<()> {
        let path = manifest(location);
        let previous = self.entries()?;
        let install = || -> Result<()> {
            for key in &self.keys {
                write(key, Some(&path)).context("Не удалось зарегистрировать Stash в Windows")?;
            }
            write_manifest(&path, &self.exe).context("Не удалось сохранить подключение в профиле")
        };
        if let Err(err) = install() {
            for (key, old) in self.keys.iter().zip(previous) {
                if read(key).ok().flatten().as_ref() == Some(&path) {
                    let _ = write(key, old.as_deref());
                }
            }
            return Err(err);
        }
        Ok(())
    }

    fn disconnect(&self, location: &Location) -> Result<()> {
        let path = manifest(location);
        // A different portable profile may have taken over in the meantime.
        for key in &self.keys {
            if read(key)?.as_ref() == Some(&path) {
                write(key, None).context("Не удалось удалить регистрацию Stash в Windows")?;
            }
        }
        if path.try_exists()? {
            fs::remove_file(path).context("Не удалось удалить подключение из профиля")?;
        }
        Ok(())
    }

    fn refresh(&self, location: &Location) -> Result<()> {
        let path = manifest(location);
        if self.entries()?.iter().all(|p| p.as_ref() == Some(&path))
            && installed_exe(&path).is_some_and(|exe| exe != self.exe)
        {
            write_manifest(&path, &self.exe)?;
        }
        Ok(())
    }
}

pub(crate) fn status(location: &Location) -> Status {
    Host::current()
        .and_then(|host| host.status(location))
        .unwrap_or(Status::Incomplete)
}

pub(crate) fn enabled(location: &Location) -> bool {
    status(location) == Status::Connected
}

pub(crate) fn registered_location() -> Result<Location> {
    Host::current()?.registered_location()
}

pub(crate) fn connect(location: &Location) -> Result<()> {
    Host::current()?.connect(location)
}

pub(crate) fn disconnect(location: &Location) -> Result<()> {
    Host::current()?.disconnect(location)
}

pub(crate) fn refresh(location: &Location) {
    if let Ok(host) = Host::current() {
        // A failed refresh leaves the connection disabled and repairable in Settings.
        let _ = host.refresh(location);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Never use either browser's real NativeMessagingHosts branch in tests.
    struct Fixture(Host);

    impl Fixture {
        fn new() -> Self {
            let token = getrandom::u64().unwrap();
            Self(Host {
                keys: ["A", "B"]
                    .map(|suffix| format!(r"Software\StashClipperTest-{token}-{suffix}")),
                exe: PathBuf::from(r"C:\Статьи для чтения\Stash.exe"),
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for key in &self.0.keys {
                let _ = write(key, None);
            }
        }
    }

    #[test]
    fn explicit_per_profile_registration_survives_exe_move_and_disconnects() -> Result<()> {
        let dir = tempfile::Builder::new().prefix("Статьи ").tempdir()?;
        let location = Location::new(dir.path())?;
        let path = manifest(&location);
        let host = &mut Fixture::new().0;
        host.refresh(&location)?;
        assert_eq!(host.status(&location)?, Status::Off);
        assert!(!path.exists());
        assert!(host.registered_location().is_err());
        host.connect(&location)?;
        assert_eq!(host.entries()?, [Some(path.clone()), Some(path.clone())]);
        assert_eq!(host.status(&location)?, Status::Connected);
        assert_eq!(
            host.registered_location()?.default_dir(),
            location.default_dir()
        );
        let data: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(data["name"], HOST);
        assert_eq!(data["type"], "stdio");
        assert_eq!(data["allowed_origins"], json!([ORIGIN]));
        host.exe = PathBuf::from(r"C:\Apps\Stash-0.3.3-win-x64.exe");
        assert!(host.registered_location().is_err());
        host.refresh(&location)?;
        assert_eq!(installed_exe(&path), Some(host.exe.clone()));
        assert_eq!(host.status(&location)?, Status::Connected);
        host.disconnect(&location)?;
        host.refresh(&location)?;
        assert!(!path.exists());
        assert_eq!(host.entries()?, [None, None]);
        assert_eq!(host.status(&location)?, Status::Off);
        Ok(())
    }

    #[test]
    fn incomplete_or_modified_registration_requires_explicit_repair() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let location = Location::new(dir.path())?;
        let path = manifest(&location);
        let host = &Fixture::new().0;
        host.connect(&location)?;
        let mut changed = description(&host.exe)?;
        changed["allowed_origins"] = json!([ORIGIN, "chrome-extension://other/"]);
        fs::write(&path, serde_json::to_vec(&changed)?)?;
        host.refresh(&location)?;
        assert_eq!(host.status(&location)?, Status::Incomplete);
        assert!(host.registered_location().is_err());
        host.connect(&location)?;
        write(&host.keys[1], None)?;
        host.refresh(&location)?;
        assert_eq!(host.status(&location)?, Status::Incomplete);
        assert!(host.registered_location().is_err());
        host.connect(&location)?;
        assert_eq!(host.status(&location)?, Status::Connected);
        Ok(())
    }

    #[test]
    fn failed_setup_rolls_back_and_old_profile_never_claims_another() -> Result<()> {
        let old = tempfile::tempdir()?;
        let new = tempfile::tempdir()?;
        let a = Location::new(old.path())?;
        let b = Location::new(new.path())?;
        let host = &Fixture::new().0;
        host.connect(&a)?;
        fs::create_dir(manifest(&b))?;
        assert!(host.connect(&b).is_err());
        assert_eq!(host.registered_location()?.default_dir(), a.default_dir());
        fs::remove_dir(manifest(&b))?;
        host.connect(&b)?;
        assert_eq!(host.status(&a)?, Status::OtherProfile);
        host.refresh(&a)?;
        host.disconnect(&a)?;
        assert_eq!(host.registered_location()?.default_dir(), b.default_dir());
        host.disconnect(&b)?;
        Ok(())
    }
}
