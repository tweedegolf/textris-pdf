//! Table layout: column sizing (auto, label and custom models), row heights,
//! page-breaking with repeated headers, and row emission. A row that fits a
//! page but not the space left breaks to the next page as a whole; a row (or
//! cell) taller than a page splits and continues across pages. That includes
//! the header row, which then does not repeat on continuation pages.

use krilla::{color::rgb, tagging::TableHeaderScope};

use crate::{
    fonts::Style,
    layout::{
        Element, Engine, FIT_EPSILON, StructTag, Tagging,
        text::{Word, WordKind},
    },
    model::{Cell, Table},
    theme::{
        Align, Borders, CellStyle, ColumnWidth, ColumnWidths, RowFormat, TableFormat, TableStyle,
        VerticalAlign,
    },
};

/// Styling for one table row, resolved from the table's [`TableStyle`] and the
/// theme.
pub(super) struct RowStyle<'a> {
    format: Option<&'a RowFormat>,
    inset_x: f32,
    inset_y: f32,
    bold: bool,
    italic: bool,
    fill: Option<rgb::Color>,
    flush_first_column: bool,
    align: &'a [Align],
    valign: VerticalAlign,
    size: f32,
    row_min_height: f32,
}

impl RowStyle<'_> {
    fn cell(&self, c: usize) -> CellStyle {
        self.format
            .and_then(|f| f.cells.get(c))
            .copied()
            .unwrap_or_default()
    }

    fn size(&self, c: usize) -> f32 {
        self.cell(c).font_size.unwrap_or(self.size)
    }

    fn inset(&self, c: usize) -> f32 {
        self.cell(c).inset_x.unwrap_or(self.inset_x)
    }

    /// The alignment of a column's content; columns past the end of the style's
    /// list are left-aligned.
    fn align(&self, column: usize) -> Align {
        self.cell(column)
            .align
            .or_else(|| self.align.get(column).copied())
            .unwrap_or_default()
    }
}

/// Everything needed to redraw a table's header row (as an artifact) at the top
/// of a continuation page.
struct HeaderRepeat<'a> {
    cells: &'a [Cell],
    style: &'a RowStyle<'a>,
    height: f32,
    tags: &'a [Tagging],
}

/// Shrink `widths` to sum to `total` by capping the widest columns first.
///
/// Finds the cap that, applied to every column above it, brings the sum down to
/// `total`; columns already narrower than the cap keep their width. Widths
/// that already fit are left alone.
pub(super) fn cap_widest_to_fit(widths: &mut [f32], total: f32) {
    let sum: f32 = widths.iter().sum();
    if widths.is_empty() || sum <= total {
        return;
    }
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|&a, &b| widths[b].total_cmp(&widths[a]));

    // Try capping the `k` widest columns; the cap is valid once it is no
    // narrower than the widest column left uncapped.
    let mut rest = sum;
    for k in 1..=order.len() {
        rest -= widths[order[k - 1]];
        let cap = (total - rest) / k as f32;
        let next = order.get(k).map_or(f32::NEG_INFINITY, |&c| widths[c]);
        if cap >= next {
            for &c in &order[..k] {
                widths[c] = cap.max(0.0);
            }
            return;
        }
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
            let used: f32 = widths.iter().sum();
            if used > total && used > 0.0 {
                let floor: Vec<f32> = (0..columns).map(|c| widths[c].min(min[c])).collect();
                let floor_total: f32 = floor.iter().sum();
                let slack_total = used - floor_total;
                if floor_total < total && slack_total > 0.0 {
                    let excess = used - total;
                    for c in 0..columns {
                        widths[c] -= excess * (widths[c] - floor[c]) / slack_total;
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

impl<'theme> Engine<'theme> {
    /// The font size for a table's cells: its style override, or the theme body size.
    fn table_font_size(&self, style: &TableStyle) -> f32 {
        style.font_size.unwrap_or(self.theme.font_size.body)
    }

    fn table_format<'a>(&self, style: &'a TableStyle) -> Option<&'a TableFormat>
    where
        'theme: 'a,
    {
        style
            .format
            .as_deref()
            .or(self.theme.table.format.as_deref())
    }

    fn row_style<'a>(
        &self,
        style: &'a TableStyle,
        header: bool,
        fill: Option<rgb::Color>,
    ) -> RowStyle<'a>
    where
        'theme: 'a,
    {
        let table_format = self.table_format(style);
        let format = table_format.map(|f| if header { &f.header } else { &f.body });
        RowStyle {
            format,
            fill,
            inset_x: table_format
                .and_then(|f| f.inset_x)
                .unwrap_or(self.theme.table.inset_x),
            inset_y: format
                .and_then(|f| f.inset_y)
                .unwrap_or(self.theme.table.inset_y),
            bold: format.is_some_and(|f| f.bold),
            italic: format
                .and_then(|f| f.italic)
                .unwrap_or(header && style.header_italic),
            flush_first_column: style.flush_first_column,
            align: &style.align,
            valign: format.and_then(|f| f.valign).unwrap_or(style.valign),
            size: format
                .and_then(|f| f.font_size)
                .unwrap_or(self.table_font_size(style)),
            row_min_height: format
                .and_then(|f| f.min_height)
                .or(style.row_min_height)
                .unwrap_or(self.theme.table.row_min_height),
        }
    }

    fn fragment_height(&self, style: &RowStyle, columns: usize) -> f32 {
        (0..columns).map(|c| style.size(c)).fold(0.0, f32::max) * self.theme.spacing.line_height
            + 2.0 * style.inset_y
    }

    /// The height the start of a table needs before its row-level page
    /// breaking takes over: the header row (when shown) plus the first body
    /// row, or that row's smallest fragment when the row will split across
    /// pages anyway. Used for orphan control, here and in
    /// [`min_start_height`](Self::min_start_height).
    pub(super) fn table_start_height(&self, table: &Table, width: f32) -> f32 {
        let columns = table.columns();
        if columns == 0 {
            return 0.0;
        }
        let widths = self.column_widths(table, columns, width);
        let style = &table.style;
        let header_height = table.has_header().then(|| {
            self.row_height(
                &table.headers,
                &widths,
                columns,
                &self.row_style(style, true, None),
            )
        });
        let first_row = table.rows.first().map_or(0.0, |row| {
            self.row_height(row, &widths, columns, &self.row_style(style, false, None))
        });
        let page_capacity = self.theme.page.content_bottom()
            - self.theme.page.content_top()
            - header_height.unwrap_or(0.0);
        let min_fragment = self.fragment_height(&self.row_style(style, false, None), columns);
        let first_keep = if first_row > page_capacity + FIT_EPSILON {
            min_fragment
        } else {
            first_row
        };
        header_height.unwrap_or(0.0) + first_keep
    }

    /// The height the whole table would occupy at the given content width.
    pub(super) fn table_height(&self, table: &Table, width: f32) -> f32 {
        let columns = table.columns();
        if columns == 0 {
            return 0.0;
        }
        let widths = self.column_widths(table, columns, width);
        let style = &table.style;
        let mut height = 0.0;
        if table.has_header() {
            let header_style = self.row_style(style, true, None);
            height += self.row_height(&table.headers, &widths, columns, &header_style);
        }
        let body_style = self.row_style(style, false, None);
        for row in &table.rows {
            height += self.row_height(row, &widths, columns, &body_style);
        }
        height
    }

    pub(super) fn layout_table(&mut self, table: &Table) {
        let columns = table.columns();
        if columns == 0 {
            return;
        }
        let widths = self.column_widths(table, columns, self.width());
        let xs = self.column_offsets(&widths);
        let style = &table.style;

        let header_style = self.row_style(style, true, None);

        // Reused every time the header row repeats after a page break. A
        // header taller than the page can neither fit anywhere nor repeat:
        // it splits across pages like an over-tall body row.
        let page_height = self.theme.page.content_bottom() - self.theme.page.content_top();
        let header_height = table
            .has_header()
            .then(|| self.row_height(&table.headers, &widths, columns, &header_style));
        let header_splits = header_height.is_some_and(|height| height > page_height + FIT_EPSILON);
        let repeat_header_tags = vec![Tagging::Artifact; columns];
        let repeat_header = header_height
            .filter(|_| !header_splits)
            .map(|height| HeaderRepeat {
                cells: &table.headers,
                style: &header_style,
                height,
                tags: &repeat_header_tags,
            });

        // A row taller than this cannot fit any page (a fresh page still
        // carries the repeated header) and is split across pages instead of
        // broken to the next one.
        let page_capacity = page_height - header_height.filter(|_| !header_splits).unwrap_or(0.0);
        // The smallest useful fragment of a split row: one line plus insets.
        let min_fragment = self.fragment_height(&self.row_style(style, false, None), columns);

        let first_page = self.pages.len() - 1;
        let first_element = self.pages[first_page].elements.len();
        self.structure.open(StructTag::Table);

        // The header row is tagged once, on its first appearance, as header
        // cells scoped to their column. When it repeats after a page break it
        // is redrawn as an artifact so assistive tech reads it only once.
        if let Some(header_height) = header_height {
            // Orphan control: keep the header together with the first body row
            // (or its first fragment) so a table starting at the bottom of a
            // page breaks *before* its header instead of stranding it.
            self.ensure(self.table_start_height(table, self.width()));
            let tags = self.push_row_structure(Some(TableHeaderScope::Column), columns);
            if header_splits {
                self.emit_split_row(
                    &table.headers,
                    &xs,
                    &widths,
                    columns,
                    &header_style,
                    &tags,
                    None,
                );
            } else {
                self.emit_row(
                    &table.headers,
                    &xs,
                    &widths,
                    columns,
                    &header_style,
                    header_height,
                    &tags,
                );
            }
        }

        let stripe = usize::from(self.table_format(style).is_some_and(|f| f.stripe_even));
        for (index, row) in table.rows.iter().enumerate() {
            let fill = if style.striped && index % 2 == stripe {
                Some(self.theme.palette.highlight)
            } else {
                None
            };
            let row_style = self.row_style(style, false, fill);

            // A row that fits a page breaks to the next page as a whole; a
            // taller one splits across pages, so it only needs room for its
            // first fragment here.
            let height = self.row_height(row, &widths, columns, &row_style);
            let splits = height > page_capacity + FIT_EPSILON;
            if self.needs_break(if splits { min_fragment } else { height }) {
                self.new_page();
                if let Some(header) = &repeat_header {
                    self.emit_repeated_header(header, &xs, &widths, columns);
                }
            }
            let tags = self.push_row_structure(None, columns);
            if splits {
                self.emit_split_row(
                    row,
                    &xs,
                    &widths,
                    columns,
                    &row_style,
                    &tags,
                    repeat_header.as_ref(),
                );
            } else {
                self.emit_row(row, &xs, &widths, columns, &row_style, height, &tags);
            }
        }

        self.structure.close();

        // A fill in the following row must not cover half of a shared border.
        // Keep the relative order of all text and symbols, including tagged
        // checkmarks, and limit the rearrangement to this table.
        if self.table_format(style).is_some() {
            for (i, page) in self.pages[first_page..].iter_mut().enumerate() {
                let start = if i == 0 { first_element } else { 0 };
                page.elements[start..].sort_by_key(|e| !matches!(e, Element::Rect { .. }));
            }
        }
    }

    /// Redraw the header row (as an artifact) at the top of a continuation page.
    fn emit_repeated_header(
        &mut self,
        header: &HeaderRepeat,
        xs: &[f32],
        widths: &[f32],
        columns: usize,
    ) {
        self.emit_row(
            header.cells,
            xs,
            widths,
            columns,
            header.style,
            header.height,
            header.tags,
        );
    }

    /// Add a table row to the structure tree with one cell per column, and
    /// return the [`Tagging`] each column's content should carry. `header` gives
    /// the header-cell scope when this is a header row, or `None` for a body row
    /// of data cells.
    fn push_row_structure(
        &mut self,
        header: Option<TableHeaderScope>,
        columns: usize,
    ) -> Vec<Tagging> {
        self.structure.open(StructTag::TableRow);
        let tags = (0..columns)
            .map(|_| {
                let tag = match header {
                    Some(scope) => StructTag::TableHeaderCell(scope),
                    None => StructTag::TableCell,
                };
                Tagging::Content(self.structure.leaf(tag))
            })
            .collect();
        self.structure.close();
        tags
    }

    /// Compute the width of every column within the given total content width.
    pub(super) fn column_widths(&self, table: &Table, columns: usize, total: f32) -> Vec<f32> {
        let format = self.table_format(&table.style);
        let pad = if format.is_some() {
            0.0
        } else {
            2.0 * self.theme.table.inset_x
        };
        let metrics: Vec<(f32, f32)> = match table.style.columns {
            // Label columns are split by count alone; their content need not
            // be shaped.
            ColumnWidths::Labels => Vec::new(),
            ColumnWidths::Custom(ref specs) if format.is_some_and(|f| f.fixed_layout) => (0
                ..columns)
                .map(|c| match specs.get(c) {
                    Some(ColumnWidth::Absolute(_) | ColumnWidth::Fraction(_)) => (0., 0.),
                    _ => self.column_metrics(table, c),
                })
                .collect(),
            _ => (0..columns)
                .map(|c| self.column_metrics(table, c))
                .collect(),
        };
        distribute_columns(&table.style.columns, columns, &metrics, pad, total)
    }

    /// The `(min, natural)` widths of a column across header and body.
    /// Include insets for formatted tables, since they can vary by cell.
    /// The two content widths are
    /// the widest unbreakable run of words, and the
    /// widest cell with each of its (hard-break-separated) lines unwrapped.
    pub(super) fn column_metrics(&self, table: &Table, column: usize) -> (f32, f32) {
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
        if table.has_header()
            && let Some(cell) = table.headers.get(column)
        {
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

    /// The minimum content height a row's *non-text* cells ask for: the style's
    /// floor, any spacer cell's height, and the fill-in minimum (room to write
    /// above a fill-in line).
    fn row_min_content(&self, cells: &[Cell], columns: usize, style: &RowStyle) -> f32 {
        let mut content = style.row_min_height;
        for c in 0..columns {
            match cells.get(c) {
                Some(Cell::Checkbox(checked)) => {
                    content = content.max(self.theme.checkbox.table_side(*checked))
                }
                Some(Cell::Spacer(height)) => content = content.max(*height),
                Some(Cell::FillIn) => content = content.max(self.theme.table.fill_in_min_height),
                _ => {}
            }
        }
        content
    }

    /// Height of a row: the tallest wrapped cell, clamped to the row's minimum
    /// content height, plus vertical insets.
    fn row_height(&self, cells: &[Cell], widths: &[f32], columns: usize, style: &RowStyle) -> f32 {
        let mut content = self.row_min_content(cells, columns, style);
        #[allow(clippy::needless_range_loop)] // reads parallel per-column arrays
        for c in 0..columns {
            let body = style.size(c);
            let cell = cells.get(c);
            if matches!(cell, Some(Cell::Checkbox(_))) {
                continue;
            }
            // Spacer and fill-in cells contribute via `row_min_content`; every
            // other cell wraps to at least one (possibly empty) line.
            if matches!(cell, Some(Cell::Spacer(_) | Cell::FillIn)) {
                continue;
            }
            let avail = self.cell_available_width(widths[c], c, style);
            let words = self.tokenize(
                cell.map(Cell::inlines).unwrap_or(&[]),
                style.bold,
                style.italic,
                body,
            );
            let lines = self.wrap(words, avail, body);
            content = content.max(self.text_height(lines.len(), body));
        }
        content + 2.0 * style.inset_y
    }

    /// Draw one table row at the current pen position and advance past it.
    /// `height` is the row's height, as computed by [`row_height`](Self::row_height).
    /// `tags` gives the structure tagging for each column's text (one entry per
    /// column), so cells land in their header/data cell in the structure tree.
    #[allow(clippy::too_many_arguments)]
    fn emit_row(
        &mut self,
        cells: &[Cell],
        xs: &[f32],
        widths: &[f32],
        columns: usize,
        style: &RowStyle,
        height: f32,
        tags: &[Tagging],
    ) {
        let top = self.y;
        self.push_row_fill(xs, widths, columns, top, height, style);

        let text_color = self.theme.palette.text;
        for c in 0..columns {
            // Text drawn below lands in this column's structure cell; the fill
            // and fill-in line drawn as strokes/rects stay artifacts regardless.
            self.current_tag = tags[c];
            let body = style.size(c);
            let line_h = body * self.theme.spacing.line_height;
            let cell = match cells.get(c) {
                Some(Cell::Checkbox(checked)) => {
                    self.cell_checkbox(xs[c], top, widths[c], height, *checked);
                    continue;
                }
                Some(Cell::FillIn) => {
                    // A fill-in line along the cell's bottom inset.
                    self.push_fill_in_line(c, xs, widths, style, top + height);
                    continue;
                }
                Some(Cell::Text(inlines)) => inlines.as_slice(),
                Some(Cell::Blank | Cell::Spacer(_)) | None => continue,
            };
            if cell.is_empty() {
                continue;
            }
            let avail = self.cell_available_width(widths[c], c, style);
            let words = self.tokenize(cell, style.bold, style.italic, body);
            let lines = self.wrap(words, avail, body);
            let mut top_of_text = self.cell_text_top(top, height, lines.len(), style, body);
            for line in &lines {
                let x = self.line_x(line, c, xs, widths, style);
                self.draw_line(
                    line,
                    x,
                    top_of_text,
                    body,
                    style.cell(c).color.unwrap_or(text_color),
                );
                top_of_text += line_h;
            }
        }

        self.y = top + height;
    }

    /// Draw a row (or row fragment) that is too tall for any single page by
    /// splitting it into page-sized pieces: every cell's wrapped lines continue
    /// across pages top-aligned within each fragment, whatever the row's
    /// [`VerticalAlign`] (its content fills the fragment anyway), repeating the
    /// table header when there is one. Each fragment carries the row's fill and
    /// insets, and a fill-in line lands on the final fragment. Spacer heights
    /// beyond the last text line keep consuming pages until they are used up.
    #[allow(clippy::too_many_arguments)]
    fn emit_split_row(
        &mut self,
        cells: &[Cell],
        xs: &[f32],
        widths: &[f32],
        columns: usize,
        style: &RowStyle,
        tags: &[Tagging],
        header: Option<&HeaderRepeat>,
    ) {
        let inset_y = style.inset_y;
        let line_h = (self.fragment_height(style, columns) - 2.0 * inset_y).max(FIT_EPSILON);
        let text_color = self.theme.palette.text;

        // Wrap every text cell once, up front; the shared cursor below walks
        // all columns in lockstep, one page-sized batch of lines at a time.
        let cell_lines: Vec<Vec<Vec<Word>>> = (0..columns)
            .map(|c| {
                let body = style.size(c);
                let inlines = cells.get(c).map(Cell::inlines).unwrap_or(&[]);
                if inlines.is_empty() {
                    return Vec::new();
                }
                let avail = self.cell_available_width(widths[c], c, style);
                self.wrap(
                    self.tokenize(inlines, style.bold, style.italic, body),
                    avail,
                    body,
                )
            })
            .collect();
        let total_lines = cell_lines.iter().map(Vec::len).max().unwrap_or(0);
        let min_content = self.row_min_content(cells, columns, style);

        let mut cursor = 0; // lines drawn so far
        let mut consumed = 0.0; // content height drawn so far
        loop {
            // The content this fragment can hold. At least one line, so a
            // caller starting the row too low overflows a little instead of
            // never making progress.
            let avail = (self.theme.page.content_bottom() - self.y - 2.0 * inset_y).max(line_h);
            let take = (((avail + FIT_EPSILON) / line_h) as usize).min(total_lines - cursor);
            // Beyond its lines, a fragment grows toward any outstanding
            // minimum content (a spacer cell, the style's row minimum),
            // clamped to the page.
            let content_h = (take as f32 * line_h).max((min_content - consumed).clamp(0.0, avail));
            let last =
                cursor + take == total_lines && consumed + content_h >= min_content - FIT_EPSILON;

            let top = self.y;
            let height = content_h + 2.0 * inset_y;
            self.push_row_fill(xs, widths, columns, top, height, style);

            for c in 0..columns {
                self.current_tag = tags[c];
                let body = style.size(c);
                if consumed == 0.0
                    && let Some(Cell::Checkbox(checked)) = cells.get(c)
                {
                    self.cell_checkbox(xs[c], top, widths[c], height, *checked);
                }
                if matches!(cells.get(c), Some(Cell::FillIn)) {
                    // The fill-in line lands on the final fragment's bottom.
                    if last {
                        self.push_fill_in_line(c, xs, widths, style, top + height);
                    }
                    continue;
                }
                let lines = &cell_lines[c];
                let end = (cursor + take).min(lines.len());
                let mut top_of_text = top + inset_y;
                for line in &lines[cursor.min(end)..end] {
                    let x = self.line_x(line, c, xs, widths, style);
                    self.draw_line(
                        line,
                        x,
                        top_of_text,
                        body,
                        style.cell(c).color.unwrap_or(text_color),
                    );
                    top_of_text += line_h;
                }
            }

            self.y = top + height;
            cursor += take;
            consumed += content_h;
            if last {
                break;
            }
            self.new_page();
            if let Some(header) = header {
                self.emit_repeated_header(header, xs, widths, columns);
            }
        }
    }

    fn cell_checkbox(&mut self, x: f32, y: f32, w: f32, h: f32, checked: bool) {
        let side = self.theme.checkbox.table_side(checked).min(w).min(h);
        self.draw_checkbox(
            x + (w - side) / 2.0,
            y + (h - side) / 2.0,
            side,
            checked,
            self.current_tag,
        );
    }

    fn borders(&mut self, x: f32, y: f32, w: f32, h: f32, borders: Borders) {
        for (rule, a, b) in [
            (borders.top, (x, y), (x + w, y)),
            (borders.bottom, (x, y + h), (x + w, y + h)),
            (borders.left, (x, y), (x, y + h)),
            (borders.right, (x + w, y), (x + w, y + h)),
        ] {
            if let Some(rule) = rule {
                self.push(super::rule_element(rule, a, b));
            }
        }
    }

    /// Push the row's background fill (zebra striping), when it has one.
    fn push_row_fill(
        &mut self,
        xs: &[f32],
        widths: &[f32],
        columns: usize,
        top: f32,
        height: f32,
        style: &RowStyle,
    ) {
        if let Some(fill) = style.fill {
            let start = xs[0];
            let end = xs[columns - 1] + widths[columns - 1];
            self.push(Element::Rect {
                x: start,
                y: top,
                w: end - start,
                h: height,
                fill,
            });
        }
        let Some(format) = style.format else { return };
        for c in 0..columns {
            if let Some(fill) = style.cell(c).background {
                self.push(Element::Rect {
                    x: xs[c],
                    y: top,
                    w: widths[c],
                    h: height,
                    fill,
                });
            }
        }
        for c in 0..columns {
            let cell = style.cell(c);
            let x = xs[c];
            self.borders(x, top, widths[c], height, cell.borders);
            if c > 0
                && let Some(rule) = format.separators
            {
                self.push(super::rule_element(rule, (x, top), (x, top + height)));
            }
            if let Some(rule) = cell.center_rule {
                let y = top + height / 2.;
                self.push(super::rule_element(rule, (x, y), (x + widths[c], y)));
            }
            if let Some((n, rule)) = cell.subdivisions {
                for j in 1..n {
                    let at = x + widths[c] * f32::from(j) / f32::from(n);
                    self.push(super::rule_element(rule, (at, top), (at, top + height)));
                }
            }
        }
        self.borders(xs[0], top, widths.iter().sum(), height, format.borders);
    }

    /// Push a fill-in cell's line, spanning column `c` along its bottom inset;
    /// `bottom` is the y of the row's bottom edge.
    fn push_fill_in_line(
        &mut self,
        c: usize,
        xs: &[f32],
        widths: &[f32],
        style: &RowStyle,
        bottom: f32,
    ) {
        let y = bottom - style.inset_y;
        let x0 = xs[c] + self.cell_inset_left(c, style);
        let x1 = xs[c] + widths[c] - style.inset(c);
        self.push(Element::Stroke {
            actual_text: None,
            dotted: false,
            points: vec![(x0, y), (x1, y)],
            width: 0.7,
            color: self.theme.palette.text,
            closed: false,
        });
    }

    /// The y of a cell's first line box, placing its `lines` wrapped lines
    /// according to the row's vertical alignment. `top` and `height` are the
    /// row's extent.
    ///
    /// Top and bottom alignment measure the text's line boxes against the cell
    /// insets, so even the tallest ascender or deepest descender clears the
    /// padding. Middle alignment instead centers the visible text body: the
    /// reference is the cap-height→baseline band (as Typst does), not the full
    /// em box with its leading, so short cells sit optically centered instead of
    /// riding high. For multi-line cells that band spans the first line's cap
    /// top to the last line's baseline.
    fn cell_text_top(
        &self,
        top: f32,
        height: f32,
        lines: usize,
        style: &RowStyle,
        body: f32,
    ) -> f32 {
        let line_h = body * self.theme.spacing.line_height;
        let inset_y = style.inset_y;
        match style.valign {
            VerticalAlign::Top => top + inset_y,
            VerticalAlign::Middle => {
                let cap = self.fonts.cap_height(Style::Regular, body);
                let band = cap + (lines as f32 - 1.0) * line_h;
                let first_baseline = top + (height - band) / 2.0 + cap;
                first_baseline - self.baseline_offset(body)
            }
            VerticalAlign::Bottom => top + height - inset_y - self.text_height(lines, body),
        }
    }

    /// The x where one line of column `c` starts, honoring the column's
    /// alignment.
    fn line_x(&self, line: &[Word], c: usize, xs: &[f32], widths: &[f32], style: &RowStyle) -> f32 {
        let inset_left = self.cell_inset_left(c, style);
        match style.align(c) {
            Align::Left => xs[c] + inset_left,
            Align::Center => {
                let avail = self.cell_available_width(widths[c], c, style);
                xs[c] + inset_left + (avail - self.line_width(line, style.size(c))) / 2.0
            }
            Align::Right => {
                xs[c] + widths[c] - style.inset(c) - self.line_width(line, style.size(c))
            }
        }
    }

    fn cell_inset_left(&self, column: usize, style: &RowStyle) -> f32 {
        if style.flush_first_column && column == 0 {
            0.0
        } else {
            style.inset(column)
        }
    }

    fn cell_available_width(&self, width: f32, column: usize, style: &RowStyle) -> f32 {
        (width - self.cell_inset_left(column, style) - style.inset(column)).max(1.0)
    }

    /// Cumulative left edges of columns given their widths, starting at the left
    /// content margin.
    fn column_offsets(&self, widths: &[f32]) -> Vec<f32> {
        let mut xs = Vec::with_capacity(widths.len());
        let mut x = self.left;
        for w in widths {
            xs.push(x);
            x += w;
        }
        xs
    }
}
