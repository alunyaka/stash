//! PES Notes palette IDs, colours and blend ratios. Stash keeps its original
//! white reader and charcoal sidebar as a separate choice for existing users.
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
    rail: rgb(0x2e3134),
    rail_text: rgb(0xd4d6d9),
    rail_muted: rgb(0xa5a9ad),
    rail_title: Color32::WHITE,
    rail_active: rgb(0x494d51),
    rail_hover: rgb(0x404448),
    rail_accent: rgb(0xff7776),
    list: rgb(0xffffff),
    hover: rgb(0xf5f6f8),
    line: rgb(0xe7e8eb),
    pale: rgb(0xf5f6f8),
    tint: rgb(0xfdeeed),
    selected: rgb(0xeff0f3),
    gold: rgb(0xcc8008),
    fill: rgb(0xd54644),
    ..colors(false, 0xffffff, 0x35363a, 0x71737b, 0xd43f45)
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

pub fn by_id(id: &str) -> &'static Preset {
    THEMES
        .iter()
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
        let mut ids = HashSet::new();
        for preset in THEMES {
            assert!(ids.insert(preset.id));
            assert_eq!(by_id(preset.id).id, preset.id);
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
        assert_eq!(ids.len(), 20);
        assert_eq!(by_id("unknown").id, STASH.id);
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
