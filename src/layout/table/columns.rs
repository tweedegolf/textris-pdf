//! Column sizing, independent of row pagination and decoration.
use super::{Cell, Engine, RowStyle, Table};
use crate::{
    layout::text::WordKind,
    theme::{ColumnWidth, ColumnWidths},
};

/// Shrink `widths` to sum to `total` by capping the widest columns first.
///
/// Finds the cap that, applied to every column above it, brings the sum down to
/// `total`; columns already narrower than the cap keep their width. Widths
/// that already fit are left alone.
pub(in crate::layout) fn cap_widest_to_fit(widths: &mut [f32], total: f32) {
    if widths.iter().sum::<f32>() <= total {
        return;
    }
    // Reserve the narrow columns first. Subtracting the widest from
    // the sum would lose precision, or produce infinity minus infinity.
    let mut order: Vec<_> = (0..widths.len()).collect();
    order.sort_by(|&a, &b| widths[a].total_cmp(&widths[b]));
    let mut remaining = f64::from(total.max(0.));
    for (i, &column) in order.iter().enumerate() {
        let cap = remaining / (order.len() - i) as f64;
        if f64::from(widths[column]) >= cap {
            for &c in &order[i..] {
                widths[c] = cap as f32;
            }
            break;
        }
        remaining -= f64::from(widths[column]);
    }
}

/// Distribute `total` points over `columns` columns following the table's
/// sizing `model`. `metrics` holds each column's `(min, natural)` content
/// width (the widest unbreakable word and the widest unwrapped line; unused
/// and may be empty for [`ColumnWidths::Labels`]) and `pad` the horizontal
/// cell insets added to both. Shared by the PDF layout, which measures content
/// with shaped fonts, and the docx export, which estimates it.
pub(crate) fn distribute_columns(
    model: &ColumnWidths,
    columns: usize,
    metrics: &[(f32, f32)],
    pad: f32,
    total: f32,
) -> Vec<f32> {
    if columns == 0 {
        return Vec::new();
    }

    match model {
        ColumnWidths::Labels => {
            // Two columns default to a 1:2 label/value split; otherwise equal.
            if columns == 2 {
                vec![total / 3.0, total * 2.0 / 3.0]
            } else {
                vec![total / columns as f32; columns]
            }
        }
        ColumnWidths::Auto => {
            // CSS auto-table model: each column has a min width (its widest
            // unbreakable word) and a max width (its content unwrapped);
            // the page width is distributed between those bounds.
            let max: Vec<f32> = metrics.iter().map(|&(_, natural)| natural + pad).collect();
            let min: Vec<f32> = metrics.iter().map(|&(min, _)| min + pad).collect();
            let max_total: f32 = max.iter().sum();
            let min_total: f32 = min.iter().sum();

            if max_total <= 0.0 {
                // Every column measures zero, possible only with zero cell
                // insets: an equal split avoids dividing by zero below.
                return vec![total / columns as f32; columns];
            }

            if max_total <= total {
                // Everything fits unwrapped; grow columns proportionally to
                // fill the width.
                let slack = total - max_total;
                return (0..columns)
                    .map(|c| max[c] + slack * max[c] / max_total)
                    .collect();
            }

            if min_total <= total {
                // Give each column its minimum, then share the rest in
                // proportion to how much more each column could use.
                let extra = total - min_total;
                let flex_total: f32 = (0..columns).map(|c| max[c] - min[c]).sum();
                return (0..columns)
                    .map(|c| {
                        let share = if flex_total > 0.0 {
                            extra * (max[c] - min[c]) / flex_total
                        } else {
                            extra / columns as f32
                        };
                        min[c] + share
                    })
                    .collect();
            }

            // Even the minimum widths overflow the page. Cap the widest
            // columns first: they hold the oversized words and have to
            // hard-break anyway, while narrow columns (an index, a date)
            // keep their minimum and stay on one line.
            let mut widths = min;
            cap_widest_to_fit(&mut widths, total);
            widths
        }
        ColumnWidths::Custom(specs) => {
            let min: Vec<f32> = metrics.iter().map(|&(min, _)| min + pad).collect();
            // Columns past the end of the spec list fall back to Auto.
            let spec = |c: usize| specs.get(c).copied().unwrap_or(ColumnWidth::Auto);

            // Absolute and Auto columns claim their width first; fractional
            // columns then split the leftover by weight.
            let mut widths = vec![0.0_f32; columns];
            let mut used = 0.0;
            let mut frac_total = 0_u64;
            for c in 0..columns {
                match spec(c) {
                    // A negative absolute width clamps to zero; a
                    // non-finite one falls back to the auto width.
                    ColumnWidth::Absolute(w) if w.is_finite() => {
                        let w = w.max(0.0);
                        widths[c] = w;
                        used += w;
                    }
                    ColumnWidth::Absolute(_) | ColumnWidth::Auto => {
                        let w = (metrics[c].1 + pad).max(min[c]);
                        widths[c] = w;
                        used += w;
                    }
                    ColumnWidth::Fraction(n) => frac_total += u64::from(n),
                }
            }

            let leftover = (total - used).max(0.0);
            for c in 0..columns {
                if let ColumnWidth::Fraction(n) = spec(c) {
                    let share = if frac_total > 0 {
                        leftover * (f64::from(n) / frac_total as f64) as f32
                    } else {
                        0.0
                    };
                    widths[c] = share.max(min[c]);
                }
            }

            // Absolute and minimum widths may claim more than the page;
            // scale columns down, preferably the ones with slack, so
            // the table never overflows horizontally.
            // Even finite absolute widths can overflow f32 when added together.
            let used: f64 = widths.iter().copied().map(f64::from).sum();
            if used > f64::from(total) && used > 0.0 {
                let floor: Vec<f32> = (0..columns).map(|c| widths[c].min(min[c])).collect();
                let floor_total: f32 = floor.iter().sum();
                let slack_total = used - f64::from(floor_total);
                if floor_total < total && slack_total > 0.0 {
                    let ratio = ((f64::from(total) - f64::from(floor_total)) / slack_total) as f32;
                    for c in 0..columns {
                        widths[c] = floor[c] + (widths[c] - floor[c]) * ratio;
                    }
                } else {
                    // The floors alone overflow: drop every column to its
                    // floor, then cap the widest columns until it fits.
                    widths = floor;
                    cap_widest_to_fit(&mut widths, total);
                }
            }

            widths
        }
    }
}

impl Engine<'_> {
    /// Compute the width of every column within the given total content width.
    pub(in crate::layout) fn column_widths(
        &self,
        table: &Table,
        columns: usize,
        total: f32,
    ) -> Vec<f32> {
        let format = self.table_format(&table.style);
        let pad = if format.is_some() {
            0.0
        } else {
            2.0 * self.theme.table.inset_x
        };
        let has_header = table.has_header();
        let metrics: Vec<(f32, f32)> = match table.style.columns {
            // Label columns are split by count alone; their content need not
            // be shaped.
            ColumnWidths::Labels => Vec::new(),
            ColumnWidths::Custom(ref specs) if format.is_some_and(|f| f.fixed_layout) => (0
                ..columns)
                .map(|c| match specs.get(c) {
                    Some(ColumnWidth::Absolute(w)) if w.is_finite() => (0., 0.),
                    Some(ColumnWidth::Fraction(_)) => (0., 0.),
                    _ => self.column_metrics(table, c, has_header),
                })
                .collect(),
            _ => (0..columns)
                .map(|c| self.column_metrics(table, c, has_header))
                .collect(),
        };
        distribute_columns(&table.style.columns, columns, &metrics, pad, total)
    }

    /// The `(min, natural)` widths of a column across header and body.
    /// Include insets for formatted tables, since they can vary by cell.
    /// The two content widths are
    /// the widest unbreakable run of words, and the
    /// widest cell with each of its (hard-break-separated) lines unwrapped.
    pub(in crate::layout) fn column_metrics(
        &self,
        table: &Table,
        column: usize,
        has_header: bool,
    ) -> (f32, f32) {
        let mut min = 0.0_f32;
        let mut natural = 0.0_f32;
        let mut consider = |cell: &Cell, style: &RowStyle| {
            let size = style.size(column);
            let pad = if style.format.is_some() {
                self.cell_inset_left(column, style) + style.inset(column)
            } else {
                0.0
            };
            min = min.max(pad);
            if let Cell::Checkbox(checked) = cell {
                min = min.max(self.theme.checkbox.table_side(*checked) + pad);
                natural = natural.max(min);
            }
            let words = self.tokenize(cell.inlines(), style.bold, style.italic, size);
            let mut line_width = 0.0;
            let mut glued_width = 0.0;
            let mut first = true;
            for word in &words {
                if word.kind == WordKind::HardBreak {
                    natural = natural.max(line_width + pad);
                    line_width = 0.0;
                    first = true;
                    continue;
                }
                let space = if first {
                    0.0
                } else {
                    self.space_width(word, size)
                };
                if first || word.break_before {
                    glued_width = 0.0;
                } else {
                    glued_width += space;
                }
                line_width += space + word.width;
                glued_width += word.width;
                min = min.max(glued_width + pad);
                first = false;
            }
            natural = natural.max(line_width + pad);
        };
        // Only a rendered header row participates in column sizing.
        if has_header && let Some(cell) = table.headers.get(column) {
            consider(cell, &self.row_style(&table.style, true, None));
        }
        let body = self.row_style(&table.style, false, None);
        for row in &table.rows {
            if let Some(cell) = row.get(column) {
                consider(cell, &body);
            }
        }
        (min, natural)
    }

    pub(super) fn cell_inset_left(&self, column: usize, style: &RowStyle) -> f32 {
        if style.flush_first_column && column == 0 {
            0.0
        } else {
            style.inset(column)
        }
    }

    pub(super) fn cell_available_width(&self, width: f32, column: usize, style: &RowStyle) -> f32 {
        (width - self.cell_inset_left(column, style) - style.inset(column)).max(1.0)
    }

    /// Cumulative left edges of columns given their widths, starting at the left
    /// content margin.
    pub(super) fn column_offsets(&self, widths: &[f32]) -> Vec<f32> {
        let mut xs = Vec::with_capacity(widths.len());
        let mut x = self.left;
        for w in widths {
            xs.push(x);
            x += w;
        }
        xs
    }
}
