//! Two-tier headers repeat as a single unit. Only the first copy is tagged.
use super::{Engine, FIT_EPSILON, Grid, LayoutResult, Row, RowStyle, StructTag, Tagging, Word};
use crate::{
    layout::rule_element,
    model::{HeaderGroup, Inline},
};
use krilla::tagging::TableHeaderScope;

pub(super) struct Band {
    pub groups: Vec<Group>,
    pub height: f32,
    /// Lower-tier cells, and the dividers that stop at that tier.
    pub grouped: Vec<bool>,
    pub interior: Vec<bool>,
}

pub(super) struct Group {
    columns: std::ops::Range<usize>,
    lines: Vec<Vec<Word>>,
}

impl Engine<'_> {
    pub(super) fn add_band(
        &self,
        row: &mut Row,
        groups: &[HeaderGroup],
        widths: &[f32],
        style: &RowStyle,
        capacity: f32,
    ) {
        let mut band = Band {
            groups: Vec::with_capacity(groups.len()),
            height: 0.,
            grouped: vec![false; widths.len()],
            interior: vec![false; widths.len()],
        };
        for group in groups {
            let columns = group.columns.clone();
            let width = widths[columns.clone()].iter().sum::<f32>() - 2. * style.inset_x;
            let words = self.tokenize(
                &[Inline::new(&group.title)],
                style.bold,
                style.italic,
                style.size,
            );
            let lines = self.wrap(words, width.max(1.), style.size);
            band.height = band
                .height
                .max(self.text_height(lines.len(), style.size) + row.padding);
            band.grouped[columns.clone()].fill(true);
            band.interior[columns.start + 1..columns.end].fill(true);
            band.groups.push(Group { columns, lines });
        }
        row.height += band.height;
        row.start = row.height;
        // Splitting the two tiers would invalidate the header spans.
        if row.height > capacity + FIT_EPSILON {
            row.overflow = Some(1);
        }
        row.split = false;
        row.band = Some(band);
    }

    /// The tags are indexed by leaf column, followed by the group titles.
    pub(super) fn band_structure(&mut self, band: &Band) -> Vec<Tagging> {
        let n = band.grouped.len();
        let mut tags = vec![Tagging::Artifact; n + band.groups.len()];
        self.structure.open(StructTag::TableRow);
        let mut next = 0;
        for (c, &grouped) in band.grouped.iter().enumerate() {
            if !grouped {
                tags[c] = Tagging::Content(self.structure.leaf(StructTag::SpanningHeader {
                    rows: 2,
                    columns: 1,
                }));
            } else if !band.interior[c] {
                let columns = band.groups[next].columns.len() as u32;
                tags[n + next] = Tagging::Content(
                    self.structure
                        .leaf(StructTag::SpanningHeader { rows: 1, columns }),
                );
                next += 1;
            }
        }
        self.structure.close();
        self.structure.open(StructTag::TableRow);
        for (tag, &grouped) in tags.iter_mut().zip(&band.grouped) {
            if grouped {
                *tag = Tagging::Content(
                    self.structure
                        .leaf(StructTag::TableHeaderCell(TableHeaderScope::Column)),
                );
            }
        }
        self.structure.close();
        tags
    }

    pub(super) fn paint_band(
        &mut self,
        band: &Band,
        grid: &Grid,
        top: f32,
        style: &RowStyle,
        tags: &[Tagging],
    ) -> LayoutResult {
        for (group, &tag) in band.groups.iter().zip(tags) {
            let left = grid.xs[group.columns.start];
            let width = grid.widths[group.columns.clone()].iter().sum::<f32>();
            self.current_tag = tag;
            let mut y = top + style.inset_y;
            for line in &group.lines {
                let x = left + (width - self.line_width(line, style.size)) / 2.;
                self.draw_line(line, x, y, style.size, self.theme.palette.text)?;
                y += style.size * self.theme.spacing.line_height;
            }
            if let Some(rule) = style.format.and_then(|f| f.separators) {
                let y = top + band.height;
                self.push(rule_element(rule, (left, y), (left + width, y)))?;
            }
        }
        Ok(())
    }
}
