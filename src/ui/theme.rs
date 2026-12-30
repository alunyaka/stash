//! Stash, PES Notes and the additional collection share the same visual roles.
//! A saved ID always identifies a single palette, even across namesakes.
use eframe::egui::{viewport::SystemTheme, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub panel: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub line: Color32,
    pub tint: Color32,
    pub pale: Color32,
    pub selected: Color32,
    pub hover: Color32,
    pub fill: Color32,
    pub on_fill: Color32,
    pub red: Color32,
    pub gold: Color32,
    pub list: Color32,
    pub rail: Color32,
    pub rail_text: Color32,
    pub rail_muted: Color32,
    pub rail_title: Color32,
    pub rail_active: Color32,
    pub rail_hover: Color32,
    pub rail_accent: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub(super) const fn mix(bg: Color32, fg: Color32, pct: u32) -> Color32 {
    const fn channel(a: u8, b: u8, pct: u32) -> u8 {
        ((a as u32 * (100 - pct) + b as u32 * pct + 50) / 100) as u8
    }
    Color32::from_rgb(
        channel(bg.r(), fg.r(), pct),
        channel(bg.g(), fg.g(), pct),
        channel(bg.b(), fg.b(), pct),
    )
}

const fn colors(dark: bool, bg: u32, text: u32, secondary: u32, highlight: u32) -> Palette {
    let panel = rgb(bg);
    let ink = rgb(text);
    let muted = rgb(secondary);
    let accent = rgb(highlight);
    Palette {
        dark,
        panel,
        ink,
        muted,
        accent,
        line: mix(panel, ink, 16),
        tint: mix(panel, accent, 7),
        pale: mix(panel, ink, 6),
        selected: mix(panel, accent, 14),
        hover: mix(panel, accent, 5),
        fill: accent,
        on_fill: if dark { panel } else { Color32::WHITE },
        red: if dark { rgb(0xff969c) } else { rgb(0xb32f41) },
        gold: if dark { rgb(0xffc665) } else { rgb(0xc17a08) },
        list: mix(panel, ink, 2),
        rail: mix(panel, ink, 6),
        rail_text: mix(panel, ink, 86),
        rail_muted: mix(muted, ink, 18),
        rail_title: ink,
        rail_active: mix(panel, accent, 19),
        rail_hover: mix(panel, ink, 11),
        rail_accent: accent,
    }
}

const CLASSIC: Palette = Palette {
    rail: rgb(0x2c3034),
    rail_text: rgb(0xd4d6d9),
    rail_muted: rgb(0xa5a9ad),
    rail_title: Color32::WHITE,
    rail_active: rgb(0x464a4e),
    rail_hover: rgb(0x404448),
    rail_accent: rgb(0xff7776),
    list: rgb(0xfbfbfd),
    hover: rgb(0xf5f6f8),
    line: rgb(0xe7e8eb),
    pale: rgb(0xf5f6f8),
    tint: rgb(0xfdeeed),
    selected: rgb(0xfcece9),
    gold: rgb(0xcc8008),
    fill: rgb(0xd54644),
    ..colors(false, 0xffffff, 0x292d34, 0x697180, 0xd43f45)
};
const LIGHT: Palette = Palette {
    line: rgb(0xdce5e2),
    tint: rgb(0xeaf6f3),
    pale: rgb(0xedf1f0),
    selected: rgb(0xdef1ec),
    hover: rgb(0xf0f5f3),
    ..colors(false, 0xfafbfa, 0x202728, 0x687472, 0x087c6c)
};
const DARK: Palette = Palette {
    line: rgb(0x303a37),
    tint: rgb(0x1d302c),
    pale: rgb(0x222927),
    selected: rgb(0x23413b),
    hover: rgb(0x202b28),
    ..colors(true, 0x151918, 0xe9eeec, 0x99a8a4, 0x72d6bd)
};

#[derive(Debug)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    fixed: Option<Palette>,
}

const fn preset(id: &'static str, name: &'static str, palette: Palette) -> Preset {
    Preset {
        id,
        name,
        fixed: Some(palette),
    }
}

pub static STASH: Preset = preset("stash", "Stash", CLASSIC);

// The first six are the same shortcuts as in the PES Notes appearance panel.
#[rustfmt::skip]
pub static THEMES: &[&Preset] = &[
    &preset("dracula", "Dracula", colors(true, 0x282a36, 0xf8f8f2, 0xb5bee1, 0xbd93f9)),
    &preset("paper", "Бумага", colors(false, 0xfcfaf7, 0x2b2929, 0x756c64, 0xb84e32)),
    &preset("evergreen", "Evergreen", colors(true, 0x162b26, 0xe4f2e4, 0xa3bfb2, 0x84dbaf)),
    &preset("gruvbox-dark", "Gruvbox Dark", colors(true, 0x282828, 0xebdbb2, 0xbdae93, 0xfe8019)),
    &preset("catppuccin-latte", "Catppuccin Latte", colors(false, 0xeff1f5, 0x4c4f69, 0x64677d, 0x8839ef)),
    &preset("charcoal", "Уголь", colors(true, 0x262421, 0xeae5dc, 0xb6afa5, 0xed9876)),
    &STASH,
    &Preset { id: "system", name: "Как в системе", fixed: None },
    &preset("light", "Светлая", LIGHT),
    &preset("dark", "Тёмная", DARK),
    &preset("gruvbox-light", "Gruvbox Light", colors(false, 0xfbf1c7, 0x3c3836, 0x766650, 0x9d3708)),
    &preset("everforest", "Everforest", colors(true, 0x2d353b, 0xd3c6aa, 0xa5b3a7, 0xa7c080)),
    &preset("catppuccin-frappe", "Catppuccin Frappé", colors(true, 0x303446, 0xc6d0f5, 0xa5adce, 0xca9ee6)),
    &preset("catppuccin-macchiato", "Catppuccin Macchiato", colors(true, 0x24273a, 0xcad3f5, 0xa5adcb, 0xc6a0f6)),
    &preset("catppuccin-mocha", "Catppuccin Mocha", colors(true, 0x1e1e2e, 0xcdd6f4, 0xa6adc8, 0xcba6f7)),
    &preset("nord", "Nord", colors(true, 0x2e3440, 0xeceff4, 0xb8c5d9, 0x88c0d0)),
    &preset("tokyo-night", "Tokyo Night", colors(true, 0x1a1b26, 0xc0caf5, 0x9ba6ce, 0x7aa2f7)),
    &preset("solarized-light", "Solarized Light", colors(false, 0xfdf6e3, 0x40555c, 0x586e75, 0x006b9e)),
    &preset("solarized-dark", "Solarized Dark", colors(true, 0x002b36, 0xb2c3c6, 0x93a1a1, 0x58b4f4)),
    &preset("one-dark", "One Dark", colors(true, 0x282c34, 0xabb2bf, 0x9da5b4, 0x61afef)),
];

// The collection is kept in swatch order. It has its own IDs because several
// names also exist in the original set, with different accent or paper colours.
#[rustfmt::skip]
pub static COLLECTION: &[&Preset] = &[
    &preset("bear-academia", "Academia", Palette {
        red: rgb(0xffa59f),
        ..colors(true, 0x5a4242, 0xfff3ea, 0xe4d1c8, 0xeecfbc)
    }),
    &preset("bear-atom", "Atom", colors(true, 0x292c33, 0xe1e4e8, 0xadb5c4, 0xd8dadd)),
    &preset("bear-ayu", "Ayu", colors(false, 0xfafafa, 0x454e5e, 0x5f6674, 0x5d6487)),
    &preset("bear-ayu-mirage", "Ayu Mirage", colors(true, 0x1f2430, 0xdddcd6, 0xa8adbb, 0xd9dbe1)),
    &preset("bear-catppuccin-latte", "Catppuccin Latte", colors(false, 0xeff1f5, 0x414459, 0x5b5e74, 0x006a6f)),
    &preset("bear-catppuccin-macchiato", "Catppuccin Macchiato", colors(true, 0x24273a, 0xcad3f5, 0xa5adcb, 0x8bd5ca)),
    &preset("bear-charcoal", "Charcoal", colors(true, 0x2e3134, 0xe0e1e2, 0xb1b5ba, 0xc0c3c6)),
    &preset("bear-cobalt", "Cobalt", colors(true, 0x142738, 0xddebf2, 0x9fb8c8, 0xffd300)),
    &preset("bear-d-boring", "D.Boring", colors(false, 0xfaf9fb, 0x282628, 0x605d61, 0x141214)),
    &preset("bear-dark-graphite", "Dark Graphite", colors(true, 0x1c1e1f, 0xd5d6d6, 0xa3a5a6, 0xc1c3c5)),
    &preset("bear-dark-notes", "Dark Notes", colors(true, 0x1e1f1f, 0xe4e4e4, 0xa9aaaa, 0xeeeeee)),
    &preset("bear-dieci", "Dieci", colors(true, 0x000000, 0xf3f3f3, 0xb1b1b1, 0xffdb00)),
    &preset("bear-dracula", "Dracula", colors(true, 0x343743, 0xf8f8f2, 0xbfc4df, 0x50fa7b)),
    &preset("bear-duotone-heat", "Duotone Heat", colors(false, 0xfaf8f7, 0x583f49, 0x775c64, 0x9233bb)),
    &preset("bear-duotone-light", "Duotone Light", colors(false, 0xfaf8f5, 0x54402c, 0x725f46, 0x5c3c08)),
    &preset("bear-duotone-snow", "Duotone Snow", colors(false, 0xfdfdff, 0x364969, 0x586782, 0x2f5fb3)),
    &preset("bear-gandalf", "Gandalf", colors(false, 0xededef, 0x324251, 0x505f70, 0x455669)),
    &preset("bear-gotham", "Gotham", colors(true, 0x10161c, 0x9bcad7, 0x73a1b2, 0x2ac9a1)),
    &preset("bear-gruvbox", "Gruvbox", colors(false, 0xfaf5d7, 0x504537, 0x6e6048, 0x676500)),
    &preset("bear-high-contrast", "High Contrast", colors(false, 0xf9f9f9, 0x000000, 0x464646, 0x121212)),
    &preset("bear-lighthaus", "Lighthaus", colors(true, 0x191a20, 0xebe6d5, 0xbcb6a4, 0xffeb80)),
    &preset("bear-nord", "Nord", colors(true, 0x2e3440, 0xe5e9f0, 0xb4bfd0, 0xd8dee9)),
    &preset("bear-nord-light", "Nord Light", colors(false, 0xffffff, 0x3b4252, 0x5c677d, 0xb53348)),
    &preset("bear-notes", "Notes", colors(false, 0xffffff, 0x303030, 0x656565, 0x404040)),
    &preset("bear-olive-dunk", "Olive Dunk", colors(false, 0xfbfaf0, 0x454431, 0x656645, 0x136445)),
    &preset("bear-panic-mode", "Panic Mode", colors(true, 0x111d2b, 0xdce4e9, 0x9eadba, 0xffad00)),
    &preset("bear-red-graphite", "Red Graphite", Palette {
        fill: rgb(0xc23138),
        rail_accent: rgb(0xb12a33),
        ..colors(false, 0xffffff, 0x3f4042, 0x66676a, 0x505153)
    }),
    &preset("bear-rose-pine", "Rosé Pine", colors(true, 0x232136, 0xe0def4, 0xb0aaca, 0xc4a7e7)),
    &preset("bear-rose-pine-dawn", "Rosé Pine Dawn", colors(false, 0xfaf4ed, 0x494468, 0x665e80, 0x286983)),
    &preset("bear-solarized-dark", "Solarized Dark", colors(true, 0x0b3740, 0xc3d2d1, 0x9fb8b7, 0xabc4c3)),
    &preset("bear-solarized-light", "Solarized Light", colors(false, 0xfdf6e3, 0x32474e, 0x4f656c, 0x30475a)),
    &preset("bear-tokio-night", "Tokio Night", colors(true, 0x24283b, 0xc0caf5, 0x9ba6ce, 0x7ba3f8)),
    &preset("bear-tokio-night-light", "Tokio Night Light", colors(false, 0xe9e9eb, 0x343b58, 0x505979, 0x005a78)),
    &preset("bear-toothpaste", "Toothpaste", colors(true, 0x202e33, 0xd1e1e2, 0x9bb3ba, 0x79d6e4)),
];

pub fn by_id(id: &str) -> &'static Preset {
    THEMES
        .iter()
        .chain(COLLECTION)
        .copied()
        .find(|p| p.id == id)
        .unwrap_or(&STASH)
}

impl Preset {
    pub fn colors(&self, system: Option<Theme>) -> Palette {
        self.fixed.unwrap_or(if system == Some(Theme::Dark) {
            DARK
        } else {
            LIGHT
        })
    }

    pub fn apply(&'static self, ctx: &Context) {
        let current = ctx.data(|data| data.get_temp::<&'static Preset>(Id::new("appearance")));
        if current.is_some_and(|p| p.id == self.id) {
            return;
        }
        ctx.data_mut(|data| data.insert_temp(Id::new("appearance"), self));
        let mode = if let Some(p) = self.fixed {
            let theme = if p.dark { Theme::Dark } else { Theme::Light };
            ctx.set_theme(theme);
            ctx.set_visuals_of(theme, p.visuals());
            if p.dark {
                SystemTheme::Dark
            } else {
                SystemTheme::Light
            }
        } else {
            ctx.options_mut(|options| options.fallback_theme = Theme::Light);
            ctx.set_visuals_of(Theme::Light, LIGHT.visuals());
            ctx.set_visuals_of(Theme::Dark, DARK.visuals());
            ctx.set_theme(ThemePreference::System);
            SystemTheme::SystemDefault
        };
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(mode));
        ctx.request_repaint();
    }
}

pub fn palette(ctx: &Context) -> Palette {
    let preset = ctx.data(|d| d.get_temp::<&'static Preset>(Id::new("appearance")));
    preset.unwrap_or(&STASH).colors(ctx.system_theme())
}

// Keep the original Stash palette in the library. Explicit custom
// themes still apply to both workspaces.
pub(super) fn planner(ctx: &Context) -> Palette {
    let c = palette(ctx);
    if c != CLASSIC && c != LIGHT {
        return c;
    }
    Palette {
        rail: rgb(0xf1f6fb),
        rail_text: rgb(0x191c20),
        rail_muted: rgb(0x777e85),
        rail_title: rgb(0x17191a),
        rail_active: rgb(0xdfe2e7),
        rail_hover: rgb(0xe7edf3),
        rail_accent: rgb(0x1165bc),
        selected: rgb(0xc9e4ff),
        hover: rgb(0xf4f7fa),
        line: rgb(0xe8ebee),
        pale: rgb(0xf5f6f8),
        red: rgb(0xd63757),
        ..colors(false, 0xffffff, 0x151619, 0x73767b, 0x0862ba)
    }
}

impl Palette {
    fn visuals(self) -> Visuals {
        let mut v = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.override_text_color = Some(self.ink);
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.panel_fill = self.panel;
        v.window_fill = self.panel;
        v.window_stroke.color = self.line;
        v.faint_bg_color = self.pale;
        v.extreme_bg_color = self.panel;
        v.code_bg_color = self.pale;
        v.error_fg_color = self.red;
        v.hyperlink_color = self.accent;
        v.text_cursor.stroke.color = self.accent;
        v.selection.bg_fill = mix(self.panel, self.accent, 30);
        v.selection.stroke.color = self.ink;
        for (widget, fill) in [
            (&mut v.widgets.noninteractive, self.panel),
            (&mut v.widgets.inactive, self.pale),
            (&mut v.widgets.hovered, mix(self.panel, self.ink, 14)),
            (&mut v.widgets.active, mix(self.panel, self.accent, 26)),
            (&mut v.widgets.open, self.tint),
        ] {
            widget.expansion = 0.;
            widget.fg_stroke.color = self.ink;
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke.color = self.line;
        }
        v.widgets.hovered.bg_stroke = Stroke::NONE;
        v.widgets.active.bg_stroke = Stroke::NONE;
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_preset_round_trips_and_replaces_all_widget_colors() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let profile = stash::location::Location::new(dir.path()).unwrap();
        let mut ids = HashSet::new();
        for preset in THEMES.iter().chain(COLLECTION) {
            assert!(ids.insert(preset.id));
            profile.save_theme(preset.id).unwrap();
            assert_eq!(by_id(&profile.theme_id().unwrap()).id, preset.id);
            preset.apply(&ctx);
            let c = palette(&ctx);
            let style = ctx.style();
            assert_eq!(c, preset.colors(ctx.system_theme()));
            assert_eq!(style.visuals.dark_mode, c.dark);
            assert_eq!(style.visuals.panel_fill, c.panel);
            assert_eq!(style.visuals.window_fill, c.panel);
            assert_eq!(style.visuals.text_color(), c.ink);
            assert_eq!(style.visuals.code_bg_color, c.pale);
            assert_eq!(style.visuals.hyperlink_color, c.accent);
            assert_ne!(c.panel, c.ink);
            assert_ne!(c.fill, c.on_fill);
        }
        assert_eq!(THEMES.len(), 20);
        assert_eq!(COLLECTION.len(), 34);
        assert_eq!(by_id("unknown").id, STASH.id);
    }

    #[test]
    fn namesakes_do_not_replace_existing_themes() {
        assert_eq!(by_id("dracula").colors(None).accent, rgb(0xbd93f9));
        assert_eq!(by_id("bear-dracula").colors(None).accent, rgb(0x50fa7b));
        for original in THEMES {
            for choice in COLLECTION {
                assert_ne!(choice.fixed, original.fixed, "{}", choice.name);
            }
        }
    }

    #[test]
    fn collection_text_has_contrast_on_its_backgrounds() {
        // Relative luminance in linear RGB and the WCAG contrast ratio.
        let luminance = |color: Color32| {
            let c = Rgba::from(color);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
        };
        for preset in COLLECTION {
            let c = preset.fixed.unwrap();
            for (fg, bg) in [
                (c.ink, c.panel),
                (c.muted, c.pale),
                (c.muted, c.selected),
                (c.accent, c.panel),
                (c.accent, c.selected),
                (c.rail_text, c.rail),
                (c.rail_muted, c.rail),
                (c.rail_title, c.rail_active),
                (c.on_fill, c.fill),
                (c.on_fill, c.red),
            ] {
                let (a, b) = (luminance(fg), luminance(bg));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 4.5, "{} {fg:?} on {bg:?}: {ratio}", preset.name);
            }
        }
    }

    #[test]
    fn system_follows_the_os_but_an_explicit_choice_is_stable() {
        let ctx = Context::default();
        let frame = |system, expected: Palette| {
            let input = RawInput {
                system_theme: Some(system),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                assert_eq!(palette(ctx), expected);
                assert_eq!(ctx.style().visuals.panel_fill, expected.panel);
            });
        };
        by_id("system").apply(&ctx);
        frame(Theme::Light, LIGHT);
        frame(Theme::Dark, DARK);
        by_id("paper").apply(&ctx);
        frame(Theme::Dark, by_id("paper").fixed.unwrap());
        frame(Theme::Light, by_id("paper").fixed.unwrap());
    }
}
