//! Index local fonts once, retaining only the files and collection indices for
//! eligible families. Profile values are family names and never file paths.
use eframe::egui::FontData;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use ttf_parser::{name_id, Face as Parsed};

#[derive(Clone, Debug)]
pub(super) struct Face {
    pub family: String,
    pub mono: bool,
    pub ui_safe: bool,
    regular: Source,
    bold: Option<Source>,
}

#[derive(Clone, Debug)]
struct Source {
    path: PathBuf,
    index: u32,
    mono: bool,
    ui_safe: bool,
    score: (u16, u16),
}

impl Face {
    pub fn load(&self, bold: bool) -> Option<FontData> {
        let source = if bold {
            self.bold.as_ref()?
        } else {
            &self.regular
        };
        let bytes = read(&source.path)?;
        // The user may have uninstalled or replaced the file during this session.
        // Never pass an invalid face to egui, which expects parsing to succeed.
        let face = Parsed::parse(&bytes, source.index).ok()?;
        if family(&face)? != self.family || (self.ui_safe && !ui_safe(&face)) {
            return None;
        }
        let mut data = FontData::from_owned(bytes);
        data.index = source.index;
        Some(data)
    }
}

pub(super) fn scan() -> Vec<Face> {
    catalog().to_vec()
}

pub(super) fn resolve(family: &str) -> Option<Face> {
    catalog().iter().find(|f| f.family == family).cloned()
}

fn catalog() -> &'static [Face] {
    static CATALOG: OnceLock<Vec<Face>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut dirs = Vec::new();
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("LOCALAPPDATA") {
                dirs.push(PathBuf::from(root).join(r"Microsoft\Windows\Fonts"));
            }
            if let Some(root) =
                std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot"))
            {
                dirs.push(PathBuf::from(root).join("Fonts"));
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(root) = std::env::var_os("HOME") {
                let root = PathBuf::from(root);
                dirs.push(root.join(".local/share/fonts"));
                dirs.push(root.join(".fonts"));
            }
            dirs.push(PathBuf::from("/usr/local/share/fonts"));
            dirs.push(PathBuf::from("/usr/share/fonts"));
        }
        discover(&dirs)
    })
}

fn files(dir: &Path, depth: u8, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            files(&path, depth - 1, paths);
        } else if kind.is_file()
            && path.extension().is_some_and(|ext| {
                ["ttf", "ttc", "otf", "otc"]
                    .iter()
                    .any(|suffix| ext.eq_ignore_ascii_case(suffix))
            })
        {
            paths.push(path);
        }
    }
}

fn read(path: &Path) -> Option<Vec<u8>> {
    const MAX: u64 = 24 * 1024 * 1024;
    let file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if !(1..=MAX).contains(&size) {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == size).then_some(bytes)
}

fn family(face: &Parsed<'_>) -> Option<String> {
    if face.is_italic() || face.is_oblique() || face.ascender() <= face.descender() {
        return None;
    }
    // Exclude symbol fonts, bitmap-only faces, and families which cannot
    // display the Russian interface without falling back on every line.
    face.glyph_bounding_box(face.glyph_index('Я')?)?;
    if !('А'..='я')
        .chain("ёЁAaZz09".chars())
        .all(|ch| face.glyph_index(ch).is_some())
    {
        return None;
    }
    let name = face
        .names()
        .into_iter()
        .filter(|n| {
            n.is_unicode() && matches!(n.name_id, name_id::TYPOGRAPHIC_FAMILY | name_id::FAMILY)
        })
        .min_by_key(|n| {
            (
                n.name_id != name_id::TYPOGRAPHIC_FAMILY,
                n.language_id != 0x409,
            )
        })?
        .to_string()?;
    let name = name.trim();
    (!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

fn ui_safe(face: &Parsed<'_>) -> bool {
    // Private-use glyphs are common in programming fonts. Only actual
    // conflicts with Stash icons should disable the interface choice.
    use egui_phosphor::regular::*;
    #[rustfmt::skip]
    const UI: &[&str] = &[
        ARROWS_MERGE, ARROW_BEND_DOWN_LEFT, ARROW_BEND_DOWN_RIGHT, ARROW_BEND_UP_LEFT, ARROW_COUNTER_CLOCKWISE,
        ARROW_DOWN, ARROW_LEFT, ARROW_LINE_DOWN, ARROW_UP, ARROW_UP_RIGHT, CALENDAR_CHECK,
        CARET_DOUBLE_LEFT, CARET_DOUBLE_RIGHT, CARET_DOWN, CARET_UP, CARET_LEFT, CARET_RIGHT, CHECK, CHECK_SQUARE, CHECK_SQUARE_OFFSET,
        CLIPBOARD, COPY, CORNERS_OUT, FILE, FOLDER_OPEN, FOLDER_SIMPLE, HASH, IMAGES,
        IMAGES_SQUARE, IMAGE_BROKEN, TEXT_AA, MINUS, NOTE, PENCIL, PLUS, PROHIBIT, PUSH_PIN_SLASH,
        RESIZE, SHAPES, SIDEBAR, SLIDERS_HORIZONTAL, STACK, TAG_SIMPLE, TRASH, X,
    ];
    UI.iter()
        .copied()
        .chain(super::icon_catalog::SYMBOLS.iter().map(|s| s.glyph))
        .flat_map(str::chars)
        .all(|ch| face.glyph_index(ch).is_none())
}

fn discover(dirs: &[PathBuf]) -> Vec<Face> {
    #[derive(Default)]
    struct Pair {
        regular: Option<Source>,
        bold: Option<Source>,
    }
    let mut families = BTreeMap::<String, Pair>::new();
    let mut paths = Vec::new();
    for dir in dirs {
        paths.clear();
        files(dir, 5, &mut paths);
        paths.sort();
        for path in &paths {
            let Some(bytes) = read(path) else { continue };
            for index in 0..ttf_parser::fonts_in_collection(&bytes).unwrap_or(1).min(64) {
                let Ok(face) = Parsed::parse(&bytes, index) else {
                    continue;
                };
                let Some(name) = family(&face) else { continue };
                let pair = families.entry(name).or_default();
                let weight = face.weight().to_number();
                let (slot, preferred) = match weight {
                    300..=500 => (&mut pair.regular, 400),
                    550..=750 => (&mut pair.bold, 600),
                    _ => continue,
                };
                let score = (
                    face.width().to_number().abs_diff(5),
                    weight.abs_diff(preferred),
                );
                if slot.as_ref().is_none_or(|old| score < old.score) {
                    *slot = Some(Source {
                        path: path.clone(),
                        index,
                        score,
                        mono: face.is_monospaced(),
                        ui_safe: ui_safe(&face),
                    });
                }
            }
        }
    }
    let mut faces: Vec<_> = families
        .into_iter()
        .filter_map(|(family, pair)| {
            let regular = pair.regular?;
            let bold = pair.bold.filter(|b| !regular.ui_safe || b.ui_safe);
            Some(Face {
                family,
                mono: regular.mono,
                ui_safe: regular.ui_safe,
                regular,
                bold,
            })
        })
        .collect();
    faces.sort_by_cached_key(|f| f.family.to_lowercase());
    faces
}

#[cfg(test)]
mod tests {
    use super::*;
    const REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
    const SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");

    #[test]
    fn names_and_weights_come_from_font_metadata_and_load_rechecks_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        fs::create_dir(&user).unwrap();
        fs::write(user.join("heading.ttf"), SEMIBOLD).unwrap();
        fs::write(user.join("malformed.otf"), b"oops").unwrap();
        fs::write(user.join("example.bin"), REGULAR).unwrap();
        // A lone semibold file is not suitable for the entire interface.
        assert!(discover(&[dir.path().into()]).is_empty());
        let regular = dir.path().join("renamed.TTF");
        fs::write(&regular, REGULAR).unwrap();
        let families = discover(&[dir.path().into()]);
        assert_eq!(families.len(), 1);
        let font = &families[0];
        assert_eq!(font.family, "Inter");
        assert!(font.ui_safe && !font.mono);
        assert_eq!(font.load(true).unwrap().font.as_ref(), SEMIBOLD);
        assert_eq!(font.load(false).unwrap().font.as_ref(), REGULAR);
        fs::write(regular, b"not a font").unwrap();
        assert!(font.load(false).is_none());
    }

    #[test]
    fn programming_fonts_and_icon_fonts_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let icons = egui_phosphor::Variant::Regular.font_bytes();
        assert!(!ui_safe(&Parsed::parse(icons, 0).unwrap()));
        fs::write(dir.path().join("symbols.ttf"), icons).unwrap();
        let defs = eframe::egui::FontDefinitions::default();
        fs::write(dir.path().join("code.ttf"), &defs.font_data["Hack"].font).unwrap();
        let fonts = discover(&[dir.path().into()]);
        assert_eq!(fonts.len(), 1);
        assert!(fonts[0].mono);
        assert!(fonts[0].load(true).is_none());
    }
}
