//! Map the user's three roles to independent egui fallback chains. A profile
//! stores family names only. Only the chosen faces enter the texture atlas.
use super::*;
use anyhow::{ensure, Context as _};
use stash::typography::{Fonts, Smoothing};
use std::sync::Arc;

pub(super) const BUILT_INS: [&str; 3] = ["Inter", "Ubuntu Light", "Hack"];
const NOTE: &str = "note";
const NOTE_BOLD: &str = "note-bold";

fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

fn definitions(prefs: &Fonts) -> anyhow::Result<FontDefinitions> {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    for (name, bytes) in [
        (
            "Inter",
            include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice(),
        ),
        (
            "Inter SemiBold",
            include_bytes!("../../assets/fonts/Inter-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    let mut base = fonts.families[&FontFamily::Proportional].clone();
    base.insert(0, "Inter".into());
    if let Some(dir) = std::env::var_os("WINDIR") {
        let path = std::path::PathBuf::from(dir).join("Fonts/segoeui.ttf");
        if let Ok(data) = std::fs::read(path) {
            if ttf_parser::Face::parse(&data, 0).is_ok() {
                fonts
                    .font_data
                    .insert("Segoe UI".into(), FontData::from_owned(data).into());
                base.insert(1, "Segoe UI".into());
            }
        }
    }
    // Do not change row geometry in fixed-height toolbars. Only scale the UI
    // glyphs. The note and code roles use real font sizes and line heights.
    let mut face = |name: &str, role: &str, bold: bool| -> anyhow::Result<String> {
        let key = match name {
            "Inter" if bold => "Inter SemiBold".to_owned(),
            "Inter" | "Hack" => name.to_owned(),
            "Ubuntu Light" => "Ubuntu-Light".to_owned(),
            _ => {
                let found = font_catalog::resolve(name)
                    .with_context(|| format!("Шрифт «{name}» не найден"))?;
                ensure!(
                    role != "ui" || found.ui_safe,
                    "В шрифте «{name}» есть конфликт со значками интерфейса"
                );
                let key = format!("system/{name}/{bold}");
                if !fonts.font_data.contains_key(&key) {
                    let data = found
                        .load(bold)
                        .or_else(|| if bold { found.load(false) } else { None })
                        .with_context(|| format!("Не удалось загрузить «{name}»"))?;
                    fonts.font_data.insert(key.clone(), data.into());
                }
                key
            }
        };
        if role == "ui" && prefs.interface.size != 15 {
            let scaled = format!("ui/{key}");
            let mut data = fonts.font_data[&key].as_ref().clone();
            data.tweak.scale = f32::from(prefs.interface.size) / 15.;
            fonts.font_data.insert(scaled.clone(), data.into());
            Ok(scaled)
        } else {
            Ok(key)
        }
    };
    for (id, role, name, bold) in [
        (
            FontFamily::Proportional,
            "ui",
            &prefs.interface.family,
            false,
        ),
        (family("bold"), "ui", &prefs.interface.family, true),
        (family(NOTE), "note", &prefs.note.family, false),
        (family(NOTE_BOLD), "note", &prefs.note.family, true),
        (FontFamily::Monospace, "code", &prefs.code.family, false),
    ] {
        let key = face(name, role, bold)?;
        let mut chain = if role == "code" {
            fonts.families[&FontFamily::Monospace].clone()
        } else {
            base.clone()
        };
        chain.retain(|n| n != &key);
        chain.insert(0, key);
        fonts.families.insert(id, chain);
    }
    Ok(fonts)
}

pub(crate) fn current(ctx: &Context) -> Arc<Fonts> {
    ctx.data(|d| d.get_temp::<Arc<Fonts>>(Id::new("typefaces")))
        .unwrap_or_default()
}

#[cfg(windows)]
pub(crate) fn cleartype_active(ctx: &Context) -> bool {
    super::cleartype::active(ctx)
}

pub(super) fn setup(ctx: &Context, prefs: &Fonts) {
    let mut available = prefs.clone();
    let defaults = Fonts::default();
    for (choice, fallback, ui) in [
        (&mut available.interface, defaults.interface, true),
        (&mut available.note, defaults.note, false),
        (&mut available.code, defaults.code, false),
    ] {
        if !BUILT_INS.contains(&choice.family.as_str())
            && !font_catalog::resolve(&choice.family).is_some_and(|f| !ui || f.ui_safe)
        {
            choice.family = fallback.family;
        }
    }
    if apply(ctx, &available).is_err() {
        apply(ctx, &Fonts::default()).expect("bundled fonts");
    }
    ctx.on_end_pass("font-coverage", Arc::new(coverage));
}

pub(crate) fn apply(ctx: &Context, prefs: &Fonts) -> anyhow::Result<()> {
    let id = Id::new("typefaces");
    let previous = ctx.data(|d| d.get_temp::<Arc<Fonts>>(id));
    if previous.as_deref() == Some(prefs) {
        return Ok(());
    }
    if previous.is_none_or(|p| {
        p.interface != prefs.interface
            || p.note.family != prefs.note.family
            || p.code.family != prefs.code.family
    }) {
        ctx.set_fonts(definitions(prefs)?);
    }
    ctx.data_mut(|d| d.insert_temp(id, Arc::new(prefs.clone())));
    ctx.request_repaint();
    Ok(())
}

pub(super) fn note(ctx: &Context, size: f32, bold: bool) -> FontId {
    let prefs = current(ctx);
    let size = size * f32::from(prefs.note.size) / 16.;
    if prefs.note.family == prefs.interface.family && prefs.interface.size == 15 {
        if bold {
            bold_font(size)
        } else {
            FontId::proportional(size)
        }
    } else {
        FontId::new(size, family(if bold { NOTE_BOLD } else { NOTE }))
    }
}

pub(super) fn code(ctx: &Context, size: f32) -> FontId {
    FontId::monospace(size * f32::from(current(ctx).code.size) / 14.)
}

// egui 0.31 normally converts glyph coverage to opacity at gamma 0.55.
// Only process updated glyphs. A mode change must also refresh cached ones.
// Let egui own the shared atlas while two monitors have different scales.
fn coverage(ctx: &Context) {
    let prefs = current(ctx);
    let dpi = ctx.pixels_per_point();
    let mixed = ctx.input(|i| {
        i.raw
            .viewports
            .values()
            .filter_map(|v| v.native_pixels_per_point)
            .any(|p| Some(p) != i.viewport().native_pixels_per_point)
    });
    let mode = if mixed {
        Smoothing::Standard
    } else {
        prefs.smoothing
    };
    let (full, scale_changed) = ctx.data_mut(|data| {
        let id = Id::new("font-coverage");
        let (last, scale) = data.get_temp::<(Smoothing, f32)>(id).unwrap_or((mode, dpi));
        let change = !mixed && scale != dpi;
        // On a DPI transition, egui replaces our delta with its own full upload
        // for one frame. Refresh the atlas again at the next stable scale.
        data.insert_temp(id, (if change { Smoothing::Standard } else { mode }, dpi));
        (mode != last, change)
    });
    if scale_changed {
        ctx.request_repaint();
        return;
    }
    if mode == Smoothing::Standard && !full {
        return;
    }
    let Some(mut delta) = ctx.fonts(|fonts| {
        let dirty = fonts.font_image_delta();
        if full {
            Some(epaint::ImageDelta::full(
                fonts.image(),
                TextureOptions::LINEAR,
            ))
        } else {
            dirty
        }
    }) else {
        return;
    };
    if let ImageData::Font(mask) = &delta.image {
        let gamma = match mode {
            // Keep a grayscale fallback in the normal atlas for any glyph
            // DirectWrite cannot draw, icons, and unsupported displays.
            #[cfg(windows)]
            Smoothing::ClearType => Some(0.75),
            Smoothing::Soft => Some(0.75),
            Smoothing::Dense => Some(0.44),
            Smoothing::Standard => None,
        };
        delta.image = ColorImage {
            size: mask.size,
            pixels: mask.srgba_pixels(gamma).collect(),
        }
        .into();
    }
    ctx.tex_manager().write().set(TextureId::default(), delta);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(ctx: &Context, dpi: f32, text: &str) -> FullOutput {
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.label(text);
                ui.label(RichText::new(text).font(note(ctx, 16., false)));
                ui.label(RichText::new(text).font(code(ctx, 14.)));
            });
        })
    }

    fn alpha_sum(frame: &FullOutput) -> u64 {
        let (_, delta) = frame
            .textures_delta
            .set
            .iter()
            .find(|(id, _)| *id == TextureId::default())
            .expect("glyph update");
        let ImageData::Color(image) = &delta.image else {
            panic!("expected adjusted edges");
        };
        assert!(image.pixels.iter().any(|p| (1..255).contains(&p.a())));
        image.pixels.iter().map(|p| u64::from(p.a())).sum()
    }

    #[test]
    fn coverage_changes_existing_glyphs_and_keeps_monitor_dpi() {
        for dpi in [1., 1.25, 1.5, 2.] {
            let ctx = Context::default();
            let mut prefs = Fonts {
                smoothing: Smoothing::Soft,
                ..Default::default()
            };
            setup(&ctx, &prefs);
            let text = "Ая 40px Журнал";
            let first = render(&ctx, dpi, text);
            assert_eq!(first.pixels_per_point, dpi);
            let soft = alpha_sum(&first);
            assert!(render(&ctx, dpi, text).textures_delta.set.is_empty());
            prefs.smoothing = Smoothing::Standard;
            apply(&ctx, &prefs).unwrap();
            let original = alpha_sum(&render(&ctx, dpi, text));
            prefs.smoothing = Smoothing::Dense;
            apply(&ctx, &prefs).unwrap();
            let dense = alpha_sum(&render(&ctx, dpi, text));
            assert!(soft < original && original < dense);
            // Growing the atlas may require a full upload even for a single new letter.
            for word in ["Ящерица", "Щётка", "Фьорд"] {
                let before = ctx.fonts(|f| f.font_image_size());
                let delta = render(&ctx, dpi, word);
                assert!(alpha_sum(&delta) > 0);
                let resized = before != ctx.fonts(|f| f.font_image_size());
                assert!(
                    resized
                        || delta
                            .textures_delta
                            .set
                            .iter()
                            .any(|(_, d)| d.pos.is_some())
                );
            }
            assert_eq!(ctx.pixels_per_point(), dpi);
        }
    }

    #[test]
    fn absent_font_only_resets_its_own_family() {
        let ctx = Context::default();
        let mut prefs = Fonts::default();
        prefs.interface.family = "Hack".to_owned();
        prefs.note.family = "Missing family 9876".to_owned();
        prefs.note.size = 23;
        prefs.code.size = 20;
        setup(&ctx, &prefs);
        render(&ctx, 1., "Тест");
        let actual = current(&ctx);
        assert_eq!(actual.note.family, "Inter");
        assert_eq!(actual.interface, prefs.interface);
        assert_eq!(note(&ctx, 16., false), FontId::new(23., family(NOTE)));
        assert_eq!(code(&ctx, 14.), FontId::monospace(20.));
    }
}
