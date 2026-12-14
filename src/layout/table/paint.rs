//! Paint a positioned row fragment. No wrapping or pagination happens here.
use super::{
    Cell, Element, Engine, LayoutResult, Row, RowStyle, Tagging, Word, fragment::Fragment,
};
use crate::{
    fonts::Style,
    layout::rule_element,
    theme::{Align, Borders, VerticalAlign},
};

pub(super) struct Grid<'a> {
    pub xs: Vec<f32>,
    pub widths: &'a [f32],
}

impl Engine<'_> {
    pub(super) fn paint_row(
        &mut self,
        grid: &Grid,
        row: &Row,
        fragment: &Fragment,
        style: &RowStyle,
        tags: &[Tagging],
    ) -> LayoutResult {
        let (xs, widths) = (&grid.xs, grid.widths);
        let (top, height) = (self.y, fragment.height);
        self.decorate_row(grid, top, height, style)?;
        for (c, lines) in fragment.lines.iter().enumerate() {
            self.current_tag = tags[c];
            match row.cells.get(c) {
                Some(Cell::Checkbox(checked)) if fragment.first => {
                    self.cell_checkbox(xs[c], top, widths[c], height, *checked)?
                }
                Some(Cell::FillIn) if fragment.last => {
                    self.push_fill_in_line(c, xs, widths, style, top + height)?
                }
                _ => {}
            }
            if lines.is_empty() {
                continue;
            }
            let size = style.size(c);
            let mut y = if fragment.first && fragment.last {
                self.cell_text_top(top, height, lines.len(), style, size)
            } else {
                top + style.inset_y
            };
            for line in *lines {
                let x = self.line_x(line, c, xs, widths, style);
                self.draw_line(
                    line,
                    x,
                    y,
                    size,
                    style.cell(c).color.unwrap_or(self.theme.palette.text),
                )?;
                y += row.content[c].advance;
            }
        }
        self.y += height;
        Ok(())
    }

    fn cell_checkbox(&mut self, x: f32, y: f32, w: f32, h: f32, checked: bool) -> LayoutResult {
        let side = self.theme.checkbox.table_side(checked).min(w).min(h);
        self.draw_checkbox(
            x + (w - side) / 2.0,
            y + (h - side) / 2.0,
            side,
            checked,
            self.current_tag,
        )
    }

    fn borders(&mut self, x: f32, y: f32, w: f32, h: f32, borders: Borders) -> LayoutResult {
        for (rule, a, b) in [
            (borders.top, (x, y), (x + w, y)),
            (borders.bottom, (x, y + h), (x + w, y + h)),
            (borders.left, (x, y), (x, y + h)),
            (borders.right, (x + w, y), (x + w, y + h)),
        ] {
            if let Some(rule) = rule {
                self.push(rule_element(rule, a, b))?;
            }
        }
        Ok(())
    }

    /// Emit row and cell fills before drawing borders and subdivisions.
    fn decorate_row(
        &mut self,
        grid: &Grid,
        top: f32,
        height: f32,
        style: &RowStyle,
    ) -> LayoutResult {
        let (xs, widths) = (&grid.xs, grid.widths);
        let columns = widths.len();
        if let Some(fill) = style.fill {
            let start = xs[0];
            let end = xs[columns - 1] + widths[columns - 1];
            self.push(Element::Rect {
                x: start,
                y: top,
                w: end - start,
                h: height,
                fill,
            })?;
        }
        let Some(format) = style.format else {
            return Ok(());
        };
        for c in 0..columns {
            if let Some(fill) = style.cell(c).background {
                self.push(Element::Rect {
                    x: xs[c],
                    y: top,
                    w: widths[c],
                    h: height,
                    fill,
                })?;
            }
        }
        for c in 0..columns {
            let cell = style.cell(c);
            let x = xs[c];
            self.borders(x, top, widths[c], height, cell.borders)?;
            if c > 0
                && let Some(rule) = format.separators
            {
                self.push(rule_element(rule, (x, top), (x, top + height)))?;
            }
            if let Some(rule) = cell.center_rule {
                let y = top + height / 2.;
                self.push(rule_element(rule, (x, y), (x + widths[c], y)))?;
            }
            if let Some((n, rule)) = cell.subdivisions {
                for j in 1..n {
                    let at = x + widths[c] * f32::from(j) / f32::from(n);
                    self.push(rule_element(rule, (at, top), (at, top + height)))?;
                }
            }
        }
        self.borders(xs[0], top, widths.iter().sum(), height, format.borders)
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
    ) -> LayoutResult {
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
        })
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
}
