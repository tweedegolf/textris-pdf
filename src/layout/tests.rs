use super::*;
use crate::theme::Align;
use crate::{
    build::{Textris, cell},
    fonts::test_fonts,
    theme::{ColumnWidth, ColumnWidths, TableStyle, Theme},
};

fn texts(page: &Page) -> Vec<&TextElement> {
    page.elements
        .iter()
        .filter_map(|e| match e {
            Element::Text(t) => Some(t),
            _ => None,
        })
        .collect()
}

#[test]
fn simple_document_lays_out_on_one_page() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h1("Title");
    doc.paragraph("A short paragraph.");
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.len(), 1);
    assert!(!pages[0].elements.is_empty());
}

#[test]
fn text_stays_within_the_content_box() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.h1("Title");
    doc.h3("1. Section");
    doc.paragraph("Some body text here.");
    let pages = layout(&doc.build(), &fonts);
    for page in pages.iter() {
        for text in texts(page) {
            assert!(text.x >= theme.page.content_left() - 0.01, "x={}", text.x);
            assert!(text.baseline >= theme.page.content_top());
            assert!(text.baseline <= theme.page.content_bottom() + 0.01);
        }
    }
}

#[test]
fn long_paragraph_wraps_onto_multiple_lines() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("word ".repeat(200));
    let pages = layout(&doc.build(), &fonts);
    let baselines: std::collections::BTreeSet<_> = pages
        .iter()
        .flat_map(|p| texts(p))
        .map(|t| (t.baseline * 100.0) as i64)
        .collect();
    assert!(baselines.len() > 1, "expected multiple lines");
}

#[test]
fn content_overflowing_a_page_starts_a_new_one() {
    let fonts = test_fonts();
    // Many task-list items force a page break.
    let mut doc = Textris::new();
    doc.h1("T");
    doc.task_list((0..120).map(|i| (true, format!("item number {i}"))));
    let pages = layout(&doc.build(), &fonts);
    assert!(
        pages.len() >= 2,
        "expected pagination, got {} pages",
        pages.len()
    );
}

/// Lay out a table whose single body row is much taller than its one line of
/// text, so the row's vertical alignment is visible. Returns the row's extent
/// (from its stripe rectangle) and the cell's baseline.
fn tall_row_metrics(valign: crate::theme::VerticalAlign) -> ((f32, f32), f32) {
    let fonts = test_fonts();
    let style = TableStyle {
        row_min_height: Some(60.0),
        valign,
        ..TableStyle::data()
    };
    // The cell mixes caps, ascenders and descenders.
    let mut doc = Textris::new();
    doc.table_styled(&style, ["H"], [["Agpy"]]);
    let pages = layout(&doc.build(), &fonts);

    let extent = pages[0]
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Rect { y, h, .. } => Some((*y, *h)),
            _ => None,
        })
        .expect("striped body row");
    let baseline = texts(&pages[0])
        .into_iter()
        .find(|t| t.text == "Agpy")
        .expect("body cell text")
        .baseline;
    (extent, baseline)
}

#[test]
fn table_cell_text_is_top_aligned_by_default() {
    use crate::{fonts::Style, theme::VerticalAlign};
    let fonts = test_fonts();
    let theme = Theme::default();

    assert_eq!(TableStyle::data().valign, VerticalAlign::Top);
    let ((top, _), baseline) = tall_row_metrics(VerticalAlign::Top);

    // The line box starts at the top inset, so the tallest ascender still
    // clears the cell padding.
    let expected = top + theme.table.inset_y + fonts.ascent(Style::Regular, theme.font_size.body);
    assert!(
        (baseline - expected).abs() < 0.01,
        "baseline ({baseline}) should sit one ascent below the top inset ({expected})"
    );
}

#[test]
fn table_valign_middle_centers_cell_text_on_its_cap_band() {
    use crate::{fonts::Style, theme::VerticalAlign};
    let fonts = test_fonts();
    let theme = Theme::default();

    let ((top, height), baseline) = tall_row_metrics(VerticalAlign::Middle);

    // The cap-height band (cap top -> baseline) is centered in the row, so the
    // text is optically centered rather than riding high in the cell.
    let cap = fonts.cap_height(Style::Regular, theme.font_size.body);
    let cap_center = baseline - cap / 2.0;
    let row_center = top + height / 2.0;
    assert!(
        (cap_center - row_center).abs() < 0.01,
        "cap band center ({cap_center}) should sit at the row center ({row_center})"
    );
}

#[test]
fn table_valign_bottom_aligns_cell_text_to_the_bottom_inset() {
    use crate::{fonts::Style, theme::VerticalAlign};
    let fonts = test_fonts();
    let theme = Theme::default();
    let size = theme.font_size.body;

    let ((top, height), baseline) = tall_row_metrics(VerticalAlign::Bottom);

    // The line box ends at the bottom inset, so the deepest descender still
    // clears the cell padding.
    let line_h = size * theme.spacing.line_height;
    let expected = top + height - theme.table.inset_y - line_h + fonts.ascent(Style::Regular, size);
    assert!(
        (baseline - expected).abs() < 0.01,
        "baseline ({baseline}) should sit one line box above the bottom inset ({expected})"
    );
}

#[test]
fn data_table_stripes_alternate_rows() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.table(["h"], [["r0"], ["r1"], ["r2"], ["r3"]]);
    let pages = layout(&doc.build(), &fonts);
    let rects = pages[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Rect { .. }))
        .count();
    // Four body rows -> rows 0 and 2 are striped.
    assert_eq!(rects, 2);
}

#[test]
fn column_widths_follow_content_not_an_equal_split() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let mut doc = Textris::new();
    doc.table(
        ["", "common name", "species", "strike", "region"],
        [
            [
                "1",
                "PeacockPeacockPeacockPeacockPeacock",
                "Odontodactylus scyllarus",
                "smasher",
                "Indo-Pacific",
            ],
            [
                "2",
                "Zebra",
                "Lysiosquillina maculata",
                "spearer",
                "Indo-Pacific",
            ],
        ],
    );
    let d = doc.build();
    let crate::model::Block::Table(t) = &d.blocks[0] else {
        panic!("expected a table");
    };
    let widths = engine.column_widths(t, t.columns(), theme.page.content_width());

    // Columns still fill the full content width exactly.
    let sum: f32 = widths.iter().sum();
    assert!(
        (sum - theme.page.content_width()).abs() < 0.5,
        "columns should fill the content width, got {sum}"
    );

    // The content-heavy "common name" column must be clearly wider than the
    // sparse "strike" column.
    assert!(
        widths[1] > widths[3] * 1.5,
        "common name ({}) should be much wider than strike ({})",
        widths[1],
        widths[3]
    );

    // And "common name" must be wide enough to hold its long word without breaking.
    let (min_content_width, _) = engine.column_metrics(t, 1, t.has_header());
    assert!(
        widths[1] >= min_content_width + 2.0 * theme.table.inset_x,
        "common name should fit its widest word on one line"
    );
}

#[test]
fn table_style_overrides_font_size_and_row_height() {
    use crate::theme::TableStyle;

    let fonts = test_fonts();
    let theme = Theme::default();

    // A table whose cells use a larger font and a taller minimum row.
    let big = TableStyle {
        font_size: Some(theme.font_size.body * 2.0),
        row_min_height: Some(theme.table.row_min_height * 3.0),
        ..TableStyle::data()
    };
    let mut doc = Textris::new();
    doc.table_styled(&big, ["h"], [["cell"]]);
    let pages = layout(&doc.build(), &fonts);

    // Cell text is drawn at the overridden size.
    let has_big_text = texts(&pages[0])
        .iter()
        .any(|t| t.text == "cell" && (t.size - theme.font_size.body * 2.0).abs() < 0.01);
    assert!(
        has_big_text,
        "cell text should use the overridden font size"
    );

    // The taller row_min_height produces a taller striped rect than the
    // default style would for the same content.
    let plain = TableStyle::data();
    let mut plain_doc = Textris::new();
    plain_doc.table_styled(&plain, ["h"], [["cell"]]);
    let plain_pages = layout(&plain_doc.build(), &fonts);

    let row_h = |pages: &[Page]| {
        pages[0]
            .elements
            .iter()
            .filter_map(|e| match e {
                Element::Rect { h, .. } => Some(*h),
                _ => None,
            })
            .fold(0.0_f32, f32::max)
    };
    assert!(
        row_h(&pages) > row_h(&plain_pages),
        "overridden row_min_height should make rows taller"
    );
}

#[test]
fn custom_column_widths_honor_absolute_and_split_fractions() {
    use crate::theme::{ColumnWidth, ColumnWidths, TableStyle};

    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);

    // Four columns: content-sized, a 3:7 fractional split, and a fixed 120pt.
    let style = TableStyle {
        columns: ColumnWidths::custom([
            ColumnWidth::Auto,
            ColumnWidth::Fraction(3),
            ColumnWidth::Fraction(7),
            ColumnWidth::Absolute(120.0),
        ]),
        ..TableStyle::data()
    };
    let mut doc = Textris::new();
    doc.table_styled(&style, ["a", "b", "c", "d"], [["1", "22", "333", "4444"]]);
    let d = doc.build();
    let crate::model::Block::Table(t) = &d.blocks[0] else {
        panic!("expected a table");
    };
    let total = theme.page.content_width();
    let widths = engine.column_widths(t, t.columns(), total);

    // The absolute column is exactly its requested width.
    assert!(
        (widths[3] - 120.0).abs() < 0.01,
        "absolute column: {}",
        widths[3]
    );

    // The two fractional columns split the leftover 3:7.
    assert!(
        (widths[2] / widths[1] - 7.0 / 3.0).abs() < 0.01,
        "fraction split 3:7, got {} : {}",
        widths[1],
        widths[2]
    );

    // The auto column sizes to its (small) content, not a fraction share.
    assert!(
        widths[0] < widths[1],
        "auto ({}) < fraction ({})",
        widths[0],
        widths[1]
    );

    // All columns together fill the content width.
    let sum: f32 = widths.iter().sum();
    assert!(
        (sum - total).abs() < 0.5,
        "columns should fill width, got {sum}"
    );
}

#[test]
fn auto_column_header_words_survive_content_width_scaling() {
    let fonts = test_fonts();
    let style = TableStyle {
        columns: ColumnWidths::custom([
            ColumnWidth::Auto,
            ColumnWidth::Fraction(1),
            ColumnWidth::Auto,
        ]),
        ..TableStyle::data()
    };

    let auto_headers = [
        ("auto columns", "shouldn't wrap"),
        ("index", "score"),
        ("smasher", "max length"),
        ("priority level", "final score"),
        ("row number", "status"),
        ("spearer", "notes"),
        ("club", "strike duration"),
        ("id", "outcome value"),
        ("habitat", "cavitation bubble"),
        ("rank", "total"),
        ("position", "result"),
        ("burrow", "impact force"),
        ("sequence number", "summary"),
        ("entry id", "measurement value"),
        ("specimen", "depth"),
        ("record", "category count"),
        ("item index", "final value"),
    ];
    let col1 = "full category description text";

    for (col0, col2) in auto_headers {
        let mut doc = Textris::new();
        doc.table_styled(&style, [col0, col1, col2], Vec::<[&str; 3]>::new());
        let pages = layout(&doc.build(), &fonts);

        // Every drawn fragment must be one of the headers whole, or one of
        // their individual words, anything else is a mid-word break
        let allowed: std::collections::HashSet<&str> = [col0, col1, col2]
            .into_iter()
            .flat_map(|h| h.split(' ').chain([h]))
            .collect();
        for text in texts(&pages[0]) {
            assert!(
                allowed.contains(text.text.as_str()),
                "{col0:?} / {col2:?}: fragment {:?} looks like a mid-word break",
                text.text
            );
        }
    }
}

#[test]
fn auto_columns_keep_their_minimum_width_when_a_cell_overflows() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let style = TableStyle {
        columns: ColumnWidths::custom([
            ColumnWidth::Auto,
            ColumnWidth::Fraction(1),
            ColumnWidth::Auto,
        ]),
        ..TableStyle::data()
    };

    let overflowing_words = [
        "The-mantis-shrimp-Stomatopoda-Malacostraca-crustaceans-trinocular-depth-perception-circular-polarised-light",
        "Odontodactylus-scyllarus-peacock-mantis-shrimp-smasher-appendage-acceleration-cavitation-bubble-collapse",
        "Gonodactylus-smithii-spearer-burrow-defended-territory-aggressive-visual-signal-display-behaviour-noted-daily",
        "Lysiosquillina-maculata-zebra-mantis-shrimp-monogamous-pair-bonding-burrow-sharing-lifetime-partnership",
        "Hemisquilla-californiensis-giant-mantis-shrimp-bioluminescent-fluorescent-carapace-markings-detected-clearly",
    ];

    for word in overflowing_words {
        let mut doc = Textris::new();
        doc.table_styled(
            &style,
            ["index", "name", "final score value"],
            [["123", word, "12345"]],
        );
        let d = doc.build();
        let crate::model::Block::Table(t) = &d.blocks[0] else {
            panic!("expected a table");
        };
        let total = theme.page.content_width();
        let widths = engine.column_widths(t, t.columns(), total);

        // Auto columns must stay wide enough to hold their widest word
        for col in [0, 2] {
            let (min_content_width, _) = engine.column_metrics(t, col, t.has_header());
            assert!(
                widths[col] >= min_content_width + 2.0 * theme.table.inset_x - 0.01,
                "{word:?}: column {col} ({}) should fit its own widest word (min {})",
                widths[col],
                min_content_width + 2.0 * theme.table.inset_x
            );
        }
    }
}

#[test]
fn cap_widest_to_fit_caps_only_the_widest_columns() {
    use super::table::cap_widest_to_fit;

    // One oversized column absorbs the whole overflow.
    let mut widths = [10.0, 90.0, 300.0];
    cap_widest_to_fit(&mut widths, 250.0);
    assert_eq!(widths, [10.0, 90.0, 150.0]);

    // Two oversized columns meet at a common cap; the narrow one is untouched.
    let mut widths = [10.0, 200.0, 300.0];
    cap_widest_to_fit(&mut widths, 250.0);
    assert_eq!(widths, [10.0, 120.0, 120.0]);

    let mut widths = [f32::MAX, 10., f32::MAX];
    cap_widest_to_fit(&mut widths, 250.);
    assert_eq!(widths, [120., 10., 120.]);

    // Widths that already fit are left alone.
    let mut widths = [10.0, 20.0];
    cap_widest_to_fit(&mut widths, 100.0);
    assert_eq!(widths, [10.0, 20.0]);

    // A total narrower than every column caps them all equally, never below zero.
    let mut widths = [30.0, 40.0];
    cap_widest_to_fit(&mut widths, 20.0);
    assert_eq!(widths, [10.0, 10.0]);
    let mut widths = [30.0, 40.0];
    cap_widest_to_fit(&mut widths, -5.0);
    assert_eq!(widths, [0.0, 0.0]);
}

/// A table whose every column is index-like except one holding an unbreakable
/// word wider than the page. Only that column may be squeezed below its
/// minimum; the others keep their widest word on one line.
fn oversized_word_table(style: &TableStyle) -> crate::model::Table {
    // No break opportunity anywhere: a URL would break after its slashes and
    // hyphens.
    let long = "Hottentottententententoonstellingsterreinbeheerdersvergaderingsnotulenarchiefkastsleutelhanger";
    let mut doc = Textris::new();
    doc.table_styled(
        style,
        ["", "name", "initials", "born", "town"],
        [
            [
                "29",
                "de Jong",
                "M. (Marianne) (v)",
                "22-04-1952",
                "Utrecht",
            ],
            [
                "30",
                "Jansses",
                "J. (Joop) (m)",
                "27-07-1989",
                "'s-Gravenhage",
            ],
            ["44", "Leijtes", "L. (Leroy) (m)", "25-02-2001", long],
        ],
    );
    let d = doc.build();
    let crate::model::Block::Table(t) = &d.blocks[0] else {
        panic!("expected a table");
    };
    t.clone()
}

#[test]
fn oversized_word_squeezes_only_its_own_column() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let pad = 2.0 * theme.table.inset_x;
    let total = theme.page.content_width();

    let styles = [
        TableStyle::data(),
        TableStyle {
            columns: ColumnWidths::custom([
                ColumnWidth::Auto,
                ColumnWidth::Fraction(1),
                ColumnWidth::Fraction(1),
                ColumnWidth::Fraction(1),
                ColumnWidth::Fraction(1),
            ]),
            ..TableStyle::data()
        },
    ];
    for style in styles {
        let t = oversized_word_table(&style);
        let widths = engine.column_widths(&t, t.columns(), total);

        let sum: f32 = widths.iter().sum();
        assert!(
            (sum - total).abs() < 0.01,
            "{style:?}: columns sum to {sum}, not {total}"
        );

        for (c, &width) in widths.iter().enumerate().take(4) {
            let (min, _) = engine.column_metrics(&t, c, t.has_header());
            assert!(
                width >= min + pad - FIT_EPSILON,
                "{style:?}: column {c} ({width}) squeezed below its widest word ({})",
                min + pad
            );
        }
        let (min, _) = engine.column_metrics(&t, 4, t.has_header());
        assert!(
            widths[4] < min + pad,
            "{style:?}: the oversized column must give"
        );
    }
}

#[test]
fn column_alignment_places_cell_text_left_center_and_right() {
    use crate::{
        fonts::Style,
        theme::{Align, ColumnWidth, ColumnWidths, TableStyle},
    };

    let fonts = test_fonts();
    let theme = Theme::default();
    let size = theme.font_size.body;

    // Three equal fractional columns so the column edges are known exactly.
    let style = TableStyle {
        header: false,
        striped: false,
        columns: ColumnWidths::custom([ColumnWidth::Fraction(1); 3]),
        align: vec![Align::Left, Align::Center, Align::Right],
        ..TableStyle::data()
    };
    let mut doc = Textris::new();
    doc.table_styled(&style, ["", "", ""], [["ll", "cc", "rr"]]);
    let pages = layout(&doc.build(), &fonts);

    let w = theme.page.content_width() / 3.0;
    let inset = theme.table.inset_x;
    let x_of = |needle: &str| {
        texts(&pages[0])
            .into_iter()
            .find(|t| t.text == needle)
            .unwrap_or_else(|| panic!("cell {needle:?}"))
            .x
    };

    // Left: flush against the left inset (the default placement).
    let x0 = theme.page.content_left();
    assert!((x_of("ll") - (x0 + inset)).abs() < 0.01, "left column");

    // Center: the text midpoint sits at the cell midpoint.
    let cc_w = fonts.measure(Style::Regular, "cc", size);
    let expected = (x0 + w) + (w - cc_w) / 2.0;
    assert!((x_of("cc") - expected).abs() < 0.01, "center column");

    // Right: flush against the right inset.
    let rr_w = fonts.measure(Style::Regular, "rr", size);
    let expected = (x0 + 3.0 * w) - inset - rr_w;
    assert!((x_of("rr") - expected).abs() < 0.01, "right column");
}

#[test]
fn long_word_in_a_cell_wraps_instead_of_overflowing_the_column() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    // Two equal flex columns; a single unbreakable word far wider than one
    // column sits in the left cell.
    doc.table(["a", "b"], [["Supercalifragilisticexpialidocious", "b"]]);
    let pages = layout(&doc.build(), &fonts);

    // With two equal flex columns the left column's right edge is the midpoint
    // of the content box.
    let boundary = theme.page.content_left() + theme.page.content_width() / 2.0;

    // Text belonging to the left cell (x left of the boundary) must wrap onto
    // multiple lines and never spill past the boundary into the next column.
    let left_cell: Vec<_> = pages[0]
        .elements
        .iter()
        .filter_map(|e| match e {
            Element::Text(t) if t.x < boundary => Some(t),
            _ => None,
        })
        .collect();

    let baselines: std::collections::BTreeSet<_> = left_cell
        .iter()
        .map(|t| (t.baseline * 100.0) as i64)
        .collect();
    assert!(
        baselines.len() > 1,
        "the long word should wrap onto multiple lines, got {} line(s)",
        baselines.len()
    );

    for t in &left_cell {
        let right = t.x + fonts.measure(t.style, &t.text, t.size);
        assert!(
            right <= boundary + 0.01,
            "text overflows into the next column: right={right} boundary={boundary}"
        );
    }
}

#[test]
fn headings_are_never_orphaned_at_the_bottom_of_a_page() {
    let fonts = test_fonts();
    let theme = Theme::default();
    // Many short sections that together span several pages.
    let mut doc = Textris::new();
    doc.h1("Title");
    for n in 0..40 {
        doc.h3(format!("Section {n}"));
        doc.paragraph(format!("Some body text for section {n}."));
    }
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 2);

    for page in pages.iter() {
        let bottom_most = texts(page)
            .into_iter()
            .max_by(|a, b| a.baseline.partial_cmp(&b.baseline).unwrap());
        if let Some(text) = bottom_most {
            // A heading (rendered at the heading size) must always be
            // followed by content on the same page, so it can never be the
            // last thing on a page.
            assert!(
                (text.size - theme.font_size.h3).abs() > 0.01,
                "a heading was left stranded at the bottom of a page"
            );
        }
    }
}

#[test]
fn list_item_taller_than_a_page_flows_across_pages() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.bullet_list(["word ".repeat(2000)]);
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 2, "the item should span pages");
    for (index, page) in pages.iter().enumerate() {
        for text in texts(page) {
            assert!(
                text.baseline <= theme.page.content_bottom() + 0.01,
                "text below the bottom margin on page {index}: {}",
                text.baseline
            );
        }
    }
}

#[test]
fn box_taller_than_a_page_flows_with_a_background_per_page() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.boxed(|b| {
        b.paragraph("word ".repeat(1500));
    });
    doc.paragraph("afterwards");
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 2, "the box should span pages");

    for (index, page) in pages.iter().enumerate() {
        let segment = page.elements.iter().find_map(|e| match e {
            Element::Rect { y, h, .. } => Some((*y, *h)),
            _ => None,
        });
        // Every page holding box text carries a background segment that stays
        // within the content box and covers that text.
        let box_lines: Vec<f32> = texts(page)
            .iter()
            .filter(|t| t.text.contains("word"))
            .map(|t| t.baseline)
            .collect();
        if box_lines.is_empty() {
            continue;
        }
        let (top, height) = segment.expect("box text without a background segment");
        assert!(
            top + height <= theme.page.content_bottom() + 0.01,
            "background overflows the bottom margin on page {index}"
        );
        for baseline in box_lines {
            assert!(
                baseline >= top && baseline <= top + height,
                "box text outside its background on page {index}"
            );
        }
    }

    // The pen stays in sync: the following paragraph lands on the last page,
    // inside the content box.
    let after = pages
        .iter()
        .flat_map(|p| texts(p))
        .find(|t| t.text.contains("afterwards"))
        .expect("the paragraph after the box");
    assert!(after.baseline <= theme.page.content_bottom() + 0.01);
}

#[test]
fn heading_before_a_tall_table_stays_with_the_table_start() {
    let fonts = test_fonts();
    let theme = Theme::default();
    // A table too tall to keep together, preceded by a heading that a spacer
    // pushes toward the page bottom. Sweeping the spacer height in fine steps
    // walks the heading through the critical window at the bottom of the page.
    for step in 0..50 {
        let spacer = 480.0 + step as f32 * 4.0;
        let mut doc = Textris::new();
        doc.paragraph("top");
        doc.spacer(spacer);
        doc.h3("Data");
        doc.table_with(|t| {
            t.headers(["a", "b"]);
            for i in 0..60 {
                t.row([format!("row{i}"), "x".to_string()]);
            }
        });
        let pages = layout(&doc.build(), &fonts);
        let heading_page = page_of(&pages, "Data", theme.font_size.h3);
        let row_page = page_of(&pages, "row0", theme.font_size.body);
        assert_eq!(
            heading_page, row_page,
            "with a {spacer}pt spacer the heading was stranded"
        );
    }
}

#[test]
fn empty_headings_are_skipped() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h1("");
    doc.h2("   ");
    doc.paragraph("Body.");
    let laid_out = layout(&doc.build(), &fonts);
    assert!(
        laid_out.outline.is_empty(),
        "empty headings must not produce bookmarks"
    );
    // Only the paragraph produces text.
    let all_texts = texts(&laid_out.pages[0]);
    assert_eq!(all_texts.len(), 1);
    assert_eq!(all_texts[0].text, "Body.");
}

#[test]
fn tabs_separate_words_like_spaces() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("alpha\tbeta");
    let pages = layout(&doc.build(), &fonts);
    // The tab never reaches the shaper: the words merge back with a space.
    assert_eq!(texts(&pages[0])[0].text, "alpha beta");
}

#[test]
fn runs_are_only_spaced_where_their_text_has_whitespace() {
    use crate::build::bold;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph(
        bold("Note")
            .normal(": fill in ")
            .italic("here")
            .fill_in(40.0)
            .normal("."),
    );
    let pages = layout(&doc.build(), &fonts);

    let runs = texts(&pages[0]);
    let names: Vec<&str> = runs.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(names, ["Note", ": fill in", "here", "."]);
    let end = |t: &TextElement| t.x + fonts.measure(t.style, &t.text, t.size);
    // The space before "here" was typed in the regular run before it.
    let space = fonts.space_width(runs[1].style, runs[1].size);
    // ":" and the fill-in follow their runs directly, "here" after a space.
    assert!(
        (runs[1].x - end(runs[0])).abs() < 0.01,
        "space before \":\""
    );
    assert!((runs[2].x - end(runs[1]) - space).abs() < 0.01);
    let line = pages[0]
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Stroke { points, .. } => Some(points.clone()),
            _ => None,
        })
        .expect("the fill-in line");
    assert!(
        (line[0].0 - end(runs[2])).abs() < 0.01,
        "space before the fill-in"
    );
    assert!(
        (runs[3].x - line[1].0).abs() < 0.01,
        "space after the fill-in"
    );
}

#[test]
fn a_space_is_as_wide_as_the_run_it_was_typed_in() {
    use crate::build::text;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph(text("a ").mono("code").normal(" b"));
    let pages = layout(&doc.build(), &fonts);

    let runs = texts(&pages[0]);
    assert_eq!(runs.len(), 3);
    let end = |t: &TextElement| t.x + fonts.measure(t.style, &t.text, t.size);
    // Both spaces are regular ones, not a wide monospace space before "code".
    let space = fonts.space_width(Style::Regular, runs[0].size);
    assert!((runs[1].x - end(runs[0]) - space).abs() < 0.01);
    assert!((runs[2].x - end(runs[1]) - space).abs() < 0.01);
}

#[test]
fn typographic_spaces_keep_their_own_width() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    // An em space and a thin space; the run of plain spaces still collapses.
    doc.paragraph("10\u{2003}km  or  5\u{2009}mi");
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(texts(&pages[0])[0].text, "10\u{2003}km or 5\u{2009}mi");
}

#[test]
fn a_line_is_shaped_as_a_whole_so_kerning_spans_its_words() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    let inlines = [crate::model::Inline::new("P. A. Vos and/or V/A")];
    let words = engine.tokenize(&inlines, false, false, size);
    let apart = engine.words_width(&words, size);
    let drawn = engine.line_width(&words, size);
    let whole = fonts.measure(Style::Regular, "P. A. Vos and/or V/A", size);
    assert!((drawn - whole).abs() < 0.01, "drawn {drawn}, whole {whole}");
    // Kerning only tightens here; line breaking budgets for the looser width.
    assert!(drawn < apart - 0.5, "drawn {drawn}, apart {apart}");

    let mut doc = Textris::new();
    doc.paragraph("P. A. Vos and/or V/A");
    let pages = layout(&doc.build(), &fonts);
    let run = texts(&pages[0])[0];
    let advance: f32 = run.glyphs.iter().map(|g| g.x_advance * run.size).sum();
    assert!((advance - whole).abs() < 0.01);
}

#[test]
fn a_soft_hyphen_shows_only_where_a_line_breaks_at_it() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    let measure = |text: &str| fonts.measure(Style::Regular, text, size);
    let inlines = [crate::model::Inline::new("co\u{AD}operate")];

    // Unbroken, the soft hyphen stays invisible.
    let wide = measure("cooperate") + 0.5;
    assert_eq!(
        wrapped_words(&engine, &inlines, wide, size),
        [vec!["co\u{AD}", "operate"]]
    );
    assert!((measure("co\u{AD}") - measure("co")).abs() < 0.01);

    let narrow = measure("operate") + 0.5;
    assert_eq!(
        wrapped_words(&engine, &inlines, narrow, size),
        [vec!["co-"], vec!["operate"]]
    );

    // "one co" fits, but not with the hyphen a break there needs.
    let inlines = [crate::model::Inline::new("one co\u{AD}operate")];
    let tight = measure("one co") + 0.5;
    assert!(tight < measure("one co-"));
    assert_eq!(
        wrapped_words(&engine, &inlines, tight, size)[..2],
        [vec!["one"], vec!["co-"]]
    );
}

#[test]
fn fragments_of_an_overlong_word_fit_and_add_up_to_it() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    let word = "fiffiWAVAToffluffy".repeat(8);
    let inlines = [crate::model::Inline::new(word.clone())];
    for max_width in [30.0, 61.3, 120.0] {
        let lines = wrapped_words(&engine, &inlines, max_width, size);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat().concat(), word);
        for line in &lines {
            let width = fonts.measure(Style::Regular, &line[0], size);
            assert!(width <= max_width + FIT_EPSILON, "{width} > {max_width}");
        }
        // No line but the last has room for another letter.
        for pair in lines.windows(2) {
            let next = pair[1][0].chars().next().unwrap();
            let longer = format!("{}{next}", pair[0][0]);
            assert!(fonts.measure(Style::Regular, &longer, size) > max_width);
        }
    }
}

#[test]
fn text_is_shaped_in_the_document_language() {
    use krilla::text::Glyph;
    let fonts = test_fonts();
    let glyphs = |language: Option<&str>| -> Vec<u32> {
        let mut doc = Textris::new();
        if let Some(language) = language {
            doc.language(language);
        }
        doc.paragraph("ş");
        let pages = layout(&doc.build(), &fonts);
        let run = texts(&pages[0])[0];
        run.glyphs.iter().map(|g| g.glyph_id().to_u32()).collect()
    };
    // The test font draws a Romanian "ş" with a comma below, not a cedilla.
    assert_eq!(glyphs(None), glyphs(Some("en")));
    assert_ne!(glyphs(None), glyphs(Some("ro")));
}

#[test]
fn a_character_the_font_lacks_is_drawn_from_a_fallback_face() {
    use krilla::text::Glyph;
    let fonts = test_fonts();
    let missing = |t: &TextElement| t.glyphs.iter().any(|g| g.glyph_id().to_u32() == 0);
    let runs = |fonts: &Fonts, text: &str| -> Vec<(Style, String, bool)> {
        let mut doc = Textris::new();
        doc.paragraph(text);
        let pages = layout(&doc.build(), fonts);
        texts(&pages[0])
            .iter()
            .map(|t| (t.style, t.text.clone(), missing(t)))
            .collect()
    };

    // The roman face has no arrow; the monospace face does.
    assert_eq!(
        runs(&fonts, "a→b c"),
        [
            (Style::Regular, "a".to_string(), false),
            (Style::Mono, "→".to_string(), false),
            (Style::Regular, "b c".to_string(), false),
        ]
    );
    // The pieces of the word follow each other directly.
    let mut doc = Textris::new();
    doc.paragraph("a→b c");
    let pages = layout(&doc.build(), &fonts);
    let page = texts(&pages[0]);
    let end = |t: &TextElement| t.x + fonts.measure(t.style, &t.text, t.size);
    assert!((page[1].x - end(page[0])).abs() < 0.01);
    assert!((page[2].x - end(page[1])).abs() < 0.01);

    // What no face has stays in its own style, as the missing glyph.
    assert_eq!(
        runs(&fonts, "a日b"),
        [(Style::Regular, "a日b".to_string(), true)]
    );

    // An added fallback face is tried before the monospace one.
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts");
    let symbols = std::fs::read(format!("{dir}/Fira_Code/FiraCode-Variable.ttf")).unwrap();
    let fonts = test_fonts()
        .with_fallback(crate::fonts::FaceSource::from_owned(symbols))
        .unwrap();
    assert_eq!(
        runs(&fonts, "✓ ok")[0],
        (Style::Fallback(0), "✓".to_string(), false)
    );
}

#[test]
fn a_list_marker_the_font_lacks_is_drawn_from_a_fallback_face() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut engine = Engine::new(&fonts, &theme);
    engine
        .draw_text(
            Style::Regular,
            "→1",
            10.0,
            20.0,
            9.0,
            theme.palette.text,
            Tagging::Artifact,
        )
        .unwrap();
    let styles: Vec<Style> = texts(engine.pages.last().unwrap())
        .iter()
        .map(|t| t.style)
        .collect();
    assert_eq!(styles, [Style::Mono, Style::Regular]);
}

/// The number of text lines on each page of a document that is a spacer
/// leaving room for `room` lines on the first page, then one paragraph of
/// `lines` lines.
fn paragraph_split(room: f32, lines: usize) -> Vec<usize> {
    let fonts = test_fonts();
    let theme = Theme::default();
    let line_h = theme.font_size.body * theme.spacing.line_height;
    let mut doc = Textris::new();
    doc.spacer((theme.page.content_bottom() - theme.page.content_top()) - room * line_h);
    doc.paragraph(vec!["line"; lines].join("\n"));
    let pages = layout(&doc.build(), &fonts);
    pages.iter().map(|page| texts(page).len()).collect()
}

#[test]
fn a_page_break_leaves_no_widow_or_orphan_in_a_paragraph() {
    // Plenty of room: nothing moves.
    assert_eq!(paragraph_split(6.5, 6), [6]);
    // Room for one line only: the paragraph starts on the next page.
    assert_eq!(paragraph_split(1.5, 6), [0, 6]);
    // Room for all but the last line: the last two move together.
    assert_eq!(paragraph_split(5.5, 6), [4, 2]);
    // An ordinary break in the middle is left alone.
    assert_eq!(paragraph_split(3.5, 6), [3, 3]);
    // Up to three lines stay whole.
    assert_eq!(paragraph_split(2.5, 3), [0, 3]);
    assert_eq!(paragraph_split(1.5, 2), [0, 2]);
    assert_eq!(paragraph_split(0.5, 1), [0, 1]);
}

#[test]
fn a_heading_is_not_stranded_above_a_paragraph_that_moves_whole() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let body = theme.font_size.body * theme.spacing.line_height;
    let heading = theme.font_size.heading(3) * theme.spacing.line_height;
    // Room for the heading and one line of the paragraph, not two.
    let room = heading + theme.spacing.heading_below.level(3) + 1.5 * body;
    let mut doc = Textris::new();
    doc.spacer((theme.page.content_bottom() - theme.page.content_top()) - room);
    doc.h3("Title");
    doc.paragraph(vec!["line"; 30].join("\n"));
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(texts(&pages[0]).len(), 0);
    assert_eq!(texts(&pages[1])[0].text, "Title");
}

#[test]
fn glued_runs_wrap_together_unless_they_overflow_a_line() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    // "aaa **bbb**,": the comma is glued to the bold word.
    let inlines = [
        crate::model::Inline::new("aaa "),
        crate::model::Inline {
            bold: true,
            ..crate::model::Inline::new("bbb")
        },
        crate::model::Inline::new(","),
    ];
    let wrap = |max_width: f32| wrapped_words(&engine, &inlines, max_width, size);
    let bbb = fonts.measure(Style::Bold, "bbb", size);
    let comma = fonts.measure(Style::Regular, ",", size);
    let aaa_bbb =
        fonts.measure(Style::Regular, "aaa", size) + fonts.space_width(Style::Regular, size) + bbb;

    // "aaa bbb" would fit, but the comma takes "bbb" along to the next line.
    assert_eq!(wrap(aaa_bbb + comma / 2.0), [vec!["aaa"], vec!["bbb", ","]]);
    // Too wide for any line, the group breaks between its runs.
    assert_eq!(
        wrap(bbb + comma / 2.0),
        [vec!["aaa"], vec!["bbb"], vec![","]]
    );
}

#[test]
fn glued_runs_count_as_one_word_for_a_column_minimum() {
    use crate::build::text;
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let mut doc = Textris::new();
    doc.table(["h"], [[text("a ").bold("Name").normal(":")]]);
    let document = doc.build();
    let Some(Block::Table(table)) = document.blocks.first() else {
        panic!("a table");
    };
    let size = theme.font_size.body;
    let (min, _) = engine.column_metrics(table, 0, table.has_header());
    let glued = fonts.measure(Style::Bold, "Name", size) + fonts.measure(Style::Regular, ":", size);
    assert!((min - glued).abs() < 0.01, "min {min}, expected {glued}");
}

/// The text of each word on each line of `inlines` wrapped at `max_width`.
fn wrapped_words(
    engine: &Engine,
    inlines: &[crate::model::Inline],
    max_width: f32,
    size: f32,
) -> Vec<Vec<String>> {
    let words = engine.tokenize(inlines, false, false, size);
    engine
        .wrap(words, max_width, size)
        .iter()
        .map(|line| line.iter().map(|w| w.text.clone()).collect())
        .collect()
}

#[test]
fn lines_break_after_hyphens_and_slashes_without_a_space() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    let measure = |text: &str| fonts.measure(Style::Regular, text, size);

    let inlines = [crate::model::Inline::new("well-known example.com/path")];
    let width = measure("example.com/") + 0.5;
    assert_eq!(
        wrapped_words(&engine, &inlines, width, size),
        [vec!["well-", "known"], vec!["example.com/"], vec!["path"]]
    );
    // Narrower still, the hyphenated word breaks too.
    assert_eq!(
        wrapped_words(&engine, &inlines, measure("known") + 0.5, size)[..2],
        [vec!["well-"], vec!["known"]]
    );

    // Sharing a line, the pieces join without a space.
    let mut doc = Textris::new();
    doc.paragraph("well-known example.com/path");
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(texts(&pages[0])[0].text, "well-known example.com/path");
}

#[test]
fn a_break_opportunity_shrinks_a_column_minimum() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let mut doc = Textris::new();
    doc.table(["h"], [["extraordinarily-long"]]);
    let document = doc.build();
    let Some(Block::Table(table)) = document.blocks.first() else {
        panic!("a table");
    };
    let (min, _) = engine.column_metrics(table, 0, table.has_header());
    let widest = fonts.measure(Style::Regular, "extraordinarily-", theme.font_size.body);
    assert!((min - widest).abs() < 0.01, "min {min}, expected {widest}");
}

#[test]
fn a_fill_in_stays_glued_to_adjoining_punctuation() {
    use crate::build::{IntoText, text};
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    let inlines = text("Name: (").fill_in(40.0).normal(").").into_inlines();
    let words = engine.tokenize(&inlines, false, false, size);
    let breaks: Vec<bool> = words.iter().map(|w| w.break_before).collect();
    // "Name:", then "(", the line and ")." as one unbreakable group.
    assert_eq!(breaks, [true, true, false, false]);
}

#[test]
fn an_overlong_word_splits_between_grapheme_clusters() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let size = theme.font_size.body;
    // Each "é" is an "e" plus a combining acute accent.
    let inlines = [crate::model::Inline::new("e\u{301}".repeat(4))];
    // Too narrow for anything but one cluster per line.
    let lines = wrapped_words(&engine, &inlines, 1.0, size);
    assert_eq!(lines, vec![vec!["e\u{301}"]; 4]);
}

#[test]
fn short_section_is_pushed_to_next_page_instead_of_splitting() {
    let fonts = test_fonts();
    let theme = Theme::default();
    // A first section that nearly fills a page, then a short second section.
    let filler = "line of text ".repeat(6);
    let mut doc = Textris::new();
    doc.h1("Title");
    doc.h3("One");
    for _ in 0..30 {
        doc.paragraph(filler.clone());
    }
    doc.h3("Two");
    doc.paragraph("Short tail paragraph.");
    let pages = layout(&doc.build(), &fonts);

    // The final short section's heading and its paragraph must share a page.
    let heading_page = page_of(&pages, "Two", theme.font_size.h3);
    let body_page = page_of(&pages, "tail", theme.font_size.body);
    assert_eq!(
        heading_page, body_page,
        "the short section was split across pages"
    );
}

/// Index of the first page containing a word matching `needle` at `size`.
fn page_of(pages: &[Page], needle: &str, size: f32) -> Option<usize> {
    pages.iter().position(|page| {
        texts(page)
            .iter()
            .any(|t| (t.size - size).abs() < 0.01 && t.text.split(' ').any(|word| word == needle))
    })
}

// --- Table stress -----------------------------------------------------------

/// Every text element on every page stays on the physical page horizontally
/// and inside the content box vertically.
fn assert_text_in_bounds(pages: &[Page], theme: &Theme, fonts: &Fonts) {
    for (index, page) in pages.iter().enumerate() {
        for text in texts(page) {
            assert!(
                text.x >= 0.0,
                "page {index}: text starts left of the page: x={} ({:?})",
                text.x,
                text.text
            );
            let right = text.x + fonts.measure(text.style, &text.text, text.size);
            assert!(
                right <= theme.page.width + 0.01,
                "page {index}: text ends past the page edge: {right} ({:?})",
                text.text
            );
            assert!(
                text.baseline >= theme.page.content_top() - 0.01,
                "page {index}: text above the content box: {} ({:?})",
                text.baseline,
                text.text
            );
            assert!(
                text.baseline <= theme.page.content_bottom() + 0.01,
                "page {index}: text below the content box: {} ({:?})",
                text.baseline,
                text.text
            );
        }
    }
}

#[test]
fn table_with_many_columns_stays_on_the_page() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    let headers: Vec<String> = (0..60).map(|c| format!("h{c}")).collect();
    let row: Vec<String> = (0..60).map(|c| format!("value{c}")).collect();
    doc.table(headers, [row.clone(), row]);
    let pages = layout(&doc.build(), &fonts);
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn table_with_hundreds_of_columns_terminates_with_positive_widths() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let table = crate::model::Table {
        style: TableStyle::data(),
        headers: (0..300).map(|c| cell(format!("{c}"))).collect(),
        rows: vec![(0..300).map(|_| cell("x")).collect()],
    };
    let widths = engine.column_widths(&table, 300, theme.page.content_width());
    assert_eq!(widths.len(), 300);
    assert!(widths.iter().all(|w| w.is_finite() && *w > 0.0));
    assert!(widths.iter().sum::<f32>() <= theme.page.content_width() + 0.1);

    let mut doc = Textris::new();
    doc.push_block(Block::Table(table));
    let pages = layout(&doc.build(), &fonts);
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn huge_fraction_widths_do_not_overflow() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let table = crate::model::Table {
        style: TableStyle {
            columns: ColumnWidths::custom([
                ColumnWidth::Fraction(u32::MAX),
                ColumnWidth::Fraction(u32::MAX),
                ColumnWidth::Fraction(2),
            ]),
            ..TableStyle::data()
        },
        headers: vec![cell("a"), cell("b"), cell("c")],
        rows: vec![vec![cell("1"), cell("2"), cell("3")]],
    };
    let widths = engine.column_widths(&table, 3, theme.page.content_width());
    assert!(
        widths.iter().all(|w| w.is_finite() && *w >= 0.0),
        "{widths:?}"
    );
}

#[test]
fn pathological_custom_widths_are_sanitized() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let table = crate::model::Table {
        style: TableStyle {
            columns: ColumnWidths::custom([
                ColumnWidth::Absolute(f32::NAN),
                ColumnWidth::Absolute(-100.0),
                ColumnWidth::Absolute(f32::INFINITY),
                ColumnWidth::Fraction(0),
            ]),
            ..TableStyle::data()
        },
        headers: vec![cell("a"), cell("b"), cell("c"), cell("d")],
        rows: vec![vec![cell("1"), cell("2"), cell("3"), cell("4")]],
    };
    let total = theme.page.content_width();
    let widths = engine.column_widths(&table, 4, total);
    assert!(
        widths.iter().all(|w| w.is_finite() && *w >= 0.0),
        "{widths:?}"
    );
    assert!(widths.iter().sum::<f32>() <= total + 0.1, "{widths:?}");
}

#[test]
fn absolute_widths_wider_than_the_page_scale_down() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    let style = TableStyle {
        columns: ColumnWidths::custom([ColumnWidth::Absolute(600.0), ColumnWidth::Absolute(600.0)]),
        ..TableStyle::data()
    };
    doc.table_styled(&style, ["left", "right"], [["one", "two"]]);
    let pages = layout(&doc.build(), &fonts);
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn header_row_taller_than_a_page_is_split_not_overflowed() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.table(
        [format!("heading {}", "word ".repeat(1500))],
        [["body row"]],
    );
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 2, "the header should span pages");
    assert_text_in_bounds(&pages, &theme, &fonts);
    // The body row still lands after the split header.
    assert!(
        pages
            .iter()
            .flat_map(|p| texts(p))
            .any(|t| t.text.contains("body")),
        "the body row went missing"
    );
}

#[test]
fn spacer_cell_taller_than_a_page_spans_pages() {
    use crate::build::spacer;
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.table_with(|t| {
        t.row([cell("notes"), spacer(2500.0)]);
    });
    doc.paragraph("afterwards");
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 3, "the spacer should consume pages");
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn huge_row_min_height_spans_pages() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let style = TableStyle {
        row_min_height: Some(5000.0),
        ..TableStyle::data()
    };
    let mut doc = Textris::new();
    doc.table_styled(&style, ["a"], [["x"]]);
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 3);
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn unbreakable_word_in_a_cell_wraps_and_paginates() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.table(
        ["a", "b", "c"],
        [["x".repeat(4000), "short".to_string(), "short".to_string()]],
    );
    let pages = layout(&doc.build(), &fonts);
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn long_table_repeats_its_header_on_every_page() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.table_with(|t| {
        t.headers(["name", "value"]);
        for i in 0..200 {
            t.row([format!("row{i}"), "x".to_string()]);
        }
    });
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 3);
    assert_text_in_bounds(&pages, &theme, &fonts);
    for (index, page) in pages.iter().enumerate() {
        assert!(
            texts(page).iter().any(|t| t.text == "name"),
            "page {index} is missing the repeated header"
        );
    }
}

#[test]
fn tall_table_inside_a_box_flows_with_backgrounds() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.boxed(|b| {
        b.table_with(|t| {
            t.headers(["name", "value"]);
            for i in 0..120 {
                t.row([format!("row{i}"), "x".to_string()]);
            }
        });
    });
    let pages = layout(&doc.build(), &fonts);
    assert!(pages.len() >= 2, "the boxed table should span pages");
    assert_text_in_bounds(&pages, &theme, &fonts);
}

#[test]
fn checked_task_item_draws_a_filled_box_and_check() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.task_list([(true, "done")]);
    let pages = layout(&doc.build(), &fonts);
    let rects = pages[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Rect { .. }))
        .count();
    let strokes = pages[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Stroke { .. }))
        .count();
    assert_eq!(rects, 1, "filled checkbox background");
    assert_eq!(strokes, 1, "white check mark");
}

#[test]
fn task_checkbox_is_centered_on_the_text_cap_band() {
    use crate::fonts::Style;
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.task_list([(true, "done")]);
    let pages = layout(&doc.build(), &fonts);

    let box_center = pages[0]
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Rect { y, h, .. } => Some(y + h / 2.0),
            _ => None,
        })
        .expect("checkbox background");
    let label = texts(&pages[0])[0];
    let cap = fonts.cap_height(Style::Regular, theme.font_size.body);
    let band_center = label.baseline - cap / 2.0;
    assert!(
        (box_center - band_center).abs() < 0.01,
        "checkbox center {box_center} should match the text cap-band center {band_center}"
    );
}

#[test]
fn a_custom_theme_flows_through_layout() {
    let fonts = test_fonts();
    let mut theme = Theme::default();
    theme.page.margin_x = 120.0;
    let content_left = theme.page.content_left();

    let mut doc = Textris::with_theme(theme);
    doc.paragraph("Shifted by the custom margin.");
    let pages = layout(&doc.build(), &fonts);

    let first = texts(&pages[0])[0];
    assert!(
        (first.x - content_left).abs() < 0.01,
        "text should start at the custom content edge {content_left}, got {}",
        first.x
    );
}

#[test]
fn an_unstriped_table_style_draws_no_row_fills() {
    use crate::theme::TableStyle;
    let fonts = test_fonts();
    let plain = TableStyle {
        striped: false,
        ..TableStyle::data()
    };
    let mut doc = Textris::new();
    doc.table_styled(&plain, ["h"], [["r0"], ["r1"], ["r2"], ["r3"]]);
    let pages = layout(&doc.build(), &fonts);
    let rects = pages[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Rect { .. }))
        .count();
    assert_eq!(rects, 0, "an unstriped style should draw no row fills");
}

#[test]
fn a_box_draws_a_background_and_insets_its_content() {
    use crate::theme::BoxStyle;
    let fonts = test_fonts();
    let theme = Theme::default();
    let style = BoxStyle::callout();
    let mut doc = Textris::new();
    doc.boxed_styled(&style, |b| {
        b.paragraph(crate::build::bold("Handle with care."));
        b.paragraph("A large smasher can crack aquarium glass.");
    });
    let pages = layout(&doc.build(), &fonts);

    // Exactly one filled rectangle: the box background.
    let rects: Vec<_> = pages[0]
        .elements
        .iter()
        .filter_map(|e| match e {
            Element::Rect { x, y, w, h, .. } => Some((*x, *y, *w, *h)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rects.len(),
        1,
        "the box should draw a single background fill"
    );
    let (bx, _by, bw, _bh) = rects[0];
    assert!(
        (bx - theme.page.content_left()).abs() < 0.01,
        "the box spans from the content edge, got x={bx}"
    );

    // Every glyph sits inside the background, inset by the padding.
    for t in texts(&pages[0]) {
        assert!(
            t.x >= bx + style.padding_x - 0.01,
            "text x={} should be padded from the box edge {bx}",
            t.x
        );
        assert!(
            t.x <= bx + bw - style.padding_x + 0.01,
            "text should stay within the padded box width"
        );
    }
}

#[test]
fn box_spacing_measures_to_the_visible_text_edges() {
    use crate::{fonts::Style, theme::BoxStyle};
    let fonts = test_fonts();
    let theme = Theme::default();
    let style = BoxStyle::callout();
    let mut doc = Textris::new();
    doc.boxed_styled(&style, |b| {
        b.h4("Please note");
        b.paragraph("Body text inside the box.");
    });
    let pages = layout(&doc.build(), &fonts);

    let (box_top, box_h) = pages[0]
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Rect { y, h, .. } => Some((*y, *h)),
            _ => None,
        })
        .expect("the box should draw a background fill");
    let all = texts(&pages[0]);
    let title = all.iter().find(|t| t.text.contains("Please")).unwrap();
    let body = all.iter().find(|t| t.text.contains("Body")).unwrap();

    // The title's cap top sits one padding below the box's top edge.
    let cap_top = title.baseline - fonts.cap_height(Style::Regular, title.size);
    assert!(
        (cap_top - (box_top + style.padding_y)).abs() < 0.01,
        "title cap top {cap_top} should be padding below the box top {box_top}"
    );

    // The gap from the title's descender bottom to the body's cap top is
    // exactly the theme's heading_below spacing, with no stray leading.
    let title_bottom = title.baseline + fonts.descent(Style::Regular, title.size);
    let body_cap_top = body.baseline - fonts.cap_height(Style::Regular, body.size);
    assert!(
        (body_cap_top - title_bottom - theme.spacing.heading_below.level(4)).abs() < 0.01,
        "visible heading gap {} should equal heading_below {}",
        body_cap_top - title_bottom,
        theme.spacing.heading_below.level(4)
    );

    // The last line's descender bottom sits one padding above the box's
    // bottom edge.
    let body_bottom = body.baseline + fonts.descent(Style::Regular, body.size);
    assert!(
        (box_top + box_h - style.padding_y - body_bottom).abs() < 0.01,
        "body descender bottom {body_bottom} should be padding above the box bottom"
    );
}

#[test]
fn an_explicit_page_break_starts_a_new_page() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    // A leading page break on an empty page must not create a blank page.
    doc.page_break();
    doc.paragraph("First page.");
    doc.page_break();
    doc.paragraph("Second page.");
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.len(), 2);
    assert!(texts(&pages[0]).iter().any(|t| t.text.contains("First")));
    assert!(texts(&pages[1]).iter().any(|t| t.text.contains("Second")));
}

#[test]
fn a_spacer_is_exactly_the_distance_between_its_neighbours() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let size = theme.font_size.body;
    let line_h = size * theme.spacing.line_height;
    let gap = 50.0;

    let mut doc = Textris::new();
    doc.paragraph("above");
    doc.spacer(gap);
    doc.paragraph("below");
    let pages = layout(&doc.build(), &fonts);

    let baseline_of = |needle: &str| {
        texts(&pages[0])
            .into_iter()
            .find(|t| t.text == needle)
            .unwrap_or_else(|| panic!("paragraph {needle:?}"))
            .baseline
    };
    // No block gap is added around the spacer: the second paragraph's line box
    // starts exactly `gap` below the first one's.
    assert!(
        (baseline_of("below") - baseline_of("above") - (line_h + gap)).abs() < 0.01,
        "spacer should replace the inter-block gap"
    );
}

#[test]
fn spacer_blocks_suppress_the_gaps_around_them() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    assert_eq!(engine.gap_before(Some(Kind::Spacer), Kind::Other), 0.0);
    assert_eq!(engine.gap_before(Some(Kind::Other), Kind::Spacer), 0.0);
    assert_eq!(engine.gap_before(Some(Kind::Spacer), Kind::Heading(3)), 0.0);
}

#[test]
fn heading_spacing_is_resolved_per_level() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let above = |level| engine.gap_before(Some(Kind::Other), Kind::Heading(level));
    let below = |level| engine.gap_before(Some(Kind::Heading(level)), Kind::Other);
    assert_eq!(above(1), theme.spacing.heading_above.h1);
    assert_eq!(above(3), theme.spacing.heading_above.h3);
    assert!(
        above(1) > above(4),
        "level-1 headings should get more air than subsections"
    );
    assert_eq!(below(2), theme.spacing.heading_below.h2);
}

#[test]
fn fill_in_cells_draw_a_line_and_blank_cells_draw_nothing() {
    use crate::build::{blank, cell, fill_in};
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.label_table([
        [cell("Observer"), cell("Costa, R.")],
        [cell("Date"), fill_in()],
        [cell("Remarks"), blank()],
    ]);
    let pages = layout(&doc.build(), &fonts);

    // Exactly one stroke: the Date row's fill-in line. The blank cell and the
    // filled text cells draw none.
    let strokes = pages[0]
        .elements
        .iter()
        .filter(|e| matches!(e, Element::Stroke { .. }))
        .count();
    assert_eq!(strokes, 1, "one fill-in line expected");
}

#[test]
fn inline_fill_in_draws_a_baseline_stroke_between_the_words() {
    use crate::build::text;
    let fonts = test_fonts();
    let len = 80.0;
    let mut doc = Textris::new();
    doc.paragraph(
        text("My name is ")
            .fill_in(len)
            .normal(" and I am ")
            .fill_in(40.0)
            .normal(" years old."),
    );
    let pages = layout(&doc.build(), &fonts);

    // Two fill-in lines flow inline with the text.
    let strokes: Vec<_> = pages[0]
        .elements
        .iter()
        .filter_map(|e| match e {
            Element::Stroke { points, .. } => Some(points.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(strokes.len(), 2, "one stroke per fill-in");

    // The first blank is horizontal, exactly `len` points wide, and sits on the
    // same baseline as its surrounding text.
    let [(x0, y0), (x1, y1)] = strokes[0][..] else {
        panic!("a fill-in is a two-point line");
    };
    assert!((y0 - y1).abs() < 0.001, "the line is horizontal");
    assert!((x1 - x0 - len).abs() < 0.01, "the line is `len` wide");
    let baseline = texts(&pages[0]).first().expect("leading text run").baseline;
    assert!(
        (y0 - baseline).abs() < 0.001,
        "the line sits on the baseline"
    );
    // The blank follows the leading "My name is " text, so it starts to its right.
    assert!(
        x0 > pages[0]
            .elements
            .iter()
            .find_map(|e| match e {
                Element::Text(t) => Some(t.x),
                _ => None,
            })
            .unwrap()
    );
}

#[test]
fn a_table_header_is_never_stranded_at_the_bottom_of_a_page() {
    let fonts = test_fonts();
    // Fill the page so only a sliver remains, then start a table: the header
    // must move to the next page together with the first body row, not be
    // drawn alone at (or beyond) the bottom margin.
    let mut doc = Textris::new();
    doc.paragraph("intro");
    doc.spacer(680.0);
    doc.table(["name", "value"], [["a", "b"]]);
    let pages = layout(&doc.build(), &fonts);

    assert_eq!(pages.len(), 2, "the table should break to a fresh page");
    let page_texts =
        |i: usize| -> Vec<String> { texts(&pages[i]).iter().map(|t| t.text.clone()).collect() };
    assert!(
        !page_texts(0).iter().any(|t| t == "name" || t == "a"),
        "no table content on the crowded page: {:?}",
        page_texts(0)
    );
    assert!(
        page_texts(1).iter().any(|t| t == "name") && page_texts(1).iter().any(|t| t == "a"),
        "header and first row share the fresh page: {:?}",
        page_texts(1)
    );
}

#[test]
fn a_cell_taller_than_a_page_splits_across_pages() {
    let fonts = test_fonts();
    let theme = Theme::default();
    // A single-column table whose one body cell wraps to far more lines than
    // one page can hold.
    let mut doc = Textris::new();
    doc.table(["v"], [["word ".repeat(2000)]]);
    let laid_out = layout(&doc.build(), &fonts);
    let pages = &laid_out.pages;
    assert!(pages.len() >= 2, "the cell should continue on a next page");

    for (index, page) in pages.iter().enumerate() {
        // Every fragment keeps its text inside the content box.
        for t in texts(page) {
            assert!(
                t.baseline <= theme.page.content_bottom() + 0.01,
                "page {index}: baseline {} beyond the bottom margin",
                t.baseline
            );
            assert!(t.baseline >= theme.page.content_top() - 0.01);
        }
        // The stripe fill is drawn per fragment and stays on its page.
        for e in &page.elements {
            if let Element::Rect { y, h, .. } = e {
                assert!(y + h <= theme.page.content_bottom() + 0.01);
            }
        }
        // The cell's content flows onto every page, under a repeated header.
        assert!(
            texts(page).iter().any(|t| t.text.contains("word")),
            "page {index} should carry a fragment of the cell"
        );
        assert!(
            texts(page).iter().any(|t| t.text == "v"),
            "page {index} should carry the (repeated) header"
        );
    }

    // Continuation pages redraw the header as an artifact; the real header is
    // tagged once, and the split row stays a single structure row.
    assert!(
        texts(&pages[1])
            .iter()
            .any(|t| t.text == "v" && t.tag == Tagging::Artifact),
        "the repeated header is an artifact"
    );
    let table = &laid_out.structure[0];
    assert_eq!(
        names(kids(table)),
        ["TR", "TR"],
        "one header row and one body row, however many fragments were drawn"
    );
}

#[test]
fn a_spacer_cell_taller_than_a_page_flows_over_multiple_pages() {
    let fonts = test_fonts();
    // A label-table field asking for far more writing room than one page.
    let mut doc = Textris::new();
    doc.label_table_with(|t| {
        t.spacer("Notes", 2000.0);
    });
    let pages = layout(&doc.build(), &fonts);

    // ~700pt of content fits per page, so 2000pt spans three pages.
    assert_eq!(pages.len(), 3, "the spacer height should consume pages");
    // The label sits on the first fragment.
    assert!(texts(&pages[0]).iter().any(|t| t.text == "Notes"));
}

#[test]
fn an_overlong_word_in_a_paragraph_wraps_within_the_content_width() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    // A single unbreakable "word" wider than several lines.
    doc.paragraph("W".repeat(300));
    let pages = layout(&doc.build(), &fonts);

    let runs = texts(&pages[0]);
    assert!(
        runs.len() > 1,
        "the word should break into character fragments across lines"
    );
    for t in &runs {
        let right = t.x + fonts.measure(t.style, &t.text, t.size);
        assert!(
            right <= theme.page.content_right() + 0.01,
            "a fragment overflows the right margin: {right}"
        );
    }
}

#[test]
fn a_spacer_cell_stretches_its_row() {
    use crate::build::spacer;
    let fonts = test_fonts();
    let theme = Theme::default();
    let tall = 100.0;
    let mut doc = Textris::new();
    doc.table(["h", ""], [[crate::build::cell("a"), spacer(tall)]]);
    let pages = layout(&doc.build(), &fonts);

    // The striped body row's rect reflects the row height.
    let row_h = pages[0]
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Rect { h, .. } => Some(*h),
            _ => None,
        })
        .expect("striped body row");
    assert!(
        (row_h - (tall + 2.0 * theme.table.inset_y)).abs() < 0.01,
        "row should be the spacer height plus insets, got {row_h}"
    );
}

#[test]
fn numbered_headings_and_references_resolve_through_the_builder() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h3_numbered("Introduction").anchor("intro");
    doc.h4_numbered("Scope");
    doc.h3_numbered("Methods");
    doc.paragraph(
        crate::build::text("See section ")
            .section_ref("intro")
            .normal("."),
    );
    let pages = layout(&doc.build(), &fonts);

    let all: Vec<String> = texts(&pages[0]).iter().map(|t| t.text.clone()).collect();
    assert!(
        all.iter().any(|t| t.starts_with("1.")),
        "numbered h3: {all:?}"
    );
    assert!(
        all.iter().any(|t| t.starts_with("1.1.")),
        "nested h4: {all:?}"
    );
    assert!(all.iter().any(|t| t.starts_with("2.")), "second h3");
    // The reference resolves to the plain section number, with the period
    // following it directly.
    assert!(
        all.iter().any(|t| t == "See section 1."),
        "section reference should resolve to \"1\": {all:?}"
    );
}

#[test]
fn hard_line_breaks_split_lines_and_make_empty_lines() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let line_h = theme.font_size.body * theme.spacing.line_height;
    let mut doc = Textris::new();
    doc.paragraph("one\ntwo\n\nthree");
    let pages = layout(&doc.build(), &fonts);

    let mut baselines: Vec<f32> = texts(&pages[0]).iter().map(|t| t.baseline).collect();
    baselines.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(baselines.len(), 3, "three visible lines");
    assert!(
        (baselines[1] - baselines[0] - line_h).abs() < 0.01,
        "single break advances one line"
    );
    assert!(
        (baselines[2] - baselines[1] - 2.0 * line_h).abs() < 0.01,
        "a double break leaves an empty line"
    );
}

#[test]
fn muted_text_follows_the_theme_palette() {
    use crate::build::muted;
    use krilla::color::rgb;
    let fonts = test_fonts();
    let mut theme = Theme::default();
    theme.palette.muted = rgb::Color::new(200, 10, 10);

    let mut doc = Textris::with_theme(theme.clone());
    doc.paragraph(muted("secondary"));
    let pages = layout(&doc.build(), &fonts);

    let run = texts(&pages[0])
        .into_iter()
        .find(|t| t.text == "secondary")
        .expect("muted run");
    assert_eq!(
        run.color, theme.palette.muted,
        "muted text should resolve the theme's muted color at layout time"
    );
}

#[test]
fn ordered_list_numbers_its_items() {
    use crate::model::ListMarker;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.ordered_list_with(ListMarker::LowerAlpha, ["first", "second", "third"]);
    let pages = layout(&doc.build(), &fonts);
    let markers: Vec<&str> = texts(&pages[0])
        .iter()
        .map(|t| t.text.as_str())
        .filter(|s| matches!(*s, "a." | "b." | "c."))
        .collect();
    assert_eq!(markers, ["a.", "b.", "c."]);
}

#[test]
fn ordered_list_indent_widens_to_fit_double_digit_labels() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.ordered_list((0..12).map(|_| "item"));
    let pages = layout(&doc.build(), &fonts);
    let runs = texts(&pages[0]);

    let label = runs.iter().find(|t| t.text == "10.").expect("label 10.");
    let label_end = label.x + fonts.measure(Style::Regular, "10.", label.size);
    let bodies: Vec<f32> = runs
        .iter()
        .filter(|t| t.text == "item")
        .map(|t| t.x)
        .collect();
    assert_eq!(bodies.len(), 12);
    assert!(
        bodies.iter().all(|&x| x == bodies[0]),
        "every item's text should share one indent: {bodies:?}"
    );
    assert!(
        bodies[0] >= label_end + theme.list.marker_gap - 0.01,
        "item text at {} should clear the label end {label_end} by the marker gap",
        bodies[0]
    );
}

#[test]
fn ordered_list_labels_are_right_aligned_against_the_item_text() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.ordered_list((0..12).map(|_| "item"));
    let pages = layout(&doc.build(), &fonts);
    let runs = texts(&pages[0]);
    let text_x = runs.iter().find(|t| t.text == "item").expect("item").x;

    for label in ["1.", "9.", "10.", "12."] {
        let run = runs.iter().find(|t| t.text == label).expect(label);
        let end = run.x + fonts.measure(Style::Regular, label, run.size);
        assert!(
            (text_x - end - theme.list.marker_gap).abs() < 0.01,
            "label {label} should end the marker gap before the text: ends at {end}, text at {text_x}"
        );
    }
}

// --- Tagged-PDF logical structure ---------------------------------------

/// A short tag name for a structure node, for readable assertions.
fn tag_name(node: &StructNode) -> &'static str {
    let tag = match node {
        StructNode::Group { tag, .. } | StructNode::Leaf { tag, .. } => tag,
    };
    match tag {
        StructTag::Heading { .. } => "H",
        StructTag::Paragraph => "P",
        StructTag::List(_) => "L",
        StructTag::ListItem => "LI",
        StructTag::Label => "Lbl",
        StructTag::Body => "LBody",
        StructTag::Div => "Div",
        StructTag::Table => "Table",
        StructTag::TableRow => "TR",
        StructTag::TableHeaderCell(_) | StructTag::SpanningHeader { .. } => "TH",
        StructTag::TableCell => "TD",
    }
}

fn kids(node: &StructNode) -> &[StructNode] {
    match node {
        StructNode::Group { children, .. } => children,
        StructNode::Leaf { .. } => &[],
    }
}

fn names(nodes: &[StructNode]) -> Vec<&'static str> {
    nodes.iter().map(tag_name).collect()
}

#[test]
fn structure_tree_tags_headings_and_paragraphs() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h1("Title");
    doc.paragraph("Body text.");
    let laid_out = layout(&doc.build(), &fonts);

    assert_eq!(names(&laid_out.structure), ["H", "P"]);
    // The heading keeps its level and its text as the required tag title.
    let StructNode::Leaf {
        tag: StructTag::Heading { level, title },
        ..
    } = &laid_out.structure[0]
    else {
        panic!("first node should be a heading leaf");
    };
    assert_eq!(*level, 1);
    assert_eq!(title, "Title");
}

#[test]
fn bullet_list_is_tagged_as_list_items_with_label_and_body() {
    use krilla::tagging::ListNumbering;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.bullet_list(["one", "two"]);
    let laid_out = layout(&doc.build(), &fonts);

    assert_eq!(laid_out.structure.len(), 1, "one list");
    let list = &laid_out.structure[0];
    assert!(matches!(
        list,
        StructNode::Group {
            tag: StructTag::List(ListNumbering::Disc),
            ..
        }
    ));
    let items = kids(list);
    assert_eq!(names(items), ["LI", "LI"]);
    for item in items {
        // Each item is a label (its bullet) followed by a body (its text).
        assert_eq!(names(kids(item)), ["Lbl", "LBody"]);
    }
}

#[test]
fn ordered_list_records_its_numbering_style() {
    use crate::model::ListMarker;
    use krilla::tagging::ListNumbering;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.ordered_list_with(ListMarker::LowerAlpha, ["a", "b"]);
    let laid_out = layout(&doc.build(), &fonts);
    assert!(matches!(
        &laid_out.structure[0],
        StructNode::Group {
            tag: StructTag::List(ListNumbering::LowerAlpha),
            ..
        }
    ));
}

#[test]
fn data_table_tags_header_and_body_cells() {
    use krilla::tagging::TableHeaderScope;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.table(["a", "b"], [["1", "2"], ["3", "4"]]);
    let laid_out = layout(&doc.build(), &fonts);

    let table = &laid_out.structure[0];
    assert!(matches!(
        table,
        StructNode::Group {
            tag: StructTag::Table,
            ..
        }
    ));
    let rows = kids(table);
    assert_eq!(names(rows), ["TR", "TR", "TR"], "header + two body rows");

    // The header row's cells are column-scoped header cells.
    let header = kids(&rows[0]);
    assert_eq!(header.len(), 2);
    assert!(header.iter().all(|c| matches!(
        c,
        StructNode::Leaf {
            tag: StructTag::TableHeaderCell(TableHeaderScope::Column),
            ..
        }
    )));
    // Body rows hold data cells.
    assert_eq!(names(kids(&rows[1])), ["TD", "TD"]);
}

#[test]
fn a_repeated_table_header_is_tagged_only_once() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    // Enough rows to break across pages, so the header repeats.
    doc.table(
        ["n", "value"],
        (0..120).map(|i| [i.to_string(), format!("row {i}")]),
    );
    let laid_out = layout(&doc.build(), &fonts);
    assert!(laid_out.pages.len() >= 2, "table should span pages");

    // Exactly one header row of header cells exists in the structure tree,
    // even though the header is drawn again atop each continuation page.
    let mut header_cells = 0;
    fn count_headers(node: &StructNode, n: &mut usize) {
        if let StructNode::Leaf {
            tag: StructTag::TableHeaderCell(_),
            ..
        } = node
        {
            *n += 1;
        }
        for child in kids(node) {
            count_headers(child, n);
        }
    }
    for node in &laid_out.structure {
        count_headers(node, &mut header_cells);
    }
    assert_eq!(header_cells, 2, "two header cells, tagged once");

    // The redrawn headers on later pages are emitted as artifacts, not content.
    let artifact_runs = laid_out
        .pages
        .iter()
        .skip(1)
        .flat_map(|p| &p.elements)
        .filter(|e| matches!(e, Element::Text(t) if t.tag == Tagging::Artifact))
        .count();
    assert!(
        artifact_runs > 0,
        "repeated header text should be tagged as artifacts on later pages"
    );
}

#[test]
fn a_boxed_callout_groups_its_content() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.boxed(|b| {
        b.paragraph("Inside the box.");
    });
    let laid_out = layout(&doc.build(), &fonts);
    // The box is a generic grouping element wrapping its child blocks.
    assert_eq!(names(&laid_out.structure), ["Div"]);
    assert_eq!(names(kids(&laid_out.structure[0])), ["P"]);
}

#[test]
fn the_outline_lists_headings_in_order_with_their_levels() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h1("Top");
    doc.h3("Sub");
    doc.paragraph("body");
    doc.h1("Next");
    let laid_out = layout(&doc.build(), &fonts);

    let entries: Vec<(u8, &str)> = laid_out
        .outline
        .iter()
        .map(|e| (e.level, e.title.as_str()))
        .collect();
    assert_eq!(entries, [(1, "Top"), (3, "Sub"), (1, "Next")]);
    // Every bookmark points at a real page.
    assert!(
        laid_out
            .outline
            .iter()
            .all(|e| e.page_index < laid_out.pages.len())
    );
}

#[test]
fn every_text_run_belongs_to_a_structure_node() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h2("Sub");
    doc.h1("Title");
    doc.paragraph("A paragraph.");
    doc.bullet_list(["first", "second"]);
    doc.table(["h"], [["cell"]]);
    doc.task_list([(true, "done"), (false, "todo")]);
    let laid_out = layout(&doc.build(), &fonts);

    // On a single page (no repeated headers), every drawn text run is content
    // linked to an allocated structure node.
    assert_eq!(laid_out.pages.len(), 1);
    for element in &laid_out.pages[0].elements {
        if let Element::Text(text) = element {
            match text.tag {
                Tagging::Content(id) => {
                    assert!(id < laid_out.nodes, "node id {id} out of range")
                }
                Tagging::Artifact => panic!("unexpected artifact text {:?}", text.text),
            }
        }
    }
}

/// The source map's other half: `block_pages` must stay parallel to
/// `Document::blocks`, or a lookup by block index reads the wrong page.
#[test]
fn block_pages_has_one_entry_per_top_level_block() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h1("Title");
    doc.paragraph("A paragraph.");
    // A box, whose nested blocks must *not* get their own entries.
    doc.boxed(|inner| {
        inner.paragraph("Inside the box.");
        inner.paragraph("Also inside.");
    });
    doc.page_break();
    doc.h3("Section");
    doc.paragraph("After the break.");

    let document = doc.build();
    let laid_out = layout(&document, &fonts);

    assert_eq!(laid_out.block_pages.len(), document.blocks.len());
    // Everything before the page break is on page 0, everything after on page 1.
    assert_eq!(laid_out.block_pages, vec![0, 0, 0, 1, 1, 1]);
    assert_eq!(laid_out.block_tops.len(), document.blocks.len());
}

#[test]
fn block_pages_follows_content_across_a_page_break() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    // Enough paragraphs to overflow a page without any explicit break.
    for i in 0..80 {
        doc.paragraph(format!("Paragraph number {i} with a little text in it."));
    }
    let document = doc.build();
    let laid_out = layout(&document, &fonts);

    assert_eq!(laid_out.block_pages.len(), document.blocks.len());
    assert!(laid_out.pages.len() > 1, "the sample should overflow");
    // Monotonic, starting at the first page and reaching the last.
    assert_eq!(laid_out.block_pages[0], 0);
    assert!(laid_out.block_pages.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(
        *laid_out.block_pages.last().unwrap(),
        laid_out.pages.len() - 1
    );

    // The tops pin each block to a (page, y) position, which must likewise be
    // non-decreasing in document order for a positional lookup to work.
    assert_eq!(laid_out.block_tops.len(), document.blocks.len());
    assert_eq!(laid_out.block_tops[0], document.theme.page.content_top());
    let positions: Vec<(usize, f32)> = laid_out
        .block_pages
        .iter()
        .copied()
        .zip(laid_out.block_tops.iter().copied())
        .collect();
    assert!(
        positions
            .windows(2)
            .all(|w| w[0].0 < w[1].0 || (w[0].0 == w[1].0 && w[0].1 <= w[1].1)),
        "block (page, top) positions must be non-decreasing: {positions:?}"
    );
}

/// A block whose own layout run triggers the page break (nothing of it fits on
/// the current page) must be recorded on the page it actually lands on, not on
/// the page the pen sat on before the break.
#[test]
fn block_start_is_patched_past_a_break_inside_the_block() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("Fits on the first page.");
    // Pushes the pen past the bottom without drawing anything, so the next
    // paragraph's first line breaks inside its own layout run.
    doc.spacer(10_000.0);
    doc.paragraph("Lands at the top of the second page.");

    let document = doc.build();
    let laid_out = layout(&document, &fonts);

    assert_eq!(laid_out.pages.len(), 2);
    assert_eq!(laid_out.block_pages, vec![0, 0, 1]);
    assert_eq!(
        *laid_out.block_tops.last().unwrap(),
        document.theme.page.content_top()
    );
}

/// Multi-word phrases of 2 to 7 words drawn from a pool, so a fit check that
/// only misfires for some word-width sums gets plenty of chances to do so.
fn header_phrases() -> Vec<String> {
    let pool = [
        "auto",
        "columns",
        "shouldn't",
        "wrap",
        "priority",
        "level",
        "final",
        "score",
        "strike",
        "duration",
        "cavitation",
        "bubble",
        "impact",
        "force",
        "measurement",
        "value",
        "sequence",
        "number",
        "habitat",
        "depth",
        "specimen",
        "record",
        "category",
        "count",
        "row",
        "status",
        "outcome",
        "total",
        "rank",
        "position",
    ];
    let mut phrases = Vec::new();
    for len in 2..=7 {
        for start in (0..pool.len() - len).step_by(3) {
            phrases.push(pool[start..start + len].join(" "));
        }
    }
    phrases
}

#[test]
fn auto_column_at_its_natural_width_keeps_its_header_on_one_line() {
    let fonts = test_fonts();
    // A custom spec's Auto column gets exactly its natural width (its widest
    // unwrapped line plus the insets), so its header must come out as one
    // line: one merged text run equal to the whole header.
    for size in [7.0, 8.5, 9.0, 10.0, 11.0, 12.5, 14.0] {
        let style = TableStyle {
            columns: ColumnWidths::custom([ColumnWidth::Auto, ColumnWidth::Fraction(1)]),
            font_size: Some(size),
            ..TableStyle::data()
        };
        for header in header_phrases() {
            let mut doc = Textris::new();
            doc.table_styled(&style, [header.as_str(), "value"], Vec::<[&str; 2]>::new());
            let pages = layout(&doc.build(), &fonts);
            assert!(
                texts(&pages[0]).iter().any(|t| t.text == header),
                "{header:?} at {size}pt wrapped inside its natural-width column"
            );
        }
    }
}

#[test]
fn a_paragraph_that_exactly_fills_the_page_stays_on_one_page() {
    let fonts = test_fonts();
    for size in [8.0, 9.0, 10.0, 10.5, 11.0, 12.0] {
        for lines in 2..=60usize {
            for margin in [50.0, 60.0, 70.866, 85.039] {
                let mut theme = Theme::default();
                theme.font_size.body = size;
                theme.page.margin_y = margin;
                // The content box is exactly `lines` line boxes tall.
                let line_h = size * theme.spacing.line_height;
                theme.page.height = 2.0 * margin + lines as f32 * line_h;
                let mut doc = Textris::with_theme(theme);
                doc.paragraph(vec!["x"; lines].join("\n"));
                let pages = layout(&doc.build(), &fonts);
                assert_eq!(
                    pages.len(),
                    1,
                    "{lines} lines of {size}pt (margin {margin}) spilled onto a second page"
                );
            }
        }
    }
}

#[test]
fn table_rows_sized_to_the_page_fill_it_exactly() {
    let fonts = test_fonts();
    for size in [8.0, 9.0, 10.0, 11.0, 12.0] {
        for lines in 3..=40usize {
            // No header row, so the page capacity is the whole content box.
            let style = TableStyle {
                header: false,
                font_size: Some(size),
                ..TableStyle::data()
            };
            let mut theme = Theme::default();
            let line_h = size * theme.spacing.line_height;
            // The content box holds exactly `lines` lines plus the cell insets.
            theme.page.height =
                2.0 * theme.page.margin_y + lines as f32 * line_h + 2.0 * theme.table.inset_y;

            // A row exactly a page tall stays whole on one page.
            let mut doc = Textris::with_theme(theme.clone());
            doc.table_styled(&style, Vec::<&str>::new(), [[vec!["x"; lines].join("\n")]]);
            let pages = layout(&doc.build(), &fonts);
            assert_eq!(
                pages.len(),
                1,
                "a {lines}-line row of {size}pt filling the page was split"
            );

            // A row twice that tall splits into exactly two page-filling
            // fragments, not a full page, a short one and a leftover line.
            let mut doc = Textris::with_theme(theme);
            doc.table_styled(
                &style,
                Vec::<&str>::new(),
                [[vec!["x"; 2 * lines].join("\n")]],
            );
            let pages = layout(&doc.build(), &fonts);
            assert_eq!(
                pages.len(),
                2,
                "a {}-line row of {size}pt should split into two full pages",
                2 * lines
            );
        }
    }
}

// Pagination regressions use hard breaks so individual font widths do not
// affect the number of lines or the position of a candidate page break.
fn repeated_lines(letter: &str, count: usize) -> String {
    vec![letter; count].join("\n")
}

fn counts_by_page(layout: &Layout, text: &str) -> Vec<usize> {
    layout
        .iter()
        .map(|p| texts(p).iter().filter(|t| t.text == text).count())
        .collect()
}

#[test]
fn section_start_is_stable_across_the_old_half_page_threshold() {
    let fonts = test_fonts();
    for n in [26, 27] {
        let mut doc = Textris::new();
        doc.paragraph(repeated_lines("F", 36))
            .h3("Heading")
            .paragraph(repeated_lines("B", n));
        let pages = layout(&doc.clone().build(), &fonts);
        assert_eq!(pages.block_pages, [0, 0, 0]);
        assert_eq!(counts_by_page(&pages, "B"), [18, n - 18]);
        doc.theme_mut().spacing.keep_together_max_fraction = 0.5;
        let old = layout(&doc.build(), &fonts);
        assert_eq!(old.outline[0].page_index, usize::from(n == 26));
    }
}

#[test]
fn connected_headings_and_spacers_require_visible_content() {
    let fonts = test_fonts();
    for n in 49..=55 {
        let mut doc = Textris::new();
        doc.paragraph(repeated_lines("F", n))
            .h3("Parent")
            .h4("Child")
            .spacer(5.0)
            .paragraph(repeated_lines("B", 10));
        let pages = layout(&doc.build(), &fonts);
        let page = pages.block_pages[4];
        assert_eq!(pages.block_pages[1..], [page; 4]);
        assert_eq!(pages.outline[0].page_index, page);
        assert!(counts_by_page(&pages, "B")[page] >= 2);
    }
}

#[test]
fn long_list_items_share_paragraph_breaks_and_emit_one_marker() {
    let fonts = test_fonts();
    for n in [35, 56, 58] {
        for kind in ["ordered", "bullet", "task"] {
            let mut doc = Textris::new();
            doc.paragraph(repeated_lines("F", 20)).h3("Title");
            let body = repeated_lines("B", n);
            match kind {
                "ordered" => doc.ordered_list([body]),
                "bullet" => doc.bullet_list([body]),
                _ => doc.task_list([(false, body)]),
            };
            let pages = layout(&doc.build(), &fonts);
            let first = if n == 35 { 33 } else { 34 };
            assert_eq!(counts_by_page(&pages, "B"), [first, n - first]);
            assert_eq!(pages.block_pages, [0, 0, 0]);
            assert_eq!(pages[0].elements.len(), 20 + 1 + 1 + first);
            assert_eq!(pages[1].elements.len(), n - first);
            let body_tags: Vec<_> = pages
                .iter()
                .flat_map(texts)
                .filter(|t| t.text == "B")
                .map(|t| t.tag)
                .collect();
            assert!(matches!(body_tags[0], Tagging::Content(_)));
            assert!(body_tags.iter().all(|tag| *tag == body_tags[0]));
        }
    }
}

#[test]
fn callouts_use_remaining_space_and_keep_nested_bookmarks_in_sync() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let mut doc = Textris::new();
    doc.paragraph(repeated_lines("F", 20))
        .h3("Title")
        .boxed(|b| {
            b.paragraph(repeated_lines("B", 56));
        });
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.block_pages, [0, 0, 0]);
    // The bottom padding starts at the last descender, so the 33rd
    // line's trailing leading can share the padding.
    assert_eq!(counts_by_page(&pages, "B"), [33, 23]);
    for page in pages.iter() {
        let (top, bottom) = page
            .elements
            .iter()
            .find_map(|e| match e {
                Element::Rect { y, h, .. } => Some((*y, y + h)),
                _ => None,
            })
            .unwrap();
        assert!(bottom <= theme.page.content_bottom() + FIT_EPSILON);
        for t in texts(page).iter().filter(|t| t.text == "B") {
            assert!(top <= t.baseline);
            assert!(
                t.baseline + fonts.descent(t.style, t.size) + BoxStyle::callout().padding_y
                    <= bottom + FIT_EPSILON
            );
        }
    }
    let mut doc = Textris::new();
    doc.boxed(|b| {
        b.paragraph(repeated_lines("F", 56))
            .h3("Inside")
            .paragraph("Body");
    });
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.outline[0].page_index, 1);
    assert_eq!(counts_by_page(&pages, "Inside"), [0, 1]);
    assert_eq!(counts_by_page(&pages, "Body"), [0, 1]);
    assert_eq!(pages.block_pages, [0]);
}

#[test]
fn a_first_row_that_only_fits_without_the_heading_splits() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.h3("Title").table(["H"], [[repeated_lines("B", 55)]]);
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.block_pages, [0, 0]);
    assert_eq!(counts_by_page(&pages, "B"), [53, 2]);
    assert_eq!(counts_by_page(&pages, "H"), [1, 1]);
    assert_eq!(texts(&pages[1])[0].tag, Tagging::Artifact);
    assert_text_in_bounds(&pages, &Theme::default(), &fonts);
}

#[test]
fn a_header_must_leave_room_for_data_to_repeat() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.table([repeated_lines("H", 56)], [["data"]]);
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(counts_by_page(&pages, "H"), [56, 0]);
    assert_eq!(counts_by_page(&pages, "data"), [0, 1]);
    assert_text_in_bounds(&pages, &Theme::default(), &fonts);
}

#[test]
fn explicit_keeps_combine_and_stop_at_a_forced_break() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph(repeated_lines("F", 50))
        .paragraph("Intro")
        .keep_with_next()
        .bullet_list([repeated_lines("B", 10)])
        .keep_together()
        .keep_with_next()
        .paragraph("End")
        .keep_with_next()
        .page_break()
        .paragraph("New");
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.block_pages, [0, 1, 1, 1, 2, 2]);
    assert_eq!(counts_by_page(&pages, "B"), [0, 10, 0]);
}

#[test]
fn impossible_keep_allows_a_block_to_start_on_the_current_page() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph("F")
        .boxed(|b| {
            b.paragraph(repeated_lines("B", 80));
        })
        .keep_together();
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.block_pages, [0, 0]);
    assert_eq!(pages.len(), 2);
    assert_eq!(counts_by_page(&pages, "B").iter().sum::<usize>(), 80);
}

#[cfg(feature = "markdown-parser")]
#[test]
fn markdown_pagination_preserves_source_map_and_section_references() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph(repeated_lines("F", 52));
    let source = r#"{ numbered = true, label = "data", keep-with-next = true }
### Data

{ keep-with-next = true }
Details [#data]

{ keep-together = true }
- One
- Two
- Three
"#;
    doc.push_markdown(source, &Default::default()).unwrap();
    assert_eq!(doc.source_map(), &[(1, 1), (2, 4), (3, 7)]);
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.block_pages, [0, 1, 1, 1]);
    assert_eq!(pages.outline[0].title, "1. Data");
    assert!(texts(&pages[1]).iter().any(|t| t.text == "Details 1"));
}

#[test]
fn a_box_heading_and_oversized_first_row_start_together() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.paragraph(repeated_lines("F", 20)).boxed(|b| {
        b.h3("Title").table(["H"], [[repeated_lines("B", 54)]]);
    });
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.len(), 2);
    assert_eq!(pages.block_pages, [0, 0]);
    assert_eq!(pages.outline[0].page_index, 0);
    assert!(counts_by_page(&pages, "B")[0] > 0);
    assert_eq!(counts_by_page(&pages, "B").iter().sum::<usize>(), 54);
    assert_text_in_bounds(&pages, &Theme::default(), &fonts);
}

#[test]
fn callout_split_preference_is_bounded_and_can_be_overridden() {
    let fonts = test_fonts();
    let theme = Theme::default();
    let capacity = theme.page.content_bottom() - theme.page.content_top();
    let line = theme.font_size.body * theme.spacing.line_height;
    let padding = 2.0 * BoxStyle::callout().padding_y;
    for (available, keep, page) in [(2.0, false, 1), (4.0, false, 0), (4.0, true, 1)] {
        let mut doc = Textris::new();
        doc.paragraph("F")
            .spacer(capacity - (1.0 + available) * line - padding)
            .boxed(|b| {
                b.paragraph(repeated_lines("B", 8));
            });
        if keep {
            doc.keep_together();
        }
        let pages = layout(&doc.build(), &fonts);
        assert_eq!(pages.block_pages[2], page);
        assert_eq!(counts_by_page(&pages, "B").iter().sum::<usize>(), 8);
        assert_eq!(pages.len(), 2);
    }
}

#[test]
fn columns_preserve_reading_order_and_balance_before_bottom_aligned_total() {
    use crate::{model::Inline, theme::TextStyle};
    let p = |s| Block::Paragraph(vec![Inline::new(s)]);
    let mut doc = Document::default();
    doc.theme.spacing.trim_leading = true;
    doc.theme.page.margin_bottom = Some(92.);
    doc.blocks = vec![
        Block::Columns {
            columns: vec![vec![p("Left"), p("Below")], vec![p("Right")]],
            gap: 18.,
        },
        p("After"),
        Block::VerticalFill,
        Block::Display {
            content: vec![Inline::new("Total")],
            level: None,
            style: TextStyle::Custom {
                size: 15.,
                bold: true,
                align: Align::Right,
            },
        },
        Block::PageBreak,
        p("Next"),
    ];
    let fonts = test_fonts();
    let pages = layout(&doc, &fonts);
    assert_eq!(pages.block_pages, [0, 0, 0, 0, 1, 1]);
    let runs = texts(&pages[0]);
    assert_eq!(
        runs.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
        ["Left", "Below", "Right", "After", "Total"]
    );
    assert_eq!(runs[0].baseline, runs[2].baseline);
    let page = &doc.theme.page;
    assert!((runs[2].x - runs[0].x - (page.content_width() + 18.) / 2.).abs() < FIT_EPSILON);
    assert!(runs[3].baseline > runs[1].baseline);
    assert!((runs[4].baseline - page.content_bottom()).abs() < FIT_EPSILON);
    assert!(
        (runs[4].x + fonts.measure(Style::Bold, "Total", 15.) - page.content_right()).abs()
            < FIT_EPSILON
    );
}

#[test]
fn oversized_columns_flow_in_order_without_overprinting() {
    use crate::model::Inline;
    let p = |s| Block::Paragraph(vec![Inline::new(s)]);
    let mut doc = Document::default();
    doc.theme.page.height = 2. * doc.theme.page.margin_y + 80.;
    doc.blocks.push(Block::Columns {
        columns: vec![vec![p("Long"); 15], vec![p("Last")]],
        gap: 10.,
    });
    let fonts = test_fonts();
    let pages = layout(&doc, &fonts);
    assert!(pages.warnings.contains(&Warning::ColumnsStacked));
    assert!(pages.len() > 1);
    let mut count = 0;
    for page in pages.iter() {
        let mut previous = 0.;
        for text in texts(page) {
            assert_eq!(text.x, doc.theme.page.content_left());
            assert!(text.baseline > previous && text.baseline <= doc.theme.page.content_bottom());
            previous = text.baseline;
            count += 1;
        }
    }
    assert_eq!(count, 16);
    assert_eq!(texts(pages.last().unwrap()).last().unwrap().text, "Last");
}

#[test]
fn themed_form_tables_repeat_headers_and_tag_each_checkbox_once() {
    use crate::{
        model::{Cell, Inline, Table},
        theme::{CellStyle, Rule, TableFormat},
    };
    let mut doc = Document {
        title: Some("Checklist".into()),
        ..Default::default()
    };
    let theme = &mut doc.theme;
    theme.spacing.trim_leading = true;
    theme.page.height = 2. * theme.page.margin_y + 108.;
    theme.checkbox.table_size = Some(10.);
    let mut format = TableFormat::default();
    format.header.bold = true;
    format.header.italic = Some(false);
    format.header.font_size = Some(9.);
    format.body.min_height = Some(24.);
    let rule = Rule {
        color: theme.palette.text,
        width: 0.5,
        dotted: true,
    };
    format.body.cells = vec![
        CellStyle {
            inset_x: Some(18.),
            background: Some(theme.palette.highlight),
            ..Default::default()
        },
        CellStyle {
            subdivisions: Some((3, rule)),
            ..Default::default()
        },
    ];
    theme.table.format = Some(Box::new(format));
    doc.blocks.push(Block::Table(Table {
        headers: vec![
            Cell::Text(vec![Inline::new("Check")]),
            Cell::Text(vec![Inline::new("Code")]),
        ],
        rows: (0..7)
            .map(|i| vec![Cell::Checkbox(i % 2 == 0), Cell::Blank])
            .collect(),
        style: TableStyle::data(),
    }));
    let fonts = test_fonts();
    let pages = layout(&doc, &fonts);
    assert!(pages.len() > 1);
    let mut labels = vec![];
    let mut dividers = 0;
    for (i, page) in pages.iter().enumerate() {
        let header = texts(page)[0];
        assert_eq!(header.text, "Check");
        assert_eq!(header.style, Style::Bold);
        assert_eq!(header.size, 9.);
        assert_eq!(header.tag == Tagging::Artifact, i != 0);
        for element in &page.elements {
            match element {
                Element::Stroke {
                    actual_text: Some((_, label)),
                    ..
                } => labels.push(*label),
                Element::Stroke { dotted: true, .. } => dividers += 1,
                _ => {}
            }
        }
    }
    assert_eq!(labels, ["[x]", "[ ]", "[x]", "[ ]", "[x]", "[ ]", "[x]"]);
    assert_eq!(dividers, 14);
    crate::render::render(&pages, &doc, &fonts).unwrap();
}

#[test]
fn fixed_layout_wraps_long_words_without_moving_writing_fields() {
    use crate::{model::Table, theme::TableFormat};
    let fonts = test_fonts();
    let theme = Theme::default();
    let engine = Engine::new(&fonts, &theme);
    let mut table = Table {
        style: TableStyle {
            format: Some(Box::new(TableFormat {
                fixed_layout: true,
                ..Default::default()
            })),
            columns: ColumnWidths::custom([ColumnWidth::Fraction(1), ColumnWidth::Absolute(60.)]),
            ..TableStyle::data()
        },
        headers: vec![cell("Name"), cell("Count")],
        rows: vec![vec![cell("A"), cell("")]],
    };
    let before = engine.measure_table(&table, 180.).height;
    table.rows[0][0] = cell("AnExtremelyLongUnbrokenNameThatWouldChangeTheColumnWidths");
    assert_eq!(engine.column_widths(&table, 2, 180.), [120., 60.]);
    assert!(engine.measure_table(&table, 180.).height > before);
}

#[test]
fn display_typography_is_independent_of_outline_level() {
    use crate::{
        model::Inline,
        theme::{Rule, TextStyle},
    };
    let mut doc = Document::default();
    doc.theme.headings[2].left_rule = Some((Rule::solid(1., doc.theme.palette.text), 4., 2.));
    doc.blocks = vec![
        Block::Display {
            level: None,
            content: vec![Inline::new("Callout")],
            style: TextStyle::Heading(3),
        },
        // The title fits alone, but it should stay with its paragraph.
        Block::Spacer(
            doc.theme.page.content_bottom()
                - doc.theme.page.content_top()
                - (doc.theme.font_size.h3 + 25.) * doc.theme.spacing.line_height,
        ),
        Block::Display {
            level: Some(1),
            content: vec![Inline::new("Title")],
            style: TextStyle::Custom {
                size: 25.,
                bold: true,
                align: Align::Center,
            },
        },
        Block::Paragraph(vec![Inline::new("Body")]),
    ];
    let fonts = test_fonts();
    let pages = layout(&doc, &fonts);
    assert_eq!(pages.block_pages, [0, 0, 1, 1]);
    assert_eq!(pages.outline.len(), 1);
    let entry = &pages.outline[0];
    assert_eq!(
        (entry.title.as_str(), entry.level, entry.page_index),
        ("Title", 1, 1)
    );
    assert_eq!(entry.y, doc.theme.page.content_top());
    assert!(matches!(
        pages.structure[0],
        StructNode::Leaf {
            tag: StructTag::Paragraph,
            ..
        }
    ));
    assert!(pages[0].elements.iter().any(
        |e| matches!(e,Element::Stroke{points,..} if points[0].0==doc.theme.page.content_left()-4.)
    ));
}

#[test]
fn a_header_that_leaves_no_room_for_body_text_does_not_repeat() {
    use crate::theme::TableFormat;
    let fonts = test_fonts();
    let mut doc = Textris::new();
    let theme = doc.theme_mut();
    theme.page.height = 2. * theme.page.margin_y + 80.;
    let bottom = theme.page.content_bottom();
    let mut format = TableFormat::default();
    format.header.min_height = Some(68.);
    theme.table.format = Some(Box::new(format));
    doc.table(["Header"], [["First"], ["Last"]]);
    let doc = doc.build();
    let pages = layout(&doc, &fonts);
    assert!(pages.warnings.contains(&Warning::HeaderNotRepeated));
    assert_eq!(pages.len(), 2);
    assert_eq!(
        texts(&pages[1])
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>(),
        ["First", "Last"]
    );
    assert!(
        pages
            .iter()
            .flat_map(texts)
            .all(|t| t.baseline <= bottom + FIT_EPSILON)
    );
    crate::render::render(&pages, &doc, &fonts).unwrap();
}

#[test]
fn split_cells_keep_their_own_line_spacing_and_trim_leading() {
    use crate::theme::{CellStyle, TableFormat};
    let fonts = test_fonts();
    let mut doc = Textris::new();
    let theme = doc.theme_mut();
    theme.spacing.trim_leading = true;
    let size = theme.font_size.body;
    let advance = size * theme.spacing.line_height;
    let height = fonts.cap_height(Style::Regular, size) + 4. * advance;
    theme.page.height = 2. * theme.page.margin_y + height + 2. * theme.table.inset_y;
    let mut format = TableFormat::default();
    format.body.cells.push(CellStyle {
        font_size: Some(2. * size),
        ..Default::default()
    });
    theme.table.format = Some(Box::new(format));
    doc.label_table([["Title", "1\n2\n3\n4\n5\n6\n7\n8\n9\n10"]]);
    let pages = layout(&doc.build(), &fonts);
    assert_eq!(pages.len(), 2);
    assert_eq!(texts(&pages[0]).len(), 6);
    assert_eq!(texts(&pages[1]).len(), 5);
    for page in pages.iter() {
        let lines = texts(page);
        assert!((lines[2].baseline - lines[1].baseline - advance).abs() < FIT_EPSILON);
    }
}

#[test]
fn ignored_breaks_and_fill_do_not_change_column_height() {
    use crate::model::Inline;
    let p = |s| Block::Paragraph(vec![Inline::new(s)]);
    let fonts = test_fonts();
    let mut doc = Document::default();
    doc.blocks.push(Block::Columns {
        columns: vec![vec![
            Block::PageBreak,
            p("First"),
            Block::VerticalFill,
            Block::PageBreak,
            p("Second"),
        ]],
        gap: 0.,
    });
    doc.blocks.push(p("Third"));
    let pages = layout(&doc, &fonts);
    let lines = texts(&pages[0]);
    assert!(
        ((lines[2].baseline - lines[1].baseline) - (lines[1].baseline - lines[0].baseline)).abs()
            < FIT_EPSILON
    );
}

#[test]
fn extreme_row_minimum_preserves_text_without_unbounded_spacer_pages() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.label_table_with(|t| {
        t.spacer("Notes", f32::MAX);
    });
    doc.paragraph("After");
    let doc = doc.build();
    let pages = layout(&doc, &fonts);
    assert!(pages.warnings.contains(&Warning::RowHeightConstrained));
    assert_eq!(pages.len(), 2);
    assert_eq!(texts(&pages[0])[0].text, "Notes");
    assert_eq!(texts(&pages[1])[0].text, "After");
    crate::render::render(&pages, &doc, &fonts).unwrap();
}

#[test]
fn large_checkboxes_stay_inside_wrapped_task_items() {
    let fonts = test_fonts();
    for trim in [false, true] {
        let mut doc = Textris::new();
        doc.theme_mut().spacing.trim_leading = trim;
        doc.theme_mut().checkbox.unchecked_size = Some(30.);
        doc.task_list([(false, "First\nline"), (true, "Next")]);
        let doc = doc.build();
        let pages = layout(&doc, &fonts);
        let Element::Stroke { points, .. } = &pages[0].elements[0] else {
            panic!("missing marker")
        };
        assert!(points[0].1 >= doc.theme.page.content_top() - FIT_EPSILON);
        let labels = texts(&pages[0]);
        assert_eq!(labels[0].x, labels[2].x);
        assert!(labels[2].baseline > points[2].1);
    }
}

#[test]
fn disabling_writing_space_preserves_checkbox_height() {
    use crate::model::{Cell, Table};
    let fonts = test_fonts();
    let mut doc = Document::default();
    doc.theme.table.inset_y = 0.;
    doc.blocks.push(Block::Table(Table {
        headers: vec![],
        rows: vec![vec![Cell::Checkbox(true), Cell::Spacer(1000.)]],
        style: TableStyle::data(),
    }));
    let limits = Limits {
        max_spacer_pages: 0,
        ..Limits::default()
    };
    let pages = layout_with_limits(&doc, &fonts, &limits).unwrap();
    assert_eq!(pages.len(), 1);
    assert!(pages.warnings.contains(&Warning::RowHeightConstrained));
    assert!(
        pages[0]
            .elements
            .iter()
            .any(|e| matches!(e, Element::Rect {w,h,..} if *w == *h && *w > 0.))
    );
}

#[test]
fn extreme_absolute_widths_scale_without_overflow() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.table_styled(
        &TableStyle {
            columns: ColumnWidths::Custom(vec![ColumnWidth::Absolute(f32::MAX); 2]),
            ..TableStyle::data()
        },
        ["Left", "Right"],
        [["A", "B"]],
    );
    let doc = doc.build();
    let pages = layout_with_limits(&doc, &fonts, &Limits::default()).unwrap();
    assert!(pages.warnings.contains(&Warning::WidthConstrained));
    let runs = texts(&pages[0]);
    assert_eq!(runs.len(), 4);
    assert!(runs[1].x > runs[0].x && runs[1].x < doc.theme.page.content_right());
    crate::render::render(&pages, &doc, &fonts).unwrap();
}

#[test]
fn extreme_writing_fields_fit_their_lines_and_keep_the_text() {
    let fonts = test_fonts();
    let mut doc = Textris::new();
    doc.header_right(crate::build::text("Signature").fill_in(f32::INFINITY));
    doc.table(
        ["First", "Second"],
        [[
            crate::build::text("A").fill_in(f32::MAX),
            crate::build::text("B").fill_in(f32::MAX),
        ]],
    );
    let doc = doc.build();
    let pages = layout_with_limits(&doc, &fonts, &Limits::default()).unwrap();
    assert!(pages.warnings.contains(&Warning::FillInConstrained));
    assert_eq!(
        texts(&pages[0])
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>(),
        ["First", "Second", "A", "B"]
    );
    for element in &pages[0].elements {
        if let Element::Stroke { points, .. } = element {
            assert!(
                points
                    .iter()
                    .all(|(x, _)| *x <= doc.theme.page.content_right() + FIT_EPSILON)
            );
        }
    }
    crate::render::render(&pages, &doc, &fonts).unwrap();
}

#[test]
fn discarded_column_measurements_do_not_report_warnings() {
    use crate::model::Inline;
    let fonts = test_fonts();
    let mut doc = Document::default();
    doc.theme.spacing.prose_width = 0.5;
    let narrow = 1.5;
    doc.blocks.push(Block::Columns {
        columns: vec![
            vec![Block::Paragraph(vec![Inline::new("x".repeat(200))])],
            vec![],
        ],
        gap: doc.theme.page.content_width() - 2. * narrow,
    });
    let pages = layout_with_limits(&doc, &fonts, &Limits::default()).unwrap();
    assert_eq!(pages.warnings, BTreeSet::from([Warning::ColumnsStacked]));
}
