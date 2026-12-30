//! Resolve persisted keys for the main window, tag completions and quick search.
//! Each imported SVG shares one lazily uploaded texture across all of its tags.
mod languages;
use super::*;
use crate::store::{Catalog, CustomIcon, TagIcon};
pub(super) use languages::language;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

pub(crate) enum IconChange {
    Assign(Option<TagIcon>),
    Import { name: String, svg: Vec<u8> },
    Remove(i64),
}

pub(super) struct Imported {
    pub data: CustomIcon,
    texture: OnceLock<Option<TextureHandle>>,
}

impl Imported {
    pub fn mark(&self, ctx: &Context) -> Option<Mark> {
        self.texture
            .get_or_init(|| {
                let image = tag_svg::mask(&self.data.svg).ok()?;
                Some(ctx.load_texture(
                    format!("tag-icon-{}", self.data.id),
                    image,
                    TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear)),
                ))
            })
            .clone()
            .map(Mark::Texture)
    }
}

#[derive(Clone)]
pub(super) enum Mark {
    Glyph(&'static str),
    Texture(TextureHandle),
}

impl Mark {
    pub fn paint(&self, ui: &Ui, center: Pos2, side: f32, color: Color32) {
        match self {
            Self::Glyph(glyph) => {
                controls::glyph(ui.painter(), center, glyph, side, color);
            }
            Self::Texture(texture) => {
                let rect = Rect::from_center_size(center, Vec2::splat(side * 0.9));
                Image::new(texture).tint(color).paint_at(ui, rect);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct TagIcons {
    pub(super) custom: Vec<Arc<Imported>>,
    dirty: bool,
}

// Keep the lookup table cheap to share between viewports. An unexpanded
// subtree should not require parsing and uploading its SVGs on startup.
#[derive(Clone)]
enum Source {
    Builtin(&'static str),
    Custom(Arc<Imported>),
}

type Marks = Arc<HashMap<String, Source>>;

impl TagIcons {
    pub fn load(&mut self, icons: Vec<CustomIcon>) {
        self.custom = icons
            .into_iter()
            .map(|data| {
                Arc::new(Imported {
                    data,
                    texture: OnceLock::new(),
                })
            })
            .collect();
        self.invalidate();
    }

    pub fn insert(&mut self, data: CustomIcon) {
        if !self.custom.iter().any(|i| i.data.id == data.id) {
            self.custom.insert(
                0,
                Arc::new(Imported {
                    data,
                    texture: OnceLock::new(),
                }),
            );
            self.invalidate();
        }
    }

    pub fn remove(&mut self, id: i64) {
        self.custom.retain(|i| i.data.id != id);
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn sync(&mut self, ctx: &Context, catalog: &Catalog) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let mut marks = HashMap::new();
        for (path, icon) in &catalog.icons {
            let mark = match icon {
                TagIcon::Builtin(id) => icon_catalog::by_id(id).map(|s| Source::Builtin(s.glyph)),
                TagIcon::Custom(id) => self
                    .custom
                    .iter()
                    .find(|i| i.data.id == *id)
                    .map(|i| Source::Custom(i.clone())),
            };
            if let Some(mark) = mark {
                marks.insert(path.clone(), mark);
            }
        }
        ctx.data_mut(|d| d.insert_temp(Id::new("tag-icons"), Arc::new(marks)));
    }
}

pub(super) fn get(ctx: &Context, path: &str) -> Option<Mark> {
    if let Some((root, name)) = path.trim_start_matches('#').split_once('/') {
        if root.eq_ignore_ascii_case(stash::snippets::ROOT) {
            if let Some((key, _)) = stash::snippets::SYNTAXES
                .iter()
                .find(|(key, _)| name.eq_ignore_ascii_case(key))
            {
                return Some(language(ctx, key, 18.));
            }
        }
    }
    let marks = ctx.data(|d| d.get_temp::<Marks>(Id::new("tag-icons")))?;
    if marks.is_empty() {
        return None;
    }
    match marks.get(&path.trim_start_matches('#').to_lowercase())? {
        Source::Builtin(glyph) => Some(Mark::Glyph(glyph)),
        Source::Custom(icon) => icon.mark(ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_share_one_lazy_texture_and_reset_independently() {
        let ctx = Context::default();
        let mut library = TagIcons::default();
        library.load(vec![CustomIcon {
            id: 3,
            name: "Звезда".into(),
            svg: br#"<svg viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>"#.to_vec(),
        }]);
        let mut catalog = Catalog::default();
        for path in ["дом/фото", "работа/фото"] {
            catalog.icons.insert(path.into(), TagIcon::Custom(3));
        }
        library.sync(&ctx, &catalog);
        assert!(library.custom[0].texture.get().is_none());
        let texture = |tag: &str| match get(&ctx, tag) {
            Some(Mark::Texture(t)) => Some(t.id()),
            _ => None,
        };
        let id = texture("#Дом/Фото").unwrap();
        assert_eq!(texture("работа/фото"), Some(id));
        assert_eq!(texture("#Фото"), None);

        catalog.icons.remove("дом/фото");
        library.invalidate();
        library.sync(&ctx, &catalog);
        assert_eq!(texture("#Дом/Фото"), None);
        assert_eq!(texture("Работа/ФОТО"), Some(id));

        library.remove(3);
        library.sync(&ctx, &catalog);
        assert_eq!(texture("Работа/Фото"), None);
    }
}
