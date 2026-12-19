//! Measure each table once per width. The paginator assigns page breaks
//! and semantic tags. Column geometry, fragmentation and painting live in
//! separate modules.
mod columns;
mod fragment;
mod header;
mod paint;

#[cfg(test)]
pub(super) use columns::cap_widest_to_fit;
#[cfg(feature = "docx")]
pub(crate) use columns::distribute_columns;

use crate::{
    Warning,
    layout::{Element, Engine, FIT_EPSILON, LayoutResult, StructTag, Tagging, text::Word},
    model::{Cell, Table},
    theme::{
        Align, CellStyle, ColumnWidth, ColumnWidths, RowFormat, TableFormat, TableStyle,
        VerticalAlign,
    },
};
use fragment::{Cursor, Fragment};
use krilla::{color::rgb, tagging::TableHeaderScope};
use paint::Grid;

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

pub(super) struct MeasuredTable<'d> {
    style: &'d TableStyle,
    widths: Vec<f32>,
    header: Option<Row<'d>>,
    rows: Vec<Row<'d>>,
    repeat: bool,
    pub height: f32,
    pub start: f32,
}

impl<'d> MeasuredTable<'d> {
    pub(super) fn into_body(self) -> (super::Body<'d>, f32, f32) {
        let (height, start) = (self.height, self.start);
        (super::Body::Table(self), height, start)
    }

    /// An attached first row may need to share a fresh page with a heading.
    pub(super) fn start_in(&self, room: f32) -> f32 {
        if self.start <= room + FIT_EPSILON {
            return self.start;
        }
        self.header.as_ref().map_or(0., |r| r.start) + self.rows.first().map_or(0., |r| r.fragment)
    }
}

struct Row<'d> {
    band: Option<header::Band>,
    cells: &'d [Cell],
    content: Vec<CellLines>,
    padding: f32,
    minimum: f32,
    height: f32,
    start: f32,
    split: bool,
    fragment: f32,
    constrained: bool,
    overflow: Option<usize>,
}

struct CellLines {
    shortened: bool,
    lines: Vec<Vec<Word>>,
    first_height: f32,
    advance: f32,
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
        (0..columns)
            .map(|c| self.text_height(1, style.size(c)))
            .fold(0.0, f32::max)
            + 2.0 * style.inset_y
    }

    pub(super) fn measure_table<'d>(&self, table: &'d Table, width: f32) -> MeasuredTable<'d> {
        self.measure_banded(table, width, &[])
    }

    pub(super) fn measure_banded<'d>(
        &self,
        table: &'d Table,
        width: f32,
        groups: &[crate::model::HeaderGroup],
    ) -> MeasuredTable<'d> {
        let columns = table.columns();
        let style = &table.style;
        if columns == 0 {
            return MeasuredTable {
                style,
                widths: vec![],
                header: None,
                rows: vec![],
                repeat: false,
                height: 0.,
                start: 0.,
            };
        }
        let widths = self.column_widths(table, columns, width);
        let capacity = self.bottom - self.top;
        let header = table.has_header().then(|| {
            let header_style = self.row_style(style, true, None);
            let mut row = self.measure_row(&table.headers, &widths, &header_style, capacity);
            if !groups.is_empty() {
                self.add_band(&mut row, groups, &widths, &header_style, capacity);
            }
            row
        });
        let body = self.row_style(style, false, None);
        let fragment = self.fragment_height(&body, columns);
        let repeat = header
            .as_ref()
            .is_some_and(|h| !h.split && h.height + fragment <= capacity + FIT_EPSILON);
        let header_height = header.as_ref().map_or(0., |r| r.height);
        let room = if repeat {
            capacity - header_height
        } else {
            capacity
        };
        let rows: Vec<_> = table
            .rows
            .iter()
            .map(|cells| self.measure_row(cells, &widths, &body, room))
            .collect();
        let height = header_height + rows.iter().map(|r| r.height).sum::<f32>();
        let start = match &header {
            Some(head) if !repeat => head.start,
            _ => header_height + rows.first().map_or(0., |r| r.start),
        };
        MeasuredTable {
            style,
            widths,
            header,
            rows,
            repeat,
            height,
            start,
        }
    }

    fn cell_words(&self, cell: &Cell, style: &RowStyle, column: usize) -> Vec<Word> {
        let size = style.size(column);
        let format = style.cell(column);
        let mut words = self.tokenize_with_feature(
            cell.inlines(),
            style.bold,
            style.italic,
            size,
            format.font_feature,
        );
        if format.fractions {
            self.format_fractions(&mut words, size);
        }
        words
    }

    fn measure_row<'d>(
        &self,
        cells: &'d [Cell],
        widths: &[f32],
        style: &RowStyle,
        capacity: f32,
    ) -> Row<'d> {
        let padding = 2. * style.inset_y;
        let room = (capacity - padding).max(0.);
        let exact = style.format.and_then(|f| f.height);
        let mut minimum = exact.map_or(style.row_min_height, |h| (h - padding).max(0.));
        let mut checkbox = 0_f32;
        let mut overflow = None;
        for (c, cell) in cells.iter().enumerate() {
            match cell {
                Cell::Checkbox(checked) => {
                    checkbox = checkbox.max(self.theme.checkbox.table_side(*checked))
                }
                Cell::Spacer(height) => minimum = minimum.max(*height),
                Cell::FillIn => minimum = minimum.max(self.theme.table.fill_in_min_height),
                _ => {}
            }
            if exact.is_some_and(|h| minimum.max(checkbox) + padding > h + FIT_EPSILON) {
                overflow.get_or_insert(c + 1);
            }
        }
        let max_pages = self.remaining.max_spacer_pages;
        let constrained = !minimum.is_finite() || minimum > max_pages as f32 * room + FIT_EPSILON;
        if constrained {
            minimum = if max_pages == 0 { 0. } else { room };
        }
        // A checkbox is content even when optional writing space is disabled.
        minimum = minimum.max(checkbox.min(room));
        let mut height = minimum;
        let mut first = checkbox;
        let content: Vec<CellLines> = widths
            .iter()
            .enumerate()
            .map(|(c, &width)| {
                let size = style.size(c);
                let cell = cells.get(c);
                let first_height = self.text_height(1, size);
                let advance = size * self.theme.spacing.line_height;
                let mut shortened = false;
                let lines = match cell {
                    Some(cell @ Cell::Text(inlines)) if !inlines.is_empty() => {
                        let available = self.cell_available_width(width, c, style);
                        let mut lines = self.wrap(self.cell_words(cell, style, c), available, size);
                        if let Some(max) = style.cell(c).max_lines {
                            shortened =
                                self.ellipsize(&mut lines, usize::from(max), available, size);
                        }
                        height = height.max(self.text_height(lines.len(), size));
                        first = first.max(first_height);
                        lines
                    }
                    Some(Cell::Checkbox(_) | Cell::Spacer(_) | Cell::FillIn) => Vec::new(),
                    _ if exact.is_some() => Vec::new(),
                    _ => {
                        height = height.max(first_height);
                        Vec::new()
                    }
                };
                if exact.is_some_and(|h| height + padding > h + FIT_EPSILON) {
                    overflow.get_or_insert(c + 1);
                }
                CellLines {
                    shortened,
                    lines,
                    first_height,
                    advance,
                }
            })
            .collect();
        height += padding;
        if exact.is_some_and(|h| {
            !h.is_finite()
                || h <= 0.
                || (height - h).abs() > FIT_EPSILON
                || h > capacity + FIT_EPSILON
        }) {
            overflow.get_or_insert(1);
        }
        let split = height > capacity + FIT_EPSILON;
        let fragment = first
            .max(minimum.min(self.text_height(1, style.size)))
            .min(room)
            + padding;
        // An exact row cannot split to accommodate a preceding heading.
        let fragment = if exact.is_some() && !split {
            height
        } else {
            fragment
        };
        let start = if split { fragment } else { height };
        Row {
            band: None,
            cells,
            content,
            padding,
            minimum,
            height,
            start,
            split,
            fragment,
            constrained,
            overflow,
        }
    }

    pub(super) fn layout_table(&mut self, table: &MeasuredTable, attached: bool) -> LayoutResult {
        let columns = table.widths.len();
        if columns == 0 {
            return Ok(());
        }
        let grid = Grid {
            xs: self.column_offsets(&table.widths),
            widths: &table.widths,
        };
        let style = table.style;
        if let ColumnWidths::Custom(specs) = &style.columns
            && specs.iter().zip(&table.widths).any(|(spec, actual)| {
                matches!(spec, ColumnWidth::Absolute(requested)
                    if !requested.is_finite() || (requested - actual).abs() > FIT_EPSILON)
            })
        {
            self.warnings.insert(Warning::WidthConstrained);
        }
        let first_page = self.pages.len() - 1;
        let first_element = self.pages[first_page].elements.len();
        self.structure.open(StructTag::Table);
        let header_style = self.row_style(style, true, None);
        let group_count = table
            .header
            .as_ref()
            .and_then(|r| r.band.as_ref())
            .map_or(0, |b| b.groups.len());
        let repeat_tags = vec![Tagging::Artifact; columns + group_count];
        let stripe = usize::from(self.table_format(style).is_some_and(|f| f.stripe_even));
        let header = table.header.iter().map(|r| (true, r));
        let body = table.rows.iter().map(|r| (false, r));
        for (index, (is_header, row)) in header.chain(body).enumerate() {
            if let Some(column) = row.overflow {
                self.warnings.insert(Warning::RowOverflow {
                    block: self.block_pages.len(),
                    row: index + 1,
                    column,
                });
            }
            if row.constrained {
                self.warnings.insert(Warning::RowHeightConstrained);
            }
            let striped = !is_header
                && style.striped
                && (index - usize::from(table.header.is_some())) % 2 == stripe;
            let row_style = self.row_style(
                style,
                is_header,
                striped.then_some(self.theme.palette.highlight),
            );
            let scope = is_header.then_some(TableHeaderScope::Column);
            let tags = match &row.band {
                Some(band) => self.band_structure(band),
                None => self.push_row_structure(scope, columns),
            };
            let first = index == usize::from(table.header.is_some());
            let split = row.split
                || (attached
                    && !is_header
                    && first
                    && self.needs_break(row.height)
                    && !self.needs_break(row.fragment));
            let mut cursor = split.then(|| Cursor::new(row));
            let need = if is_header && !attached {
                table.start
            } else if split {
                row.fragment
            } else {
                row.start
            };
            let mut next_page = self.needs_break(need);
            loop {
                if next_page {
                    self.new_page()?;
                    if !is_header && let Some(head) = &table.header {
                        if table.repeat {
                            self.paint_row(
                                &grid,
                                head,
                                &Fragment::whole(head),
                                &header_style,
                                &repeat_tags,
                            )?;
                        } else {
                            self.warnings.insert(Warning::HeaderNotRepeated);
                        }
                    }
                }
                let fragment = if let Some(cursor) = &mut cursor {
                    cursor.take(self.bottom - self.y)
                } else {
                    Fragment::whole(row)
                };
                self.paint_row(&grid, row, &fragment, &row_style, &tags)?;
                if fragment.last {
                    break;
                }
                next_page = true;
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
        Ok(())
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
}
