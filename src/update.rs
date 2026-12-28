//! Release metadata is untrusted. Only stable versions of this repository,
//! expected asset names and GitHub's HTTPS release CDN are accepted.
#[cfg(windows)]
mod controller;
#[cfg(windows)]
mod http;
#[cfg(windows)]
mod package;
#[cfg(windows)]
pub(crate) use controller::{State, Updates};

use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;

const OWNER: &str = "alunyaka";
const REPOSITORY: &str = "stash";
const MAX_EXE: usize = 64 * 1024 * 1024;
const MAX_SUMS: usize = 16 * 1024;
const SUMS: &str = "SHA256SUMS.txt";

#[derive(Clone, Debug)]
struct Asset {
    path: String,
    size: usize,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Release {
    pub version: String,
    pub name: String,
    exe: Asset,
    sums: Asset,
}

fn version(text: &str) -> Result<[u32; 3]> {
    let bad = "Неверный номер версии Stash";
    let mut parts = text.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next().context(bad)?;
        ensure!(
            !part.is_empty()
                && part.bytes().all(|c| c.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0')),
            bad
        );
        *n = part.parse().context(bad)?;
    }
    ensure!(parts.next().is_none(), bad);
    Ok(numbers)
}

fn github_path(url: &str, expected_suffix: &str) -> Result<String> {
    let bad = "Ссылка на релиз не принадлежит Stash";
    let path = url.strip_prefix("https://github.com/").context(bad)?;
    let mut parts = path.splitn(3, '/');
    ensure!(
        parts.next().context(bad)?.eq_ignore_ascii_case(OWNER)
            && parts.next().context(bad)?.eq_ignore_ascii_case(REPOSITORY)
            && parts.next() == Some(expected_suffix),
        bad
    );
    Ok(format!("/{path}"))
}

fn digest(s: &str) -> Result<String> {
    ensure!(
        s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()),
        "Некорректная контрольная сумма SHA-256"
    );
    Ok(s.to_ascii_lowercase())
}

fn asset(data: &Value, tag: &str, name: &str, limit: usize) -> Result<Asset> {
    let mut matches = data["assets"]
        .as_array()
        .context("Нет файлов релиза")?
        .iter()
        .filter(|item| item["name"].as_str() == Some(name));
    let item = matches
        .next()
        .with_context(|| format!("В релизе отсутствует {name}"))?;
    ensure!(
        matches.next().is_none() && item["state"] == "uploaded",
        "Ошибка публикации {name}"
    );
    let size = item["size"].as_u64().context("Не указан размер файла")?;
    ensure!(
        size > 0 && size <= limit as u64,
        "Недопустимый размер файла {name}"
    );
    let path = github_path(
        item["browser_download_url"].as_str().unwrap_or_default(),
        &format!("releases/download/{tag}/{name}"),
    )?;
    let hash = if item["digest"].is_null() {
        None
    } else {
        let value = item["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .context("Ожидался SHA-256 от GitHub")?;
        Some(digest(value)?)
    };
    Ok(Asset {
        path,
        size: size as usize,
        digest: hash,
    })
}

fn latest(data: &[u8], current: &str) -> Result<Option<Release>> {
    let data: Value = serde_json::from_slice(data).context("Не удалось прочитать ответ GitHub")?;
    ensure!(
        data["draft"] == false && data["prerelease"] == false,
        "Релиз не является стабильным"
    );
    let tag = data["tag_name"].as_str().context("Нет версии релиза")?;
    let next = tag.strip_prefix('v').context("Неверное имя релиза")?;
    let number = version(next)?;
    github_path(
        data["html_url"].as_str().unwrap_or_default(),
        &format!("releases/tag/{tag}"),
    )?;
    if number <= version(current)? {
        return Ok(None);
    }
    let name = format!("Stash-{next}-win-x64.exe");
    Ok(Some(Release {
        exe: asset(&data, tag, &name, MAX_EXE)?,
        sums: asset(&data, tag, SUMS, MAX_SUMS)?,
        name,
        version: next.to_owned(),
    }))
}

impl Release {
    fn checksum(&self, sums: &[u8]) -> Result<String> {
        ensure!(
            sums.len() == self.sums.size,
            "Неполный файл контрольных сумм"
        );
        let text = std::str::from_utf8(sums).context("Не удалось прочитать SHA256SUMS.txt")?;
        let mut values = text.lines().filter_map(|line| {
            let (hash, name) = line.split_once("  ")?;
            (name == self.name).then_some(hash)
        });
        let value = digest(values.next().context("Нет контрольной суммы для EXE")?)?;
        ensure!(values.next().is_none(), "Неоднозначная контрольная сумма");
        if let Some(api) = &self.exe.digest {
            ensure!(
                api == &value,
                "Суммы SHA-256 в GitHub и SHA256SUMS.txt расходятся"
            );
        }
        Ok(value)
    }
}

// Release asset requests may redirect once. Never send a request to an
// authority supplied by a response without validating the complete authority.
fn cdn(url: &str) -> Result<(&str, &str)> {
    let Some(rest) = url.strip_prefix("https://") else {
        bail!("GitHub перенаправил запрос за пределы HTTPS")
    };
    let (host, path) = rest
        .split_once('/')
        .context("Некорректный адрес загрузки")?;
    ensure!(
        matches!(
            host,
            "release-assets.githubusercontent.com"
                | "objects.githubusercontent.com"
                | "github-releases.githubusercontent.com"
        ) && !path.is_empty()
            && !path.starts_with('/')
            && path
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'#')),
        "Неожиданный адрес загрузки GitHub"
    );
    Ok((host, &rest[host.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const EXE: &str = "Stash-1.10.0-win-x64.exe";

    fn metadata() -> Value {
        let asset = |name: &str, size: usize| {
            json!({
                "name":name,"size":size,"state":"uploaded",
                "browser_download_url":format!("https://github.com/alunyaka/Stash/releases/download/v1.10.0/{name}")
            })
        };
        json!({"tag_name":"v1.10.0","draft":false,"prerelease":false,
          "html_url":"https://github.com/alunyaka/stash/releases/tag/v1.10.0",
          "assets":[asset(EXE,10),asset(SUMS,64+2+EXE.len()+1)]})
    }

    #[test]
    fn official_newer_stable_release_only() {
        let meta = metadata().to_string();
        let r = latest(meta.as_bytes(), "1.9.9").unwrap().unwrap();
        assert_eq!(r.version, "1.10.0");
        assert_eq!(r.name, EXE);
        assert!(r.exe.path.starts_with("/alunyaka/Stash/releases/download/"));
        assert_eq!(r.exe.size, 10);
        assert!(latest(meta.as_bytes(), "1.10.0").unwrap().is_none());
        assert!(latest(meta.as_bytes(), "2.0.0").unwrap().is_none());
        for v in [
            "1.0",
            "1.2.3-beta",
            "1.2.03",
            "+1.0.0",
            "0.1.0/../x",
            "0.1.0.0",
            "1.2.3\n",
        ] {
            assert!(version(v).is_err());
        }
        for (field, val) in [
            ("tag_name", json!("v0.1.0/../../a")),
            ("draft", json!(true)),
            ("prerelease", json!(true)),
            (
                "html_url",
                json!("https://github.com/example/stash/releases/tag/v1.10.0"),
            ),
        ] {
            let mut m = metadata();
            m[field] = val;
            assert!(latest(m.to_string().as_bytes(), "1.0.0").is_err());
        }
        for (field, val) in [
            ("size", json!(MAX_EXE + 1)),
            ("name", json!("stash.exe")),
            ("state", json!("new")),
            (
                "browser_download_url",
                json!("https://example.com/evil.exe"),
            ),
        ] {
            let mut m = metadata();
            m["assets"][0][field] = val;
            assert!(latest(m.to_string().as_bytes(), "1.0.0").is_err());
        }
    }

    #[test]
    fn checksums_must_match_exactly_and_agree_with_api() {
        let mut release = latest(metadata().to_string().as_bytes(), "1.0.0")
            .unwrap()
            .unwrap();
        let hash = "a".repeat(64);
        let sums = format!("{hash}  {EXE}\n");
        assert_eq!(release.checksum(sums.as_bytes()).unwrap(), hash);
        release.exe.digest = Some("b".repeat(64));
        assert!(release.checksum(sums.as_bytes()).is_err());
        release.exe.digest = Some(hash);
        assert!(release
            .checksum(sums.replace(".exe", ".zip").as_bytes())
            .is_err());
        assert!(release.checksum(sums.replace('a', "X").as_bytes()).is_err());
        let duplicate = sums.repeat(2);
        release.sums.size = duplicate.len();
        assert!(release.checksum(duplicate.as_bytes()).is_err());
    }

    #[test]
    fn reject_other_redirect_authorities() {
        assert_eq!(
            cdn("https://release-assets.githubusercontent.com/x?sig=ok")
                .unwrap()
                .1,
            "/x?sig=ok"
        );
        for bad in [
            "http://objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com.evil.example/x",
            "https://objects.githubusercontent.com@example.com/x",
            "https://github.com/x",
            "https://objects.githubusercontent.com//other",
            "https://objects.githubusercontent.com/a\r\nb",
        ] {
            assert!(cdn(bad).is_err());
        }
    }
}
