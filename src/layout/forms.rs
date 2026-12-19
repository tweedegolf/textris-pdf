//! Print geometry, accessible text and heading semantics.
use super::*;
use crate::{
    Color,
    build::{Textris, cell},
    fonts::test_fonts,
    model::{Cell, GroupedTable, HeaderGroup, Inline, Table},
    render::RenderError,
    theme::{CellStyle, ColumnWidth, ColumnWidths, Rule, TableFormat, TableStyle},
};

fn paragraph(s: &str) -> Block {
    Block::Paragraph(vec![Inline::new(s)])
}

fn runs(page: &Page) -> impl Iterator<Item = &TextElement> {
    page.elements.iter().filter_map(|e| {
        if let Element::Text(t) = e {
            Some(t)
        } else {
            None
        }
    })
}

fn form(rows: Vec<Vec<Cell>>) -> Table {
    let n = rows[0].len();
    let mut format = TableFormat {
        fixed_layout: true,
        ..Default::default()
    };
    format.body.height = Some(23.);
    format.body.inset_y = Some(3.);
    format.body.cells = vec![CellStyle::default(); n];
    Table {
        headers: vec![],
        rows,
        style: TableStyle {
            columns: ColumnWidths::custom(vec![ColumnWidth::Fraction(1); n]),
            format: Some(Box::new(format)),
            header: false,
            striped: false,
            ..TableStyle::data()
        },
    }
}

#[test]
fn sheets_reserve_the_bottom_and_end_without_a_trailing_page() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("Intro").spacer(360.);
    let column = Block::Table(form(vec![vec![cell("row")]; 25]));
    for _ in 0..2 {
        doc.push_block(Block::Sheet {
            body: vec![
                paragraph("Title"),
                Block::Columns {
                    columns: vec![vec![column.clone()], vec![]],
                    gap: 16.,
                },
            ],
            bottom: vec![paragraph("Total")],
        });
    }
    let built = doc.build();
    let pages = layout(&built, &fonts);
    assert!(pages.warnings.is_empty());
    assert_eq!(pages.block_pages, [0, 0, 1, 2]);
    assert_eq!(pages.len(), 3);
    for page in &pages[1..] {
        let rows: Vec<_> = runs(page).filter(|t| t.text == "row").collect();
        assert_eq!(rows.len(), 25);
        assert!((rows[24].baseline - rows[0].baseline - 24. * 23.).abs() < FIT_EPSILON);
        let last = runs(page).last().unwrap();
        assert_eq!(last.text, "Total");
        assert!(last.baseline > built.theme.page.content_bottom() - 12.);
    }
}

#[test]
fn overflowing_and_stacked_sheets_cannot_be_printed() {
    let fonts = test_fonts();
    for body in [
        Block::Spacer(700.),
        Block::Columns {
            columns: vec![vec![paragraph("one")], vec![]],
            gap: 1000.,
        },
    ] {
        let mut doc = Textris::new();
        doc.push_block(Block::Sheet {
            body: vec![body],
            bottom: vec![Block::Spacer(100.)],
        });
        assert!(matches!(
            doc.render(&fonts),
            Err(RenderError::InvalidForm(Warning::InvalidSheet { block: 1 }))
        ));
    }
}

#[test]
fn an_exact_row_moves_intact_when_a_heading_leaves_too_little_room() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    let page = &doc.theme().page;
    let mut table = form(vec![vec![cell("value")]]);
    table.style.format.as_mut().unwrap().body.height =
        Some(page.content_bottom() - page.content_top());
    doc.h3("Title").push_block(Block::Table(table));
    let pages = layout(doc.document(), &fonts);
    assert_eq!(pages.block_pages, [0, 1]);
    assert!(pages.warnings.is_empty());
    assert_eq!(runs(&pages[1]).next().unwrap().text, "value");
}

#[test]
fn a_sheet_cannot_be_nested_inside_a_column() {
    let mut doc = Textris::new();
    doc.push_block(Block::Columns {
        columns: vec![vec![Block::Sheet {
            body: vec![paragraph("inner")],
            bottom: vec![],
        }]],
        gap: 0.,
    });
    assert!(matches!(
        doc.render(&test_fonts()),
        Err(RenderError::InvalidForm(Warning::InvalidSheet { block: 1 }))
    ));
}

#[test]
fn exact_height_rejects_overflow_and_locates_the_cell() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("Intro")
        .push_block(Block::Table(form(vec![vec![cell("A"), cell("1\n2\n3")]])));
    assert!(matches!(
        doc.render(&fonts),
        Err(RenderError::InvalidForm(Warning::RowOverflow {
            block: 2,
            row: 1,
            column: 2
        }))
    ));
}

#[test]
fn opt_in_ellipsis_preserves_the_full_accessible_value() {
    let fonts = test_fonts();
    let value = "e\u{301}".repeat(120);
    let mut table = form(vec![vec![cell(value.clone())]]);
    table.style.format.as_mut().unwrap().body.cells[0].max_lines = Some(1);
    table.style.columns = ColumnWidths::custom([ColumnWidth::Absolute(68.)]);
    let mut doc = Textris::new();
    doc.push_block(Block::Table(table));
    let pages = layout(doc.document(), &fonts);
    let first = runs(&pages[0]).next().unwrap();
    assert_eq!(first.actual_text.as_deref(), Some(value.as_str()));
    assert!(first.text.ends_with("\u{301}…"));
    doc.render(&fonts).unwrap();
}

#[test]
fn fraction_metrics_and_accessible_text_are_opt_in() {
    let fonts = test_fonts();
    let mut table = form(vec![vec![cell("8 17⁄20"), cell("17⁄20"), cell("17/20")]]);
    let cells = &mut table.style.format.as_mut().unwrap().body.cells;
    cells[0].fractions = true;
    cells[2].fractions = true;
    let mut doc = Textris::new();
    doc.push_block(Block::Table(table));
    let pages = layout(doc.document(), &fonts);
    let text: Vec<_> = runs(&pages[0]).collect();
    assert_eq!(
        text.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
        ["8", "17", "⁄", "20", "17⁄20", "17/20"]
    );
    assert!(text[1].baseline < text[2].baseline && text[2].baseline < text[3].baseline);
    assert!(text[1].size < text[2].size);
    assert_eq!(text[1].actual_text.as_deref(), Some("17⁄20"));
    assert_eq!(text[3].actual_text.as_deref(), Some(""));
    doc.render(&fonts).unwrap();
}

#[test]
fn digit_guides_respect_blank_populated_and_explicit_cells() {
    let fonts = test_fonts();
    let rule = Rule::solid(0.5, Color::new(0, 0, 0));
    let mut table = form(vec![vec![Cell::Blank, cell("0"), Cell::Digits(5, rule)]]);
    for col in &mut table.style.format.as_mut().unwrap().body.cells {
        col.subdivisions = Some((4, rule));
    }
    let mut doc = Textris::new();
    doc.push_block(Block::Table(table));
    let pages = layout(doc.document(), &fonts);
    assert_eq!(
        pages[0]
            .elements
            .iter()
            .filter(|e| matches!(e, Element::Stroke { .. }))
            .count(),
        3 + 4
    );
}

fn grouped_table() -> Table {
    let mut table = form(vec![vec![cell("A"), cell("10"), cell("5"), cell("1")]; 45]);
    table.headers = vec![cell("List"), cell("1"), cell("2"), cell("Seats")];
    table.style.header = true;
    table
}

#[test]
fn groups_must_fit_the_original_header() {
    let group = |columns| HeaderGroup {
        columns,
        title: "Group".into(),
    };
    let mut invalid = grouped_table();
    invalid.headers[1] = Cell::Checkbox(true);
    assert!(GroupedTable::new(invalid, vec![group(1..3)]).is_err());
    for groups in [
        vec![group(1..5)],
        vec![group(2..2)],
        vec![group(0..2), group(1..3)],
    ] {
        assert!(GroupedTable::new(grouped_table(), groups).is_err());
    }
}

#[test]
fn both_header_tiers_repeat_but_their_tags_do_not() {
    let fonts = test_fonts();
    let grouped = GroupedTable::new(
        grouped_table(),
        vec![HeaderGroup {
            columns: 1..3,
            title: "Round".into(),
        }],
    )
    .unwrap();
    let mut doc = Textris::new();
    doc.push_block(Block::GroupedTable(grouped));
    let pages = layout(doc.document(), &fonts);
    assert_eq!(pages.len(), 2);
    for (i, page) in pages.iter().enumerate() {
        let heading = runs(page).find(|t| t.text == "Round").unwrap();
        let lower = runs(page).find(|t| t.text == "2").unwrap();
        assert!(heading.baseline < lower.baseline);
        assert_eq!(heading.tag == Tagging::Artifact, i == 1);
        assert_eq!(lower.tag == Tagging::Artifact, i == 1);
    }
    let StructNode::Group { children, .. } = &pages.structure[0] else {
        panic!()
    };
    assert_eq!(children.len(), 47);
    assert!(matches!(&children[0], StructNode::Group { children, .. } if children.len() == 3));
    assert!(matches!(&children[1], StructNode::Group { children, .. } if children.len() == 2));
    doc.render(&fonts).unwrap();
}

#[cfg(feature = "markdown-parser")]
#[test]
fn named_form_presets_check_the_markdown_shape() {
    let mut doc = Textris::new();
    let style = form(vec![vec![Cell::Blank, Cell::Blank]]).style;
    doc.theme_mut()
        .table_styles
        .insert("field".into(), style.clone());
    let mut inherited = style;
    inherited.header = true;
    doc.theme_mut().table.format = inherited.format.take();
    doc.theme_mut()
        .table_styles
        .insert("field-header".into(), inherited);
    for invalid in [
        "{ style = field-header }\n| one | two |",
        "{ style = field }\n| only one |",
        "{ style = field }\n| one | two |\n| --- | --- |",
        "{ style = field, widths = \"1fr 1fr\" }\n| a | b |",
    ] {
        let error = doc.push_markdown(invalid, &Default::default()).unwrap_err();
        assert_eq!(error.line, 1);
        assert!(error.message.contains("field"));
    }
    assert!(doc.document().blocks.is_empty());
}

#[cfg(feature = "markdown-parser")]
#[test]
fn chapter_styles_keep_rules_numbers_and_running_titles_in_sync() {
    use crate::theme::{BlockStyle, Numbering};
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.theme_mut().block_styles.insert(
        "chapter".into(),
        BlockStyle {
            text: Some(TextStyle::Heading(2)),
            numbering: Some(Numbering {
                prefix: "Part ".into(),
                suffix: " — ".into(),
                restart: true,
            }),
            running_title: Some("Short".into()),
            rule_above: Some(Rule::solid(1., Color::new(0, 0, 0))),
            rule_gap_above: Some(10.),
            ..Default::default()
        },
    );
    doc.header_left(crate::model::SectionContent::RunningTitle);
    doc.heading_numbered(1, "Prior").spacer(660.);
    doc.push_markdown_with_slots(
        "{ style = chapter, numbered, label = item }\n# Full title\n\n@slot(part)\n\nAfter",
        &Default::default(),
        [(
            "part",
            vec![Block::Sheet {
                body: vec![paragraph("Content")],
                bottom: vec![Block::Paragraph(vec![Inline {
                    section_ref: Some("item".into()),
                    ..Inline::new("??")
                }])],
            }],
        )]
        .into(),
    )
    .unwrap();
    let built = doc.clone().build();
    let pages = layout(&built, &fonts);
    assert_eq!(pages.running_titles(), ["1. Prior", "Short", "Short"]);
    assert_eq!(pages.outline[1].title, "Part 1 — Full title");
    assert!(runs(&pages[1]).any(|r| r.text == "1"));
    assert!(
        !pages[0]
            .elements
            .iter()
            .any(|e| matches!(e, Element::Stroke { .. }))
    );
    assert!(
        pages[1]
            .elements
            .iter()
            .any(|e| matches!(e, Element::Stroke { .. }))
    );
    doc.render(&fonts).unwrap();
}
