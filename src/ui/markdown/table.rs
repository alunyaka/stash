//! Selectable, wrapping Markdown table cells. Each cell retains its own inline
//! styles and links, and wide tables scroll independently of the reader.
use super::*;
use pulldown_cmark::Alignment;

struct Cell {
    text: LayoutJob,
    inline: Vec<Inline>,
    links: Vec<(Range<usize>, Destination)>,
}

#[derive(Default)]
pub(super) struct Table {
    columns: Vec<Alignment>,
    rows: Vec<Vec<Cell>>,
}

impl Table {
    pub(super) fn new(columns: Vec<Alignment>) -> Self {
        Self {
            columns,
            rows: Vec::new(),
        }
    }

    pub(super) fn row(&mut self) {
        self.rows.push(Vec::new());
    }

    pub(super) fn cell(&mut self, block: &mut Block<'_>) {
        if let Some(row) = self.rows.last_mut() {
            row.push(Cell {
                text: std::mem::take(&mut block.text),
                inline: std::mem::take(&mut block.inline),
                links: std::mem::take(&mut block.links),
            });
        }
    }

    pub(super) fn show(self, ui: &mut Ui, colors: &Palette) {
        if self.columns.is_empty() {
            return;
        }
        let count = self.columns.len() as f32;
        let width = (ui.available_width() / count).floor().max(120.);
        let stroke = Stroke::new(1_f32, colors.line);
        ScrollArea::horizontal()
            .id_salt(ui.next_auto_id())
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_width(width * count);
                for (index, row) in self.rows.into_iter().enumerate() {
                    let bg = ui.painter().add(Shape::Noop);
                    let rect = ui
                        .horizontal_top(|ui| {
                            for (cell, align) in row.into_iter().zip(&self.columns) {
                                let align = match align {
                                    Alignment::Right => Align::Max,
                                    Alignment::Center => Align::Center,
                                    _ => Align::Min,
                                };
                                Frame::new().inner_margin(Margin::symmetric(10, 6)).show(
                                    ui,
                                    |ui| {
                                        let inner = width - 20.;
                                        ui.allocate_ui_with_layout(
                                            vec2(inner, 24.),
                                            Layout::top_down(align),
                                            |ui| {
                                                ui.set_width(inner);
                                                ui.set_min_height(24.);
                                                if !cell.text.text.is_empty() {
                                                    paragraph(
                                                        ui,
                                                        cell.text,
                                                        &cell.links,
                                                        &cell.inline,
                                                        colors,
                                                        None,
                                                    );
                                                }
                                            },
                                        );
                                    },
                                );
                            }
                        })
                        .response
                        .rect;
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        if index == 0 {
                            p.set(bg, Shape::rect_filled(rect, 0, colors.pale));
                            p.hline(rect.x_range(), rect.top(), stroke);
                        }
                        p.hline(rect.x_range(), rect.bottom(), stroke);
                        for col in 0..=self.columns.len() {
                            p.vline(rect.left() + width * col as f32, rect.y_range(), stroke);
                        }
                    }
                }
            });
    }
}
