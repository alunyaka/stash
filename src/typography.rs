//! Three independent typefaces. Profiles contain family names, never font paths.
use anyhow::{ensure, Result};
use std::ops::RangeInclusive;

pub const INTERFACE: RangeInclusive<u8> = 13..=17;
pub const NOTE: RangeInclusive<u8> = 12..=28;
pub const CODE: RangeInclusive<u8> = 11..=26;

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub family: String,
    pub size: u8,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Smoothing {
    #[cfg(windows)]
    #[default]
    ClearType,
    Standard,
    #[cfg_attr(not(windows), default)]
    Soft,
    Dense,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub interface: Choice,
    pub note: Choice,
    pub code: Choice,
    pub smoothing: Smoothing,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            interface: Choice {
                family: "Inter".into(),
                size: 15,
            },
            note: Choice {
                family: "Inter".into(),
                size: 16,
            },
            code: Choice {
                family: "Hack".into(),
                size: 14,
            },
            smoothing: Smoothing::default(),
        }
    }
}

impl Fonts {
    pub(crate) fn decode(value: &str) -> Option<Self> {
        let mut lines = value.lines();
        let mut read = |name, range: RangeInclusive<u8>| {
            let line = lines.next()?.strip_prefix(name)?;
            let (size, family) = line.split_once('\t')?;
            let size = size.parse().ok()?;
            (range.contains(&size)
                && !family.trim().is_empty()
                && family.len() <= 128
                && !family.chars().any(char::is_control))
            .then(|| Choice {
                family: family.into(),
                size,
            })
        };
        let fonts = Self {
            interface: read("interface=", INTERFACE)?,
            note: read("note=", NOTE)?,
            code: read("code=", CODE)?,
            smoothing: match lines.next()? {
                #[cfg(windows)]
                "smoothing=cleartype" => Smoothing::ClearType,
                // A Windows profile can travel with the library. Keep its three faces.
                #[cfg(not(windows))]
                "smoothing=cleartype" => Smoothing::Soft,
                "smoothing=standard" => Smoothing::Standard,
                "smoothing=soft" => Smoothing::Soft,
                "smoothing=dense" => Smoothing::Dense,
                _ => return None,
            },
        };
        lines.next().is_none().then_some(fonts)
    }

    pub(crate) fn encode(&self) -> Result<String> {
        let mut text = String::new();
        for (key, item) in [
            ("interface", &self.interface),
            ("note", &self.note),
            ("code", &self.code),
        ] {
            text.push_str(&format!("{key}={}\t{}\n", item.size, item.family));
        }
        text.push_str(match self.smoothing {
            #[cfg(windows)]
            Smoothing::ClearType => "smoothing=cleartype",
            Smoothing::Standard => "smoothing=standard",
            Smoothing::Soft => "smoothing=soft",
            Smoothing::Dense => "smoothing=dense",
        });
        ensure!(
            Self::decode(&text).as_ref() == Some(self),
            "Проверьте название и размер шрифта"
        );
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::Location;

    #[test]
    fn windows_profile_preserves_faces_and_uses_supported_smoothing() {
        let text =
            "interface=16\tSegoe UI\nnote=22\tGeorgia\ncode=13\tConsolas\nsmoothing=cleartype";
        let prefs = Fonts::decode(text).unwrap();
        assert_eq!(prefs.interface.family, "Segoe UI");
        assert_eq!(prefs.note.size, 22);
        assert_eq!(prefs.code.family, "Consolas");
        assert_eq!(prefs.smoothing, Smoothing::default());
        #[cfg(windows)]
        {
            assert_eq!(prefs.smoothing, Smoothing::ClearType);
            assert_eq!(prefs.encode().unwrap(), text);
        }
        #[cfg(not(windows))]
        assert_eq!(prefs.smoothing, Smoothing::Soft);
    }

    #[test]
    fn existing_smoothing_choices_survive_the_new_default() {
        for (name, mode) in [
            ("standard", Smoothing::Standard),
            ("soft", Smoothing::Soft),
            ("dense", Smoothing::Dense),
        ] {
            let text =
                format!("interface=15\tInter\nnote=16\tInter\ncode=14\tHack\nsmoothing={name}");
            let prefs = Fonts::decode(&text).unwrap();
            assert_eq!(prefs.smoothing, mode);
            assert_eq!(prefs.encode().unwrap(), text);
        }
    }

    #[test]
    fn fonts_are_independent_and_bad_input_does_not_replace_saved_choices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = Location::new(dir.path())?;
        let mut prefs = profile.fonts();
        assert_eq!(prefs, Fonts::default());
        prefs.note.family = "Семейство 1".into();
        prefs.note.size = 24;
        prefs.interface.size = 17;
        prefs.code.size = 13;
        prefs.smoothing = Smoothing::Dense;
        profile.save_fonts(&prefs)?;
        let mut broken = prefs.clone();
        broken.interface.size = 50;
        assert!(profile.save_fonts(&broken).is_err());
        broken = prefs.clone();
        broken.code.family = "a\nx".into();
        assert!(profile.save_fonts(&broken).is_err());
        assert_eq!(profile.fonts(), prefs);
        std::fs::write(dir.path().join("fonts.txt"), "broken")?;
        assert_eq!(profile.fonts(), Fonts::default());
        Ok(())
    }
}
