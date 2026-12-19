//! List layout: task lists (with drawn checkboxes) and marker lists (bullets
//! and ordered lists, which share their geometry and differ only in the marker
//! text drawn in the indent).

use krilla::{color::rgb, tagging::ListNumbering};

use crate::{
    fonts::Style,
    layout::{Element, Engine, LayoutResult, StructTag, Tagging, measure::Body, text::Word},
    model::{Inline, ListMarker, TaskItem},
};

pub(super) struct List {
    numbering: ListNumbering,
    indent: f32,
    gap: f32,
    items: Vec<Item>,
}

struct Item {
    marker: Marker,
    lines: Vec<Vec<Word>>,
    height: f32,
    start: f32,
}

enum Marker {
    Task { checked: bool, offset: f32 },
    Label { text: String, x: f32 },
}

impl List {
    pub(super) fn into_body(self) -> (Body<'static>, f32, f32) {
        let start = self.items.first().map_or(0., |item| item.start);
        let height = self.items.iter().map(|item| item.height).sum::<f32>()
            + self.gap * self.items.len().saturating_sub(1) as f32;
        (Body::List(self), height, start)
    }
}

impl Engine<'_> {
    pub(super) fn measure_tasks(&self, tasks: &[TaskItem], width: f32) -> List {
        let size = self.theme.font_size.body;
        let checkbox = &self.theme.checkbox;
        let indent = checkbox.slot() + checkbox.gap;
        let cap = self.fonts.cap_height(Style::Regular, size);
        let items = tasks
            .iter()
            .map(|item| {
                let words = self.tokenize(&item.content, false, false, size);
                let lines = self.wrap(words, width - indent, size);
                let side = checkbox.side(item.checked);
                // Center on the first cap band, reserving room above a short label.
                let offset = ((side + cap) / 2. - self.baseline_offset(size)).max(0.);
                let height = (offset + self.text_height(lines.len(), size)).max(side);
                Item {
                    start: (offset
                        + self.text_height(super::text::kept_lines(0, lines.len()), size))
                    .max(side),
                    marker: Marker::Task {
                        checked: item.checked,
                        offset,
                    },
                    lines,
                    height,
                }
            })
            .collect();
        List {
            numbering: ListNumbering::None,
            indent,
            gap: self.theme.list.task_gap,
            items,
        }
    }

    pub(super) fn measure_list(
        &self,
        source: &[Vec<Inline>],
        marker: Option<ListMarker>,
        width: f32,
    ) -> List {
        let size = self.theme.font_size.body;
        let numbering = match marker {
            Some(ListMarker::Decimal) => ListNumbering::Decimal,
            Some(ListMarker::LowerAlpha) => ListNumbering::LowerAlpha,
            None => ListNumbering::Disc,
        };
        let mut indent = self.theme.list.bullet_indent;
        let labels: Vec<_> = (1..=source.len())
            .map(|i| {
                let label = marker.map_or_else(|| "•".to_string(), |m| m.label(i));
                let space =
                    self.fonts.measure(Style::Regular, &label, size) + self.theme.list.marker_gap;
                if marker.is_some() {
                    indent = indent.max(space);
                }
                (label, space)
            })
            .collect();
        let items = source
            .iter()
            .zip(labels)
            .map(|(item, (text, space))| {
                let lines = self.wrap(
                    self.tokenize(item, false, false, size),
                    width - indent,
                    size,
                );
                let height = self.text_height(lines.len().max(1), size);
                let x = if marker.is_some() { indent - space } else { 0. };
                Item {
                    start: self.text_height(super::text::kept_lines(0, lines.len().max(1)), size),
                    marker: Marker::Label { text, x },
                    lines,
                    height,
                }
            })
            .collect();
        List {
            numbering,
            indent,
            gap: self.theme.list.bullet_gap,
            items,
        }
    }

    pub(super) fn layout_list(&mut self, list: &List) -> LayoutResult {
        let size = self.theme.font_size.body;
        self.structure.open(StructTag::List(list.numbering));
        for (i, item) in list.items.iter().enumerate() {
            if i > 0 {
                self.y += list.gap;
            }
            self.ensure(item.start)?;
            let (page, top) = (self.pages.len(), self.y);
            self.structure.open(StructTag::ListItem);
            match &item.marker {
                Marker::Task { checked, offset } => {
                    self.y += offset;
                    let side = self.theme.checkbox.side(*checked);
                    let cap = self.fonts.cap_height(Style::Regular, size);
                    let y = self.y + self.baseline_offset(size) - (cap + side) / 2.;
                    let x = self.left + (self.theme.checkbox.slot() - side) / 2.;
                    self.draw_checkbox(x, y, side, *checked, Tagging::Artifact)?;
                }
                Marker::Label { text, x } => {
                    let label = self.structure.leaf(StructTag::Label);
                    self.draw_text(
                        Style::Regular,
                        text,
                        self.left + x,
                        top + self.baseline_offset(size),
                        size,
                        self.theme.palette.text,
                        Tagging::Content(label),
                    )?;
                }
            }
            self.current_tag = Tagging::Content(self.structure.leaf(StructTag::Body));
            for (i, line) in item.lines.iter().enumerate() {
                let last_height = self.text_height(1, size);
                self.ensure(self.text_height(super::text::kept_lines(i, item.lines.len()), size))?;
                self.draw_line(
                    line,
                    self.left + list.indent,
                    self.y,
                    size,
                    self.theme.palette.text,
                )?;
                self.y += if i + 1 == item.lines.len() {
                    last_height
                } else {
                    size * self.theme.spacing.line_height
                };
            }
            if self.pages.len() == page {
                self.y = top + item.height;
            }
            self.structure.close();
        }
        self.structure.close();
        Ok(())
    }

    pub(super) fn draw_checkbox(
        &mut self,
        x: f32,
        y: f32,
        size: f32,
        checked: bool,
        tag: Tagging,
    ) -> LayoutResult {
        let actual_text = match tag {
            Tagging::Content(id) => Some((id, if checked { "[x]" } else { "[ ]" })),
            Tagging::Artifact => None,
        };
        let color = self.theme.palette.text;
        if checked {
            self.push(Element::Rect {
                x,
                y,
                w: size,
                h: size,
                fill: color,
            })?;
            let width = self.theme.checkbox.check_width;
            self.push(Element::Stroke {
                actual_text,
                dotted: false,
                points: vec![
                    (x + 0.22 * size, y + 0.52 * size),
                    (x + 0.42 * size, y + 0.72 * size),
                    (x + 0.78 * size, y + 0.28 * size),
                ],
                width,
                color: rgb::Color::new(255, 255, 255),
                closed: false,
            })?;
        } else {
            self.push(Element::Stroke {
                actual_text,
                dotted: self.theme.checkbox.dotted,
                points: vec![(x, y), (x + size, y), (x + size, y + size), (x, y + size)],
                width: 0.5,
                color,
                closed: true,
            })?;
        }
        Ok(())
    }
}
