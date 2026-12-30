//! Local, static vector icons only. Never give the renderer a source directory,
//! external resource loader, system font database or an unbounded output size.
use crate::store::MAX_ICON_BYTES;
use anyhow::{ensure, Context, Result};
use eframe::egui::ColorImage;
use resvg::{
    tiny_skia,
    usvg::{self, roxmltree},
};
use std::{fs::File, io::Read, path::Path};

pub(super) fn read(path: &Path) -> Result<(String, Vec<u8>)> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("svg")),
        "Выберите файл SVG."
    );
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Не удалось прочитать имя файла.")?;
    let file = File::open(path).context("Не удалось открыть SVG.")?;
    ensure!(file.metadata()?.is_file(), "Выберите обычный файл SVG.");
    let mut data = Vec::new();
    file.take(MAX_ICON_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    Ok((name.to_owned(), data))
}

// Render the alpha mask once, in enough detail for high DPI. The foreground
// tint is chosen at paint time, including for dark themes and selected rows.
pub(super) fn mask(data: &[u8]) -> Result<ColorImage> {
    mask_sized(data, 80)
}

pub(super) fn mask_sized(data: &[u8], side: u32) -> Result<ColorImage> {
    let side = side.clamp(1, 80);
    ensure!(
        data.len() <= MAX_ICON_BYTES,
        "Выберите SVG размером до 64 КиБ."
    );
    let text = std::str::from_utf8(data).context("Нужен SVG в кодировке UTF-8.")?;
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 2048,
            ..Default::default()
        },
    )
    .context("Не удалось прочитать SVG. Проверьте формат файла.")?;
    ensure!(
        doc.root_element().has_tag_name("svg"),
        "В файле нет изображения SVG."
    );
    for el in doc.descendants().filter(|n| n.is_element()) {
        ensure!(
            matches!(
                el.tag_name().name(),
                "svg"
                    | "g"
                    | "path"
                    | "line"
                    | "rect"
                    | "polyline"
                    | "polygon"
                    | "circle"
                    | "ellipse"
                    | "title"
                    | "desc"
                    | "defs"
                    | "clipPath"
                    | "linearGradient"
                    | "radialGradient"
                    | "stop"
                    | "mask"
            ),
            "Для значка нужен простой SVG без текста, скриптов или встроенных изображений."
        );
        for attr in el.attributes() {
            ensure!(
                !attr.name().starts_with("on") && attr.name() != "href",
                "В SVG есть ссылка или обработчик события."
            );
        }
    }
    let opt = usvg::Options {
        max_depth: 32,
        ..Default::default()
    };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_xmltree(&doc, &opt, &resolvers)
        .context("Не удалось отобразить SVG. Проверьте размеры и viewBox.")?;
    let size = tree.size();
    let scale = side as f32 / size.width().max(size.height());
    ensure!(scale.is_finite(), "Проверьте размеры SVG.");
    let x = (side as f32 - size.width() * scale) / 2.;
    let y = (side as f32 - size.height() * scale) / 2.;
    let mut pixmap = tiny_skia::Pixmap::new(side, side).unwrap();
    let transform = tiny_skia::Transform::from_row(scale, 0., 0., scale, x, y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let alpha: Vec<_> = pixmap.pixels().iter().map(|p| p.alpha()).collect();
    ensure!(
        alpha.iter().any(|&v| v != 0),
        "На значке нет видимых линий или фигур."
    );
    Ok(ColorImage {
        size: [side as usize; 2],
        pixels: alpha
            .into_iter()
            .map(eframe::egui::Color32::from_white_alpha)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_is_centered_with_transparency_and_no_fixed_color() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16"><rect width="32" height="16" fill="red"/></svg>"#;
        let m = mask(svg).unwrap();
        assert_eq!(m[(40, 40)], eframe::egui::Color32::WHITE);
        assert_eq!(m[(40, 10)].a(), 0);
        assert_eq!(m[(40, 70)].a(), 0);
        assert_eq!(m[(2, 40)].a(), 255);
    }

    #[test]
    fn reject_invalid_or_active_content_even_alongside_a_valid_shape() {
        for unsupported in [
            "<script/>",
            "<text>Ab</text>",
            "<foreignObject/>",
            "<g onload='f()'/>",
            "<image href='file:///photo.png'/>",
            "<use href='#circle'/>",
        ] {
            let body = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><circle cx='5' cy='5' r='3'/>{unsupported}</svg>");
            assert!(mask(body.as_bytes()).is_err());
        }
        for invalid in ["", "broken", "<svg/>", "<!DOCTYPE svg><svg/>", "<html/>"] {
            assert!(mask(invalid.as_bytes()).is_err());
        }
        assert!(mask(&vec![b' '; MAX_ICON_BYTES + 1]).is_err());
    }
}
