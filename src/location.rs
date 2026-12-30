//! A profile always keeps its storage pointer in its original directory.
use crate::hotkeys::Bindings;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const DEFAULT_QUICK_MINUTES: u32 = 30;
pub const MAX_QUICK_MINUTES: u32 = 24 * 60;

const MAX_POINTER_BYTES: usize = 128 * 1024;

fn valid_path(line: &str) -> bool {
    Path::new(line).is_absolute() && !line.contains(['\0', '\n', '\r'])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupPolicy {
    pub enabled: bool,
    pub hours: u32,
    pub keep: usize,
}

impl Default for BackupPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            hours: 24,
            keep: 7,
        }
    }
}

impl BackupPolicy {
    pub const MAX_HOURS: u32 = 720;
    pub const MAX_KEEP: usize = 100;

    fn valid(self) -> bool {
        (1..=Self::MAX_HOURS).contains(&self.hours) && (1..=Self::MAX_KEEP).contains(&self.keep)
    }
}

/// Only an explicit profile setting enables network access at startup.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub enum UpdatePolicy {
    #[default]
    Manual,
    Check,
    Download(PathBuf),
}

/// Per-profile, never inferred from metadata in an imported library.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct SourcePrefs {
    pub window: bool,
    pub url: bool,
    pub files: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskCounter {
    Hidden,
    #[default]
    Overdue,
    BySection,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarCounters {
    pub entries: bool,
    pub tags: bool,
    pub snippets: bool,
    pub tasks: TaskCounter,
    pub files: bool,
    pub archive: bool,
    pub trash: bool,
}

#[derive(Debug, Clone)]
pub struct Location {
    default_dir: PathBuf,
}

impl Location {
    pub fn from_env() -> Result<Self> {
        if let Some(dir) = env::var_os("STASH_DIR").filter(|s| !s.is_empty()) {
            return Self::new(Path::new(&dir));
        }
        #[cfg(windows)]
        let (base, suffix) = ("LOCALAPPDATA", "Stash");
        #[cfg(not(windows))]
        let (base, suffix) = ("HOME", ".local/share/stash");
        let dir = env::var_os(base)
            .filter(|s| !s.is_empty())
            .context("Укажите папку для данных в STASH_DIR")?;
        Self::new(&Path::new(&dir).join(suffix))
    }

    pub fn new(default_dir: &Path) -> Result<Self> {
        let default_dir = std::path::absolute(default_dir).with_context(|| {
            format!(
                "Не удалось определить путь к профилю {}",
                default_dir.display()
            )
        })?;
        Ok(Self { default_dir })
    }

    pub fn default_dir(&self) -> &Path {
        &self.default_dir
    }

    fn pointer(&self) -> PathBuf {
        self.default_dir.join("storage.txt")
    }

    pub fn resolve(&self) -> Result<PathBuf> {
        Ok(self.selected()?.unwrap_or_else(|| self.default_dir.clone()))
    }

    /// Only a *missing* pointer means first run or an existing unmoved store.
    /// An unavailable selected store must never silently become a new empty one.
    pub(crate) fn selected(&self) -> Result<Option<PathBuf>> {
        let pointer = self.pointer();
        let metadata = match fs::symlink_metadata(&pointer) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => {
                result.with_context(|| format!("Не удалось проверить {}", pointer.display()))?
            }
        };
        ensure!(
            metadata.is_file() && metadata.len() <= MAX_POINTER_BYTES as u64,
            "Некорректный файл настроек {}",
            pointer.display()
        );
        let data = fs::read_to_string(&pointer)
            .with_context(|| format!("Не удалось прочитать {}", pointer.display()))?;
        let line = data
            .strip_suffix("\r\n")
            .or_else(|| data.strip_suffix('\n'))
            .unwrap_or(&data);
        ensure!(
            valid_path(line),
            "В {} должен быть один абсолютный путь к хранилищу",
            pointer.display()
        );
        let target = PathBuf::from(line);
        check_store(&target)?;
        Ok(Some(target))
    }

    /// Commit only after the destination has been populated. The temporary file
    /// and storage.txt are on the same volume, including when moving back home.
    pub fn save(&self, target: &Path) -> Result<()> {
        let path = target
            .to_str()
            .filter(|s| valid_path(s) && s.len() < MAX_POINTER_BYTES)
            .with_context(|| format!("Некорректный путь к хранилищу {}", target.display()))?;
        check_store(target)?;
        self.write_setting(&self.pointer(), path)
    }

    // Appearance belongs to the profile even when the library is on another disk.
    // Invalid preferences must never prevent access to notes.
    pub fn theme_id(&self) -> Option<String> {
        let mut id = String::new();
        fs::File::open(self.default_dir.join("theme.txt"))
            .ok()?
            .take(65)
            .read_to_string(&mut id)
            .ok()?;
        (id.len() <= 64).then(|| id.trim().to_owned())
    }

    pub fn save_theme(&self, id: &str) -> Result<()> {
        ensure!(
            !id.is_empty()
                && id.len() < 64
                && id.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'),
            "Неизвестная тема"
        );
        self.write_setting(&self.default_dir.join("theme.txt"), id)
    }

    pub fn fonts(&self) -> crate::typography::Fonts {
        let mut buf = String::new();
        fs::File::open(self.default_dir.join("fonts.txt"))
            .ok()
            .and_then(|f| f.take(1024).read_to_string(&mut buf).ok())
            .and_then(|_| crate::typography::Fonts::decode(&buf))
            .unwrap_or_default()
    }

    pub fn save_fonts(&self, fonts: &crate::typography::Fonts) -> Result<()> {
        self.write_setting(&self.default_dir.join("fonts.txt"), &fonts.encode()?)
    }

    pub fn backup_policy(&self) -> BackupPolicy {
        let read = || -> Option<BackupPolicy> {
            let path = self.default_dir.join("backups.txt");
            let info = fs::symlink_metadata(&path).ok()?;
            if !info.is_file() || info.len() > 64 {
                return None;
            }
            let text = fs::read_to_string(path).ok()?;
            let mut fields = text.split_whitespace();
            let plan = BackupPolicy {
                enabled: fields.next()?.parse().ok()?,
                hours: fields.next()?.parse().ok()?,
                keep: fields.next()?.parse().ok()?,
            };
            (fields.next().is_none() && plan.valid()).then_some(plan)
        };
        read().unwrap_or_default()
    }

    pub fn save_backup_policy(&self, plan: BackupPolicy) -> Result<()> {
        ensure!(plan.valid(), "Некорректный интервал или число копий.");
        self.write_setting(
            &self.default_dir.join("backups.txt"),
            &format!("{} {} {}", plan.enabled, plan.hours, plan.keep),
        )
    }

    pub fn update_policy(&self) -> UpdatePolicy {
        let read = || -> Option<UpdatePolicy> {
            let path = self.default_dir.join("updates.txt");
            let info = fs::symlink_metadata(&path).ok()?;
            if !info.is_file() || info.len() > MAX_POINTER_BYTES as u64 {
                return None;
            }
            let data = fs::read_to_string(path).ok()?;
            let value = data.trim_end_matches(['\r', '\n']);
            if value == "check" {
                return Some(UpdatePolicy::Check);
            }
            let folder = value.strip_prefix("download ")?;
            valid_path(folder).then(|| UpdatePolicy::Download(folder.into()))
        };
        read().unwrap_or_default()
    }

    pub fn save_update_policy(&self, policy: &UpdatePolicy) -> Result<()> {
        let value = match policy {
            UpdatePolicy::Manual => "manual".to_owned(),
            UpdatePolicy::Check => "check".to_owned(),
            UpdatePolicy::Download(path) => {
                let folder = path
                    .to_str()
                    .filter(|s| valid_path(s) && s.len() + 12 < MAX_POINTER_BYTES)
                    .context("Выберите локальную папку для обновлений")?;
                format!("download {folder}")
            }
        };
        self.write_setting(&self.default_dir.join("updates.txt"), &value)
    }

    /// Missing, unreadable and malformed preferences all fail closed.
    pub fn source_prefs(&self) -> SourcePrefs {
        let read = || -> Option<SourcePrefs> {
            let path = self.default_dir.join("sources.txt");
            let info = fs::symlink_metadata(&path).ok()?;
            if !info.is_file() || info.len() > 64 {
                return None;
            }
            let mut data = String::new();
            fs::File::open(path)
                .ok()?
                .take(65)
                .read_to_string(&mut data)
                .ok()?;
            let mut fields = data.split_ascii_whitespace();
            let prefs = SourcePrefs {
                window: fields.next()?.parse().ok()?,
                url: fields.next()?.parse().ok()?,
                files: fields.next()?.parse().ok()?,
            };
            (data.len() <= 64 && fields.next().is_none()).then_some(prefs)
        };
        read().unwrap_or_default()
    }

    pub fn save_source_prefs(&self, prefs: SourcePrefs) -> Result<()> {
        self.write_setting(
            &self.default_dir.join("sources.txt"),
            &format!("{} {} {}", prefs.window, prefs.url, prefs.files),
        )
    }

    pub fn quick_minutes(&self) -> u32 {
        let read = || {
            let mut value = String::new();
            fs::File::open(self.default_dir.join("quick-minutes.txt"))
                .ok()?
                .take(17)
                .read_to_string(&mut value)
                .ok()?;
            (value.len() <= 16)
                .then(|| value.trim().parse().ok())
                .flatten()
        };
        read()
            .filter(|&v| v <= MAX_QUICK_MINUTES)
            .unwrap_or(DEFAULT_QUICK_MINUTES)
    }

    pub fn save_quick_minutes(&self, minutes: u32) -> Result<()> {
        ensure!(
            minutes <= MAX_QUICK_MINUTES,
            "Укажите время от 0 до 1440 минут"
        );
        self.write_setting(
            &self.default_dir.join("quick-minutes.txt"),
            &minutes.to_string(),
        )
    }

    pub fn compact_list(&self) -> bool {
        fs::read_to_string(self.default_dir.join("density.txt"))
            .is_ok_and(|s| s.trim() == "compact")
    }

    pub fn save_compact_list(&self, compact: bool) -> Result<()> {
        self.write_setting(
            &self.default_dir.join("density.txt"),
            if compact { "compact" } else { "normal" },
        )
    }

    pub fn sidebar_counters(&self) -> SidebarCounters {
        let read = || {
            let mut buf = String::new();
            fs::File::open(self.default_dir.join("sidebar-counters.json"))
                .ok()?
                .take(1025)
                .read_to_string(&mut buf)
                .ok()?;
            (buf.len() <= 1024).then_some(())?;
            serde_json::from_str(&buf).ok()
        };
        read().unwrap_or_default()
    }

    pub fn save_sidebar_counters(&self, counters: SidebarCounters) -> Result<()> {
        self.write_setting(
            &self.default_dir.join("sidebar-counters.json"),
            &serde_json::to_string(&counters)?,
        )
    }

    pub fn sidebar_sections(&self) -> u8 {
        fs::read_to_string(self.default_dir.join("sidebar.txt"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_default()
    }

    pub fn save_sidebar_sections(&self, folded: u8) -> Result<()> {
        self.write_setting(&self.default_dir.join("sidebar.txt"), &folded.to_string())
    }

    // Widths are logical pixels. Zero lets that panel adapt to the window.
    pub fn panel_widths(&self) -> [f32; 2] {
        let load = || {
            let mut value = String::new();
            fs::File::open(self.default_dir.join("panels.txt"))
                .ok()?
                .take(65)
                .read_to_string(&mut value)
                .ok()?;
            let (sidebar, results) = value.trim().split_once(' ')?;
            let widths: [f32; 2] = [sidebar.parse().ok()?, results.parse().ok()?];
            (value.len() <= 64 && widths.iter().all(|n| n.is_finite() && *n >= 0.))
                .then_some(widths)
        };
        load().unwrap_or_default()
    }

    pub fn save_panel_widths(&self, widths: [f32; 2]) -> Result<()> {
        ensure!(
            widths.iter().all(|n| n.is_finite() && *n >= 0.),
            "Неверная ширина панели"
        );
        self.write_setting(
            &self.default_dir.join("panels.txt"),
            &format!("{} {}", widths[0], widths[1]),
        )
    }

    pub fn hotkeys(&self) -> Result<Bindings> {
        let file = match fs::File::open(self.default_dir.join("hotkeys.txt")) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Bindings::default()),
            result => result?,
        };
        let mut text = String::new();
        file.take(257).read_to_string(&mut text)?;
        ensure!(text.len() <= 256, "Слишком большой файл hotkeys.txt");
        Bindings::decode(&text)
    }

    pub fn save_hotkeys(&self, keys: Bindings) -> Result<()> {
        self.write_setting(&self.default_dir.join("hotkeys.txt"), &keys.encode()?)
    }

    fn write_setting(&self, pointer: &Path, value: &str) -> Result<()> {
        let write = || -> io::Result<()> {
            fs::create_dir_all(&self.default_dir)?;
            let mut file = NamedTempFile::new_in(&self.default_dir)?;
            writeln!(file, "{value}")?;
            file.as_file().sync_all()?;
            file.persist(pointer)?;
            Ok(())
        };
        write().with_context(|| format!("Не удалось сохранить настройки в {}", pointer.display()))
    }
}

fn check_store(target: &Path) -> Result<()> {
    for folder in [target.to_owned(), target.join("attachments")] {
        fs::read_dir(&folder).with_context(|| format!("Недоступна папка {}", folder.display()))?;
    }
    let db = target.join("stash.sqlite3");
    let meta = fs::metadata(&db).with_context(|| format!("Недоступна база {}", db.display()))?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "Повреждён файл базы {}",
        db.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_collection_is_off_unless_explicitly_configured() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let location = Location::new(dir.path())?;
        let path = dir.path().join("sources.txt");
        assert_eq!(location.source_prefs(), SourcePrefs::default());
        assert!(!path.exists());
        for bits in 0..8 {
            let prefs = SourcePrefs {
                window: bits & 1 != 0,
                url: bits & 2 != 0,
                files: bits & 4 != 0,
            };
            location.save_source_prefs(prefs)?;
            assert_eq!(Location::new(dir.path())?.source_prefs(), prefs);
        }
        for content in [
            "true",
            "true false",
            "true invalid false",
            "true true true 1",
            &"true true true ".repeat(9),
        ] {
            fs::write(&path, content)?;
            assert_eq!(location.source_prefs(), SourcePrefs::default());
        }
        Ok(())
    }

    #[test]
    fn backup_schedule_is_opt_in_atomic_and_bounded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let location = Location::new(dir.path())?;
        assert!(!location.backup_policy().enabled);
        let plan = BackupPolicy {
            enabled: true,
            hours: 6,
            keep: 3,
        };
        location.save_backup_policy(plan)?;
        assert_eq!(location.backup_policy(), plan);
        assert!(location
            .save_backup_policy(BackupPolicy { keep: 0, ..plan })
            .is_err());
        assert_eq!(location.backup_policy(), plan);
        for bad in ["true 0 0", "true 9999 1", "true 24 500", "true 1 4 broken"] {
            fs::write(dir.path().join("backups.txt"), bad)?;
            assert!(!location.backup_policy().enabled);
        }
        Ok(())
    }

    fn populate(dir: &Path) -> Result<()> {
        fs::create_dir_all(dir.join("attachments"))?;
        fs::write(dir.join("stash.sqlite3"), b"test data")?;
        Ok(())
    }

    #[test]
    fn update_network_access_requires_explicit_opt_in() -> Result<()> {
        let home = tempfile::tempdir()?;
        let location = Location::new(home.path())?;
        assert_eq!(location.update_policy(), UpdatePolicy::Manual);
        for bad in ["yes", "check\npath", "download relative", "download "] {
            fs::write(home.path().join("updates.txt"), bad)?;
            assert_eq!(location.update_policy(), UpdatePolicy::Manual);
        }
        for policy in [
            UpdatePolicy::Check,
            UpdatePolicy::Download(home.path().join("Свежая версия")),
            UpdatePolicy::Manual,
        ] {
            location.save_update_policy(&policy)?;
            assert_eq!(location.update_policy(), policy);
        }
        Ok(())
    }

    #[test]
    fn quick_note_timeout_defaults_to_half_an_hour_and_can_be_disabled() -> Result<()> {
        let root = tempfile::tempdir()?;
        let profile = Location::new(root.path())?;
        assert_eq!(profile.quick_minutes(), 30);
        for minutes in [0, 45, 1440] {
            profile.save_quick_minutes(minutes)?;
            assert_eq!(Location::new(root.path())?.quick_minutes(), minutes);
        }
        assert!(profile.save_quick_minutes(1441).is_err());
        for bad in ["", "-1", "1441", "invalid", "1                  2"] {
            fs::write(root.path().join("quick-minutes.txt"), bad)?;
            assert_eq!(profile.quick_minutes(), 30);
        }
        Ok(())
    }

    #[test]
    fn sidebar_counters_default_to_overdue_only_and_survive_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let profile = Location::new(root.path())?;
        let defaults = SidebarCounters::default();
        assert_eq!(profile.sidebar_counters(), defaults);
        assert_eq!(defaults.tasks, TaskCounter::Overdue);
        assert!(!defaults.entries && !defaults.tags && !defaults.snippets);
        assert!(!defaults.files && !defaults.archive && !defaults.trash);
        for tasks in [
            TaskCounter::Hidden,
            TaskCounter::BySection,
            TaskCounter::Overdue,
        ] {
            let prefs = SidebarCounters {
                entries: true,
                tasks,
                files: true,
                trash: true,
                ..defaults
            };
            profile.save_sidebar_counters(prefs)?;
            assert_eq!(Location::new(root.path())?.sidebar_counters(), prefs);
        }
        let path = root.path().join("sidebar-counters.json");
        for bad in [
            r#"{"tasks":"wrong"}"#,
            r#"{"trash":"yes"}"#,
            &" ".repeat(1100),
        ] {
            fs::write(&path, bad)?;
            assert_eq!(profile.sidebar_counters(), defaults);
        }
        fs::write(path, r#"{"tags":true}"#)?;
        assert_eq!(
            profile.sidebar_counters(),
            SidebarCounters {
                tags: true,
                ..defaults
            }
        );
        Ok(())
    }

    #[test]
    fn panel_preferences_round_trip_and_invalid_settings_use_automatic_widths() -> Result<()> {
        let root = tempfile::tempdir()?;
        let profile = Location::new(root.path())?;
        assert_eq!(profile.panel_widths(), [0., 0.]);
        profile.save_panel_widths([195.5, 300.])?;
        assert_eq!(Location::new(root.path())?.panel_widths(), [195.5, 300.]);
        assert!(profile.save_panel_widths([f32::NAN, 220.]).is_err());
        for bad in ["NaN 220", "300 inf", "-2 300", "200", "180 220 75"] {
            fs::write(root.path().join("panels.txt"), bad)?;
            assert_eq!(profile.panel_widths(), [0., 0.]);
        }
        Ok(())
    }

    #[test]
    fn remembers_changes_including_return_to_default() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let default = tmp.path().join("Профиль");
        let profile = Location::new(&default)?;
        assert_eq!(profile.resolve()?, default);
        assert!(!default.exists());
        let moved = tmp.path().join("Мои записи");
        populate(&moved)?;
        profile.save(&moved)?;
        assert_eq!(Location::new(&default)?.resolve()?, moved);
        assert_eq!(profile.default_dir(), default);

        populate(&default)?;
        profile.save(&default)?;
        assert_eq!(Location::new(&default)?.resolve()?, default);
        assert!(profile.pointer().is_file());
        fs::remove_file(default.join("stash.sqlite3"))?;
        assert!(profile.resolve().is_err());
        Ok(())
    }

    #[test]
    fn corrupt_pointer_never_falls_back_to_default() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let profile = Location::new(tmp.path())?;
        populate(tmp.path())?;
        for bad in [b"".as_slice(), b"relative", b"\xff", b"/one\n/two"] {
            fs::write(profile.pointer(), bad)?;
            let err = profile.resolve().unwrap_err();
            assert!(err.to_string().contains("storage.txt"));
        }
        Ok(())
    }

    #[test]
    fn failed_change_preserves_pointer_and_missing_data_is_not_recreated() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let profile = Location::new(tmp.path())?;
        let target = tmp.path().join("data");
        populate(&target)?;
        profile.save(&target)?;
        let old = fs::read(profile.pointer())?;
        assert!(profile.save(&tmp.path().join("missing")).is_err());
        assert_eq!(fs::read(profile.pointer())?, old);
        let files = target.join("attachments");
        fs::remove_dir(&files)?;
        assert!(profile
            .resolve()
            .unwrap_err()
            .to_string()
            .contains("attachments"));
        assert!(!files.exists());
        fs::remove_dir_all(&target)?;
        assert!(profile.resolve().is_err());
        assert!(!target.exists());
        Ok(())
    }
}
