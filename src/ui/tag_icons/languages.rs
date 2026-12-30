//! Stroke drawings for language tags, drawn on a common 24-unit grid.
//! As with custom tag marks, cache only the alpha mask, never a theme color.
use super::*;

pub(in crate::ui) fn language(ctx: &Context, key: &str, side: f32) -> Mark {
    use Mark::{Glyph, Texture};
    let path = match key {
        "text" => return Glyph(icon::TEXT_T),
        "bash" => return Glyph(icon::TERMINAL),
        "java" => return Glyph(icon::COFFEE),
        "json" => return Glyph(icon::BRACKETS_CURLY),
        "sql" => return Glyph(icon::DATABASE),
        // Prompt inside the tilted PowerShell console.
        "powershell" => "M5 4H22L19 20H2ZM9 8L13 12L7.5 16M13 16H16",
        // Interlocking snakes and eyes.
        "python" => {
            "M7 7V5Q7 2 12 2T17 5V9Q17 12 14 12H10Q7 12 7 15V19Q7 22 12 22T17 19V17
                     M12 7H5Q2 7 2 12T5 17H7M12 17H19Q22 17 22 12T19 7H17M10 4.5h.1M14 19.5h.1"
        }
        "go" => {
            "M2 9H5M1 12H4M2 15H3M14 9C11 5 6 9 6 14C6 18 11 18 13 14L13.5 12H11
                 M22 13C24 6 17.5 6 16 11C14 18 20.5 18 22 13Z"
        }
        "rust" => {
            "M12 3A9 9 0 1 0 12 21A9 9 0 1 0 12 3M12 1V3M12 21V23M1 12H3M21 12H23
                   M4 4L5.6 5.6M18.4 18.4L20 20M4 20L5.6 18.4M18.4 5.6L20 4
                   M9 17V7H13A2.7 2.7 0 0 1 13 12.4H9M12 12.4L16 17"
        }
        "yara" => "M12 2L21 5V10Q21 18 12 22Q3 18 3 10V5ZM8 8L12 12L16 8M12 12V16",
        "c" => "M18 6C9 -2 2 8 5 16C7 21 14 22 18 18",
        "cpp" => "M11 6C6 2 2 6 2 12S6 22 11 18M10 12H15M12.5 9.5V14.5M17.5 12H22.5M20 9.5V14.5",
        "csharp" => "M11 6C6 2 2 6 2 12S6 22 11 18M15 7L13 17M20 7L18 17M11.5 10H22M11 14H21",
        "js" => {
            "M3 3H21V21H3ZM10 9V15C10 18 7 18 6 16
                 M18 10C16 7 11 10 15 12.5L17 13.5C20 15.5 16 19 13.5 16.5"
        }
        "ts" => {
            "M3 3H21V21H3ZM6 9H11.5M8.75 9V17
                 M18 10C16 7 11 10 15 12.5L17 13.5C20 15.5 16 19 13.5 16.5"
        }
        _ => return Glyph(icon::CODE),
    };
    // Render each small size on the device grid. Mipmap filtering smears
    // the narrow gaps in the initials and the console prompt at 100% DPI.
    let pixels = (0.9 * side * ctx.pixels_per_point())
        .round()
        .clamp(12., 80.) as u32;
    let id = Id::new(("snippet-icon", key, pixels));
    if let Some(texture) = ctx.data(|d| d.get_temp(id)) {
        return Texture(texture);
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <path fill="none" stroke="black" stroke-width="1.75" stroke-linejoin="round"
        stroke-linecap="round" d="{path}"/></svg>"#
    );
    let Ok(image) = tag_svg::mask_sized(svg.as_bytes(), pixels) else {
        return Glyph(icon::CODE);
    };
    let texture = ctx.load_texture(format!("snippet-icon-{key}"), image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Texture(texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stash::snippets;

    #[test]
    fn every_language_has_a_distinct_reusable_mark() {
        let ctx = Context::default();
        let mut glyphs = std::collections::HashSet::new();
        let mut textures = std::collections::HashSet::new();
        for &(key, _) in snippets::SYNTAXES {
            let path = format!("#Snippets/{}", key.to_ascii_uppercase());
            match (language(&ctx, key, 18.), get(&ctx, &path)) {
                (Mark::Glyph(a), Some(Mark::Glyph(b))) => {
                    assert_eq!(a, b);
                    assert!(glyphs.insert(a), "{key}");
                }
                (Mark::Texture(a), Some(Mark::Texture(b))) => {
                    assert_eq!(a.id(), b.id());
                    assert!(textures.insert(a.id()), "{key}");
                }
                _ => panic!("{key}"),
            }
        }
        assert!(get(&ctx, "snippets/notes").is_none());
        assert!(get(&ctx, "snippets/python/api").is_none());
        assert!(get(&ctx, "work/python").is_none());
    }
}
