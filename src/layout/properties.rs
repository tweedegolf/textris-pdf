//! Reproducible, generated form layouts. Each seed is independent so a
//! failure can be replayed by running just that seed.
use super::*;
use crate::{
    fonts::test_fonts,
    model::{Cell, Inline, Table, TaskItem},
    theme::{CellStyle, ColumnWidth, ColumnWidths, TableFormat, TableStyle},
};

struct Case {
    state: u64,
    expected: String,
}

impl Case {
    fn pick(&mut self, n: usize) -> usize {
        self.state = self.state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.state >> 32) as usize % n
    }

    fn text(&mut self) -> Vec<Inline> {
        let mut text = String::new();
        for _ in 0..=self.pick(24) {
            let letter = (b'A' + self.pick(26) as u8) as char;
            self.expected.push(letter);
            text.push(letter);
            text.push_str(["", " ", "\n"][self.pick(3)]);
        }
        vec![Inline::new(text)]
    }

    fn form(&mut self) -> Document {
        let mut doc = Document::default();
        let theme = &mut doc.theme;
        theme.page.margin_x = self.pick(25) as f32;
        theme.page.margin_y = self.pick(25) as f32;
        theme.page.width = 2. * theme.page.margin_x + 60. + self.pick(380) as f32;
        theme.page.height = 2. * theme.page.margin_y + 35. + self.pick(290) as f32;
        theme.spacing.line_height = 1.15 + self.pick(10) as f32 / 10.;
        theme.spacing.trim_leading = self.pick(2) == 0;
        theme.font_size.body = 7. + self.pick(10) as f32;
        let mut format = TableFormat::default();
        format.body.inset_y = Some(self.pick(6) as f32);
        format.body.min_height = Some(self.pick(180) as f32);
        format.body.cells.push(CellStyle {
            font_size: Some(7. + self.pick(14) as f32),
            ..Default::default()
        });
        format.header.min_height = Some(self.pick(70) as f32);
        let columns = match self.pick(3) {
            0 => ColumnWidths::Auto,
            1 => ColumnWidths::Labels,
            _ => ColumnWidths::Custom(vec![
                ColumnWidth::Absolute(32.),
                ColumnWidth::Fraction(1),
                ColumnWidth::Fraction(2),
            ]),
        };
        doc.blocks.push(Block::Heading {
            level: 3,
            content: self.text(),
            numbered: false,
            label: None,
        });
        let mut table = Table {
            style: TableStyle {
                columns,
                format: Some(Box::new(format)),
                ..TableStyle::data()
            },
            headers: vec![Cell::Text(self.text())],
            rows: Vec::new(),
        };
        for _ in 0..=self.pick(4) {
            let checked = self.pick(2) == 0;
            let mut row = vec![Cell::Text(self.text()), Cell::Checkbox(checked)];
            self.expected.push(if checked { '+' } else { '-' });
            if self.pick(3) != 0 {
                row.push(Cell::Text(self.text()));
            }
            table.rows.push(row);
        }
        let mut block = Block::Table(table);
        for _ in 0..self.pick(4) {
            block = if self.pick(2) == 0 {
                Block::Box {
                    style: BoxStyle::default(),
                    content: vec![block],
                }
            } else {
                Block::Columns {
                    columns: vec![vec![block], vec![Block::Paragraph(self.text())]],
                    gap: self.pick(30) as f32,
                }
            };
        }
        doc.blocks.push(block);
        doc.blocks.push(if self.pick(2) == 0 {
            Block::VerticalFill
        } else {
            Block::PageBreak
        });
        // Task markers are decorative. Only table checkboxes carry replacement text.
        doc.blocks.push(Block::TaskList(vec![TaskItem {
            checked: true,
            content: self.text(),
        }]));
        doc.blocks.push(Block::BulletList(vec![self.text()]));
        doc
    }
}

// Read by structure id so interleaved fragments of neighboring cells
// reassemble in logical order. Repeated headers must be artifacts.
fn payload(layout: &Layout) -> String {
    let mut leaves = vec![String::new(); layout.nodes];
    for element in layout.iter().flat_map(|page| &page.elements) {
        match element {
            Element::Text(t) => {
                assert!(t.x.is_finite() && t.baseline.is_finite());
                if let Tagging::Content(id) = t.tag {
                    leaves[id].extend(t.text.chars().filter(char::is_ascii_uppercase));
                }
            }
            Element::Rect { x, y, w, h, .. } => {
                assert!([x, y, w, h].iter().all(|v| v.is_finite()));
            }
            Element::Stroke {
                points,
                actual_text,
                ..
            } => {
                assert!(points.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
                if let Some((id, label)) = actual_text {
                    leaves[*id].push(if *label == "[x]" { '+' } else { '-' });
                }
            }
        }
    }
    leaves.concat()
}

#[test]
fn generated_forms_finish_and_preserve_tagged_content() {
    let fonts = test_fonts();
    for seed in 0..160 {
        let mut case = Case {
            state: seed,
            expected: String::new(),
        };
        let doc = case.form();
        let mut limits = Limits {
            max_pages: 512,
            max_elements: 50_000,
            ..Limits::default()
        };
        let pages = layout_with_limits(&doc, &fonts, &limits)
            .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert_eq!(payload(&pages), case.expected, "seed {seed}");
        assert_eq!(pages.block_pages.len(), doc.blocks.len());
        assert_eq!(pages.block_tops.len(), doc.blocks.len());
        assert!(pages.block_pages.is_sorted());
        assert!(pages.block_pages.iter().all(|p| *p < pages.len()));
        assert!(pages.block_tops.iter().all(|y| y.is_finite()));
        if seed % 10 == 0 {
            let output = crate::render::render_with_diagnostics(&pages, &doc, &fonts)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            assert!(output.bytes.starts_with(b"%PDF-"));
            assert!(pages.warnings.is_subset(&output.warnings));

            limits.max_pages = pages.len();
            limits.max_elements = pages.iter().map(|p| p.elements.len()).sum();
            layout_with_limits(&doc, &fonts, &limits).unwrap();
            limits.max_elements -= 1;
            assert_eq!(
                layout_with_limits(&doc, &fonts, &limits).unwrap_err(),
                LimitError::Elements,
                "seed {seed}"
            );
        }
    }
}
