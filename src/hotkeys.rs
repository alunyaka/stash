//! Profile shortcuts. Use Windows virtual keys, independent of the current text layout.
pub mod registry;
use anyhow::{bail, ensure, Context, Result};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Compose,
    Search,
    Capture,
}

pub const COMMANDS: [Command; 3] = [Command::Compose, Command::Search, Command::Capture];

impl Command {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compose => "Быстрая запись",
            Self::Search => "Быстрый поиск",
            Self::Capture => "Скопировать и сохранить",
        }
    }

    pub fn default_chord(self) -> Chord {
        let key = match self {
            Self::Compose => b' ',
            Self::Search => b'F',
            Self::Capture => b'C',
        };
        Chord { modifiers: 3, key }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Compose => "compose",
            Self::Search => "search",
            Self::Capture => "capture",
        }
    }
}

// MOD_ALT = 1, MOD_CONTROL = 2, MOD_SHIFT = 4. Require two modifiers to
// leave single-modifier shortcuts (especially the injected Ctrl+C) alone.
pub const MODIFIERS: [(u8, &str); 4] = [
    (3, "Ctrl+Alt"),
    (6, "Ctrl+Shift"),
    (5, "Alt+Shift"),
    (7, "Ctrl+Alt+Shift"),
];

pub fn keys() -> impl Iterator<Item = u8> {
    // F12 is reserved for the debugger.
    std::iter::once(b' ')
        .chain(b'A'..=b'Z')
        .chain(b'0'..=b'9')
        .chain(0x70..=0x7a)
}

pub fn key_name(key: u8) -> String {
    match key {
        b' ' => "Space".into(),
        0x70..=0x7a => format!("F{}", key - 0x70 + 1),
        _ => char::from(key).to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub modifiers: u8,
    pub key: u8,
}

impl Chord {
    pub fn prefix(self) -> &'static str {
        MODIFIERS
            .iter()
            .find(|(bits, _)| *bits == self.modifiers)
            .map_or("?", |&(_, name)| name)
    }

    // One id per combination, not per action. Swapping two actions
    // needs no Win32 calls. All ids are below 0xc000.
    pub fn id(self) -> usize {
        usize::from(self.modifiers) << 8 | usize::from(self.key)
    }

    fn parse(value: &str) -> Result<Self> {
        let (prefix, suffix) = value.rsplit_once('+').context("Нужно сочетание клавиш")?;
        let (modifiers, _) = MODIFIERS
            .into_iter()
            .find(|(_, s)| *s == prefix)
            .context("Недопустимые модификаторы")?;
        let key = keys()
            .find(|&vk| key_name(vk) == suffix)
            .context("Недопустимая клавиша")?;
        Ok(Self { modifiers, key })
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.prefix(), key_name(self.key))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bindings(pub [Option<Chord>; 3]);

impl Default for Bindings {
    fn default() -> Self {
        Self(COMMANDS.map(|cmd| Some(cmd.default_chord())))
    }
}

impl Bindings {
    pub const OFF: Self = Self([None; 3]);

    pub fn get(self, command: Command) -> Option<Chord> {
        self.0[command as usize]
    }

    pub fn enabled(self) -> impl Iterator<Item = (Command, Chord)> {
        COMMANDS
            .into_iter()
            .filter_map(move |cmd| Some((cmd, self.get(cmd)?)))
    }

    pub fn validate(self) -> Result<()> {
        for (cmd, chord) in self.enabled() {
            ensure!(
                MODIFIERS.iter().any(|&(bits, _)| bits == chord.modifiers)
                    && keys().any(|key| key == chord.key),
                "Недопустимое сочетание для «{}»",
                cmd.label()
            );
            if let Some((other, _)) = self
                .enabled()
                .find(|&(other, key)| other != cmd && key == chord)
            {
                bail!(
                    "{chord} назначено дважды — «{}» и «{}».",
                    cmd.label(),
                    other.label()
                );
            }
        }
        Ok(())
    }

    pub(crate) fn encode(self) -> Result<String> {
        self.validate()?;
        Ok(COMMANDS
            .map(|cmd| {
                let value = self
                    .get(cmd)
                    .map_or_else(|| "off".into(), |key| key.to_string());
                format!("{}={value}", cmd.name())
            })
            .join("\n"))
    }

    pub(crate) fn decode(text: &str) -> Result<Self> {
        let mut result = Self::OFF;
        let mut lines = text.lines();
        for cmd in COMMANDS {
            let (name, value) = lines
                .next()
                .and_then(|line| line.split_once('='))
                .context("Неполный список сочетаний")?;
            ensure!(name == cmd.name(), "Ожидалось поле {}", cmd.name());
            if value != "off" {
                result.0[cmd as usize] = Some(Chord::parse(value).context(cmd.label())?);
            }
        }
        ensure!(lines.next().is_none(), "Лишние данные в списке сочетаний");
        result.validate()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
