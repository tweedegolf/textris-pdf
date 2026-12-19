//! Resource policy shared by parsing, layout and export.
//!
//! Hard limits return errors instead of a partial document. Limits on
//! decorative space recover locally and report a warning.

use std::{collections::BTreeSet, fmt};

use crate::model::{Block, Document, Inline, SectionContent};

/// Limits for one operation. PDF bundles share a single budget across parts.
/// Counts bound specific allocations, not the process's total heap usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum total PDF pages, including each part's first page.
    pub max_pages: usize,
    /// Maximum combined box and column depth. Capped at 64 for stack safety.
    pub max_nesting: usize,
    /// Maximum Markdown source bytes per parse, or static UTF-8 text bytes per export.
    pub max_text_bytes: usize,
    /// Maximum model items (blocks, list entries, columns, rectangular table
    /// cells and inline runs). Also bounds block measurement attempts.
    pub max_items: usize,
    /// Maximum display-list primitives across all pages.
    pub max_elements: usize,
    /// Larger row minima fall back to one page of writing space (zero disables minima).
    pub max_spacer_pages: usize,
    /// Maximum underscores per DOCX inline writing field.
    pub max_fill_chars: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pages: 10_000,
            max_nesting: 32,
            max_text_bytes: 8 * 1024 * 1024,
            max_items: 500_000,
            max_elements: 1_000_000,
            max_spacer_pages: 100,
            max_fill_chars: 4096,
        }
    }
}

impl Limits {
    pub(crate) fn depth(self) -> usize {
        self.max_nesting.min(64)
    }
}

/// A hard limit exceeded before producing output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitError {
    Pages,
    Nesting,
    TextBytes,
    Items,
    Elements,
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let resource = match self {
            Self::Pages => "page count",
            Self::Nesting => "nesting depth",
            Self::TextBytes => "text bytes",
            Self::Items => "document items",
            Self::Elements => "drawing elements",
        };
        write!(f, "document limit exceeded for {resource}")
    }
}

impl std::error::Error for LimitError {}

/// Layout diagnostics, deduplicated per output. PDF rendering rejects
/// [`Self::RowOverflow`] and [`Self::InvalidSheet`] to protect fixed forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Warning {
    /// An unavailable glyph was replaced with a visible marker.
    GlyphSubstituted,
    /// A private-use symbol has a printable Unicode code in extracted PDF text.
    PrivateUseMapping,
    /// A character incompatible with PDF output was removed.
    InvalidCharacterRemoved,
    /// A requested block or column width was adjusted to fit.
    WidthConstrained,
    /// Extra writing space exceeded the row budget.
    RowHeightConstrained,
    /// A PDF writing field or generated DOCX underscore run was shortened.
    FillInConstrained,
    /// Side-by-side groups were placed one after another at full width.
    ColumnsStacked,
    /// Repeating the table header would leave too little room for a body row.
    HeaderNotRepeated,
    /// Content exceeded an exact row height. Positions are one-based.
    RowOverflow {
        block: usize,
        row: usize,
        column: usize,
    },
    /// A fixed sheet could not be placed intact at this one-based block index.
    InvalidSheet { block: usize },
    /// Word export kept the contents of a deeply nested box without another table.
    BoxFlattened,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GlyphSubstituted => {
                "A replacement symbol appears where the fonts lack a character."
            }
            Self::PrivateUseMapping => "Private-use symbols copy as Unicode codes.",
            Self::InvalidCharacterRemoved => "Unsupported control characters were removed.",
            Self::WidthConstrained => "A block or column width was adjusted to fit.",
            Self::RowHeightConstrained => "Extra writing space in a table row was reduced.",
            Self::FillInConstrained => "A writing field was shortened to fit.",
            Self::ColumnsStacked => "Columns were stacked to fit the page.",
            Self::HeaderNotRepeated => "A table header was too tall to repeat.",
            Self::InvalidSheet { block } => {
                return write!(
                    f,
                    "fixed sheet at block {block} cannot fit its page geometry"
                );
            }
            Self::RowOverflow { block, row, column } => {
                return write!(
                    f,
                    "block {block}, row {row}, column {column} exceeds the fixed row height"
                );
            }
            Self::BoxFlattened => "Deeply nested callouts share an outer box.",
        })
    }
}

/// An exported PDF or DOCX and the adjustments made to produce it.
#[derive(Debug)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub warnings: BTreeSet<Warning>,
}

/// Check the model before cloning or descending into section resolution.
/// A ragged table allocates a structure cell for every slot of its grid.
pub(crate) fn check_document(doc: &Document, mut remaining: Limits) -> Result<Limits, LimitError> {
    fn text(left: &mut Limits, value: &str) -> Result<(), LimitError> {
        charge(&mut left.max_text_bytes, value.len(), LimitError::TextBytes)
    }
    fn runs(values: &[Inline], left: &mut Limits) -> Result<(), LimitError> {
        charge(&mut left.max_items, values.len(), LimitError::Items)?;
        for run in values {
            text(left, &run.text)?;
            if let Some(label) = &run.section_ref {
                text(left, label)?;
            }
        }
        Ok(())
    }
    fn visit(blocks: &[Block], depth: usize, left: &mut Limits) -> Result<(), LimitError> {
        if depth > left.depth() {
            return Err(LimitError::Nesting);
        }
        charge(&mut left.max_items, blocks.len(), LimitError::Items)?;
        for block in blocks {
            match block {
                Block::Sheet { body, bottom } => {
                    visit(body, depth + 1, left)?;
                    visit(bottom, depth + 1, left)?;
                }
                Block::Styled { block, style } => {
                    if let Some(title) = &style.running_title {
                        text(left, title)?;
                    }
                    if let Some(n) = &style.numbering {
                        text(left, &n.prefix)?;
                        text(left, &n.suffix)?;
                    }
                    visit(std::slice::from_ref(block), depth + 1, left)?
                }
                Block::Paginated { block, .. } => {
                    visit(std::slice::from_ref(block), depth + 1, left)?
                }
                Block::Box { content, .. } => visit(content, depth + 1, left)?,
                Block::Columns { columns, .. } => {
                    charge(&mut left.max_items, columns.len(), LimitError::Items)?;
                    for col in columns {
                        visit(col, depth + 1, left)?;
                    }
                }
                Block::Heading { content, label, .. } => {
                    if let Some(label) = label {
                        text(left, label)?;
                    }
                    runs(content, left)?;
                }
                Block::Paragraph(content) | Block::Display { content, .. } => runs(content, left)?,
                Block::BulletList(items) | Block::OrderedList { items, .. } => {
                    charge(&mut left.max_items, items.len(), LimitError::Items)?;
                    for item in items {
                        runs(item, left)?;
                    }
                }
                Block::TaskList(items) => {
                    charge(&mut left.max_items, items.len(), LimitError::Items)?;
                    for item in items {
                        runs(&item.content, left)?;
                    }
                }
                Block::Table(table)
                | Block::GroupedTable(crate::model::GroupedTable { table, .. }) => {
                    if let Block::GroupedTable(grouped) = block {
                        charge(&mut left.max_items, grouped.groups.len(), LimitError::Items)?;
                        for group in &grouped.groups {
                            text(left, &group.title)?;
                        }
                    }
                    let slots = table.columns().max(1).saturating_mul(
                        table
                            .rows
                            .len()
                            .saturating_add(usize::from(!table.headers.is_empty())),
                    );
                    charge(&mut left.max_items, slots, LimitError::Items)?;
                    for cell in table.headers.iter().chain(table.rows.iter().flatten()) {
                        runs(cell.inlines(), left)?;
                    }
                }
                Block::PageBreak | Block::Rule(_) | Block::Spacer(_) | Block::VerticalFill => {}
            }
        }
        Ok(())
    }

    for value in [&doc.title, &doc.language].into_iter().flatten() {
        text(&mut remaining, value)?;
    }
    for chrome in [&doc.header, &doc.footer] {
        for slot in [&chrome.left, &chrome.center, &chrome.right]
            .into_iter()
            .flatten()
        {
            match slot {
                SectionContent::Text(s) => text(&mut remaining, s)?,
                SectionContent::Spans(spans) => runs(spans, &mut remaining)?,
                SectionContent::RunningTitle | SectionContent::PageCounter(_) => {}
            }
        }
    }
    visit(&doc.blocks, 0, &mut remaining)?;
    Ok(remaining)
}

pub(crate) fn charge(left: &mut usize, amount: usize, error: LimitError) -> Result<(), LimitError> {
    *left = left.checked_sub(amount).ok_or(error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        build::{Bundle, Textris},
        fonts::test_fonts,
        layout::layout_with_limits,
        model::{Cell, Table},
        render::RenderError,
        theme::TableStyle,
    };

    #[test]
    fn bundle_shares_limits_and_reports_adjustments_from_all_parts() {
        let fonts = test_fonts();
        let mut first = Textris::new();
        first.paragraph("é");
        let mut second = Textris::new();
        second.paragraph("X\0");
        second.theme_mut().spacing.prose_width = 1.1;
        let mut bundle = Bundle::new();
        bundle.push(&first).push(&second);
        let exact = Limits {
            max_pages: 2,
            max_elements: 2,
            max_text_bytes: 4,
            max_items: 4,
            ..Limits::default()
        };
        let output = bundle.render_with_limits(&fonts, &exact).unwrap();
        assert_eq!(
            output.warnings,
            BTreeSet::from([Warning::InvalidCharacterRemoved, Warning::WidthConstrained])
        );
        for (limits, expected) in [
            (
                Limits {
                    max_pages: 1,
                    ..exact
                },
                LimitError::Pages,
            ),
            (
                Limits {
                    max_elements: 1,
                    ..exact
                },
                LimitError::Elements,
            ),
            (
                Limits {
                    max_text_bytes: 3,
                    ..exact
                },
                LimitError::TextBytes,
            ),
            (
                Limits {
                    max_items: 3,
                    ..exact
                },
                LimitError::Items,
            ),
        ] {
            assert!(
                matches!(bundle.render_with_limits(&fonts, &limits), Err(RenderError::Limit(error)) if error == expected)
            );
        }
    }

    #[test]
    fn page_budget_includes_first_page_and_forced_breaks() {
        let fonts = test_fonts();
        let mut doc = Textris::new();
        let mut limits = Limits {
            max_pages: 0,
            ..Limits::default()
        };
        assert!(matches!(
            doc.render_with_limits(&fonts, &limits),
            Err(RenderError::Limit(LimitError::Pages))
        ));
        doc.created_at(1_700_000_000)
            .paragraph("A")
            .page_break()
            .paragraph("B");
        limits.max_pages = 1;
        assert!(matches!(
            doc.render_with_limits(&fonts, &limits),
            Err(RenderError::Limit(LimitError::Pages))
        ));
        limits.max_pages = 2;
        let output = doc.render_with_limits(&fonts, &limits).unwrap();
        assert!(output.warnings.is_empty());
        assert_eq!(output.bytes, doc.render(&fonts).unwrap());
    }

    #[test]
    fn ragged_tables_are_charged_at_their_rectangular_size() {
        let fonts = test_fonts();
        let mut doc = Document::default();
        doc.blocks.push(Block::Table(Table {
            style: TableStyle::data(),
            headers: vec![],
            rows: vec![vec![Cell::Blank; 20], vec![], vec![]],
        }));
        let mut limits = Limits {
            max_items: 60,
            ..Limits::default()
        };
        assert_eq!(
            layout_with_limits(&doc, &fonts, &limits).unwrap_err(),
            LimitError::Items
        );
        limits.max_items += 1;
        assert_eq!(layout_with_limits(&doc, &fonts, &limits).unwrap().nodes, 60);
    }

    #[test]
    fn nesting_counts_both_boxes_and_columns() {
        let fonts = test_fonts();
        let mut doc = Textris::new();
        doc.push_block(Block::Columns {
            columns: vec![vec![Block::Box {
                style: Default::default(),
                content: vec![Block::Paragraph(vec![Inline::new("ok")])],
            }]],
            gap: 0.,
        });
        let mut limits = Limits {
            max_nesting: 1,
            ..Limits::default()
        };
        assert!(matches!(
            doc.render_with_limits(&fonts, &limits),
            Err(RenderError::Limit(LimitError::Nesting))
        ));
        limits.max_nesting = 2;
        doc.render_with_limits(&fonts, &limits).unwrap();
    }

    #[cfg(feature = "markdown-parser")]
    #[test]
    fn parse_limits_fail_without_mutating_the_builder() {
        let mut doc = Textris::new();
        let mut options = crate::markdown::ParseOptions::default();
        options.limits.max_text_bytes = 4;
        options.limits.max_nesting = 1;
        doc.push_markdown("> é", &options).unwrap();
        assert!(doc.push_markdown("> é!", &options).is_err());
        assert!(doc.push_markdown(">> x", &options).is_err());
        assert_eq!(doc.source_map(), [(0, 1)]);
        assert_eq!(doc.document().blocks.len(), 1);
    }

    #[cfg(feature = "docx")]
    #[test]
    fn docx_recovers_from_excessive_fill_and_rejects_excessive_input() {
        let mut doc = Textris::new();
        doc.paragraph(crate::build::text("Label").fill_in(1000.));
        let mut limits = Limits {
            max_fill_chars: 2,
            ..Limits::default()
        };
        let output = doc.to_docx_with_limits(&limits).unwrap();
        assert!(output.bytes.starts_with(b"PK"));
        assert_eq!(
            output.warnings,
            BTreeSet::from([Warning::FillInConstrained])
        );
        limits.max_text_bytes = 4;
        let error = doc.to_docx_with_limits(&limits).unwrap_err();
        assert_eq!(
            error.get_ref().unwrap().downcast_ref::<LimitError>(),
            Some(&LimitError::TextBytes)
        );
    }

    #[test]
    fn at_the_nesting_ceiling_a_form_still_exports() {
        let limits = Limits {
            max_nesting: usize::MAX,
            ..Limits::default()
        };
        #[cfg(feature = "markdown-parser")]
        {
            let options = crate::markdown::ParseOptions {
                limits,
                ..Default::default()
            };
            let source = format!("{} text", ">".repeat(limits.depth()));
            crate::markdown::parse_markdown(&source, &options).unwrap();
            assert!(crate::markdown::parse_markdown(&format!(">{source}"), &options).is_err());
        }
        let mut block = Block::Paragraph(vec![Inline::new("Contents")]);
        for _ in 0..limits.depth() {
            block = Block::Box {
                style: Default::default(),
                content: vec![block],
            };
        }
        let mut doc = crate::build::Textris::new();
        doc.push_block(block);
        let output = doc
            .render_with_limits(&crate::fonts::test_fonts(), &limits)
            .unwrap();
        assert!(output.bytes.starts_with(b"%PDF-"));
        #[cfg(feature = "docx")]
        assert!(
            doc.to_docx_with_limits(&limits)
                .unwrap()
                .warnings
                .contains(&Warning::BoxFlattened)
        );
    }
}
