//! Chrome/Edge Native Messaging, one explicitly requested article per process.
//! The browser owns stdin/stdout. Never open windows or log there in host mode.
#[cfg(windows)]
pub(crate) mod bridge;
#[cfg(windows)]
pub(crate) mod setup;

use crate::{
    article::{self, Article},
    store::{ImportPlan, Store},
};
use anyhow::{ensure, Result};
use stash::location::SourcePrefs;
use std::{
    io::{Read, Write},
    sync::{atomic::AtomicBool, Arc},
};

#[cfg(windows)]
pub(crate) const HOST: &str = "com.stash.clipper";
pub(crate) const ORIGIN: &str = "chrome-extension://edfigockbkgcjaaoblhcfmbkghbbpgcf/";

fn trusted_args(origin: &str, mut rest: impl Iterator<Item = String>) -> bool {
    origin == ORIGIN
        && rest.next().is_none_or(|arg| {
            arg.strip_prefix("--parent-window=")
                .is_some_and(|value| value.parse::<isize>().is_ok())
        })
        && rest.next().is_none()
}

fn read_frame(mut input: impl Read) -> Result<Vec<u8>> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let size = u32::from_le_bytes(header) as usize;
    ensure!(
        (1..=article::MAX_PACKAGE).contains(&size),
        "Invalid frame size"
    );
    let mut bytes = vec![0u8; size];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn write_frame(mut output: impl Write, bytes: &[u8]) -> Result<()> {
    output.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
    output.write_all(bytes)?;
    output.flush()?;
    Ok(())
}

// Only fixed messages cross back into the browser. No database errors, paths,
// content, or information about other entries in the user's library.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Saved,
    Disabled,
    Invalid,
    Busy,
    Failed,
    Unknown,
}

impl Outcome {
    fn reply(self, output: impl Write) -> Result<()> {
        use serde_json::json;
        let error = match self {
            Self::Saved => return write_frame(output, br#"{"ok":true}"#),
            Self::Disabled => "Откройте Stash и подключите Stash Clipper в настройках источников.",
            Self::Invalid => "Не удалось прочитать статью. Проверьте размер и формат содержимого.",
            Self::Busy => "Хранилище Stash занято. Повторите после завершения операции.",
            Self::Failed => {
                "Статья не сохранена. Проверьте доступность хранилища и место на диске."
            }
            Self::Unknown => {
                "Нет подтверждения от Stash. Проверьте заметки перед повторной отправкой."
            }
        };
        let result = json!({"ok": false, "uncertain": self == Self::Unknown, "error": error});
        write_frame(output, &serde_json::to_vec(&result)?)
    }
}

fn decode(bytes: &[u8]) -> Result<Article> {
    article::decode(bytes, &AtomicBool::new(false))
}

pub(crate) fn plan(db: &Store, mut article: Article, prefs: SourcePrefs) -> Result<ImportPlan> {
    if !prefs.window {
        article.source.app.clear();
        article.source.title.clear();
    }
    if !prefs.url {
        article.source.url.clear();
    }
    db.plan_article(Arc::new(article.draft), article.source, article.tokens)
}

fn save_closed(location: &stash::location::Location, article: Article) -> Result<()> {
    let mut db = Store::open_profile(location)?;
    plan(&db, article, location.source_prefs())?
        .stage(&AtomicBool::new(false))?
        .commit(&mut db, None)?;
    Ok(())
}

#[cfg(windows)]
fn deliver(bytes: Vec<u8>) -> Outcome {
    use crate::instance::Writer;
    let Ok(location) = setup::registered_location() else {
        return Outcome::Disabled;
    };
    match Writer::acquire(&location) {
        Ok(Some(_writer)) => {
            // With no UI instance the host owns the same exclusive writer
            // lock through staging and commit. Do not start a second UI.
            let Ok(article) = decode(&bytes) else {
                return Outcome::Invalid;
            };
            drop(bytes);
            if save_closed(&location, article).is_ok() {
                Outcome::Saved
            } else {
                Outcome::Failed
            }
        }
        Ok(None) => bridge::forward(bytes),
        Err(_) => Outcome::Failed,
    }
}

#[cfg(windows)]
pub(crate) fn serve_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        return false;
    };
    let origin = first.to_string_lossy();
    if !origin.starts_with("chrome-extension:") {
        return false;
    }
    let outcome = if trusted_args(&origin, args.map(|s| s.to_string_lossy().into_owned())) {
        match read_frame(std::io::stdin().lock()) {
            Ok(bytes) => deliver(bytes),
            Err(_) => Outcome::Invalid,
        }
    } else {
        Outcome::Disabled
    };
    let _ = outcome.reply(std::io::stdout().lock());
    true
}

#[cfg(test)]
mod tests;
