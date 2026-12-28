//! Single-line ==marks== in literal, source-aligned Markdown text events.
//! Work in source byte offsets so tags and task metadata keep their positions.
use super::*;

pub(super) fn fill(colors: &Palette) -> Color32 {
    crate::ui::theme::mix(colors.panel, colors.gold, 31)
}

pub(super) use stash::markup::split;
