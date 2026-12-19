//! Optional Markdown export, gated behind the `markdown` cargo feature.
//!
//! This translates the layout-agnostic [`Document`] model into a
//! GitHub-flavored Markdown string. Like the [`docx`](crate::docx) export it is
//! a *structural* translation: it reproduces the document's content and coarse
//! structure (headings, paragraphs, tables, lists and callout boxes) but not
//! the pixel-level styling of the PDF renderer.
//!
//! Markdown cannot express everything the model holds, so a few encoding
//! choices are made:
//!
//! - **Emphasis** maps to `**bold**`, `*italic*`, `***bold italic***` and
//!   `` `mono` `` (an inline code span). Inline [`color`](Inline::color) has no
//!   portable Markdown form and is dropped.
//! - **Text** is backslash-escaped only where a character would otherwise be
//!   syntax: emphasis and code markers, `[`, `|`, `~`, a tag-like `<`, an
//!   entity-like `&`, a heading's trailing `#`s and a block marker opening a
//!   line (`# `, `- `, `1. `, …). Ordinary punctuation reads as written, while
//!   the output still renders literally and parses back with the
//!   [dialect parser](super::escape).
//!   Content inside a `` `mono` `` run is emitted verbatim (Markdown does not
//!   escape inside code spans), except that newlines fold to spaces (a code
//!   span cannot hold a line break) and, within table cells, pipes and
//!   backslashes are encoded (see [`mono_cell`](super::mono_cell)).
//! - **Hard line breaks** (a `'\n'` within a run) become Markdown hard breaks
//!   (a line ending in two spaces).
//! - **Tables** become GitHub-flavored tables, keeping per-column alignment in
//!   the delimiter row. A [`Cell::FillIn`] becomes an underscore run; blank and
//!   spacer cells are empty. A table with no header row (a label table) still
//!   gets an empty header, which GitHub-flavored Markdown requires.
//! - **Inline fill-ins** ([`Inline::fill_in`]) become a fixed underscore run;
//!   their length in points has no Markdown equivalent.
//! - **Ordered lists** always number with `1.`, `2.`, … Markdown has no lettered
//!   list, so a [`ListMarker::LowerAlpha`](crate::model::ListMarker) list is
//!   numbered too.
//! - **Callout [`Box`](Block::Box)es** become blockquotes (`>`).
//! - **Headings are not numbered**: even a numbered heading renders as plain
//!   text (Markdown renderers commonly number headings themselves).
//!   [`section_ref`](Inline::section_ref) references resolve to the referenced
//!   heading's title in double quotes (e.g. `"Vision"`) rather than a number,
//!   so [`Textris::to_markdown`](crate::build::Textris::to_markdown) uses
//!   [`Document::resolve_sections_unnumbered`](crate::model::Document::resolve_sections_unnumbered).
//! - The page **footer** is appended at the bottom of the document, below a
//!   `---` rule, one section per line. Page counters have no meaning without
//!   pages and are dropped. The page **header**, page breaks and spacers have
//!   no Markdown equivalent and are dropped.
//!
//! The entry point is [`to_markdown`]; the builder also exposes
//! [`Textris::to_markdown`](crate::build::Textris::to_markdown) and
//! [`Textris::write_markdown_to_file`](crate::build::Textris::write_markdown_to_file).

use super::escape::{escape_line, mono, mono_cell};
use crate::{
    model::{Block, Cell, Chrome, Document, Inline, SectionContent, Table},
    theme::Align,
};

/// The context an inline run is rendered in: flowing text keeps `'\n'` hard
/// breaks for a later pass and each of its lines may open a block, a heading
/// is one line, and a table cell must stay on one line, so its breaks become
/// `<br>` and its code spans encode pipes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineContext {
    Flow,
    Heading,
    Cell,
}

/// Translate a [`Document`] into a GitHub-flavored Markdown string.
///
/// The document is translated as-is; references are *not* resolved here (use
/// [`Textris::to_markdown`](crate::build::Textris::to_markdown), which resolves
/// them first, or call
/// [`Document::resolve_sections_unnumbered`](crate::model::Document::resolve_sections_unnumbered)
/// yourself).
pub fn to_markdown(document: &Document) -> String {
    let mut parts = Vec::new();
    let body = render_blocks(&document.blocks);
    if !body.is_empty() {
        parts.push(body);
    }
    if let Some(footer) = render_footer(&document.footer) {
        parts.push(footer);
    }
    let markdown = parts.join("\n\n");
    if markdown.is_empty() {
        markdown
    } else {
        format!("{markdown}\n")
    }
}

/// Render the page footer as a trailing block: a `---` rule followed by each
/// non-empty section on its own line. Returns `None` when the footer holds no
/// static content to show.
fn render_footer(footer: &Chrome) -> Option<String> {
    let sections: Vec<String> = [&footer.left, &footer.center, &footer.right]
        .into_iter()
        .flatten()
        .filter_map(section_text)
        .filter(|section| !section.trim().is_empty())
        .collect();
    if sections.is_empty() {
        return None;
    }
    Some(format!("---\n\n{}", sections.join("  \n")))
}

/// Render one footer/header section to inline Markdown. A page counter has no
/// pages to count without pagination, so it yields `None` and is dropped.
fn section_text(content: &SectionContent) -> Option<String> {
    match content {
        SectionContent::Text(text) => {
            Some(hard_breaks(&escape_text(text, InlineContext::Flow, true)))
        }
        SectionContent::Spans(spans) => {
            Some(hard_breaks(&render_inlines(spans, InlineContext::Flow)))
        }
        SectionContent::RunningTitle | SectionContent::PageCounter(_) => None,
    }
}

/// Render a sequence of blocks, one blank line between them. Blocks with no
/// Markdown form (page breaks, spacers) drop out.
fn render_blocks(blocks: &[Block]) -> String {
    blocks
        .iter()
        .filter_map(render_block)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Render one block, or `None` for a block that has no Markdown representation.
fn render_block(block: &Block) -> Option<String> {
    let markdown = match block {
        Block::Sheet { body, bottom } => render_blocks(body) + "\n\n" + &render_blocks(bottom),
        Block::Styled { block, .. } | Block::Paginated { block, .. } => return render_block(block),
        Block::Heading { level, content, .. }
        | Block::Display {
            level: Some(level),
            content,
            ..
        } => {
            let hashes = "#".repeat((*level).clamp(1, 6) as usize);
            format!("{hashes} {}", heading_text(content))
        }
        Block::Display {
            content: inlines, ..
        }
        | Block::Paragraph(inlines) => hard_breaks(&render_inlines(inlines, InlineContext::Flow)),
        Block::GroupedTable(grouped) => render_table(&grouped.flat()),
        Block::Table(table) => render_table(table),
        Block::TaskList(items) => items
            .iter()
            .map(|item| {
                let checkbox = if item.checked { "- [x]" } else { "- [ ]" };
                list_item(checkbox, &item.content)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Block::BulletList(items) => items
            .iter()
            .map(|item| list_item("-", item))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::OrderedList { items, .. } => items
            .iter()
            .enumerate()
            .map(|(i, item)| list_item(&format!("{}.", i + 1), item))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Box { content, .. } => blockquote(&render_blocks(content)),
        // No Markdown equivalent: a page break is a print-only concept and a
        // spacer's blank line is already implied by the block separation.
        Block::Columns { columns, .. } => columns
            .iter()
            .map(|c| render_blocks(c))
            .collect::<Vec<_>>()
            .join("\n\n"),
        Block::Rule(_) | Block::VerticalFill | Block::PageBreak | Block::Spacer(_) => return None,
    };
    Some(markdown)
}

/// A list item: `prefix` (the bullet, number or checkbox) then the item's text,
/// with any hard breaks continued at an indent that aligns past the marker.
fn list_item(prefix: &str, inlines: &[Inline]) -> String {
    let indent = " ".repeat(prefix.chars().count() + 1);
    let body = render_inlines(inlines, InlineContext::Flow).replace('\n', &format!("  \n{indent}"));
    format!("{prefix} {body}")
}

/// Prefix every line of `content` with a blockquote marker.
fn blockquote(content: &str) -> String {
    content
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render a model table as a GitHub-flavored Markdown table: a header row, a
/// delimiter row carrying per-column alignment, then the body rows. Rows are
/// padded so every row has the same number of cells.
fn render_table(table: &Table) -> String {
    let columns = table.columns().max(1);
    let style = &table.style;

    let header = if table.has_header() {
        (0..columns)
            .map(|c| cell_text(table.headers.get(c)))
            .collect()
    } else {
        // A GitHub-flavored table always needs a header row, so a headerless
        // (label) table gets an empty one.
        vec![String::new(); columns]
    };

    let delimiter = (0..columns)
        .map(
            |c| match style.align.get(c).copied().unwrap_or(Align::Left) {
                Align::Left => "---".to_string(),
                Align::Center => ":---:".to_string(),
                Align::Right => "---:".to_string(),
            },
        )
        .collect::<Vec<_>>();

    let mut lines = vec![row_line(&header), row_line(&delimiter)];
    for row in &table.rows {
        let cells = (0..columns)
            .map(|c| cell_text(row.get(c)))
            .collect::<Vec<_>>();
        lines.push(row_line(&cells));
    }
    lines.join("\n")
}

/// Wrap a row's cells in the `| a | b |` pipe syntax.
fn row_line(cells: &[String]) -> String {
    format!("| {} |", cells.join(" | "))
}

/// The Markdown for a single table cell. Missing, blank and spacer cells are
/// empty; a fill-in cell becomes an underscore run. Newlines become `<br>`, as
/// a cell must stay on its source line; pipes are escaped by the punctuation
/// escaping (and by [`mono_cell`] inside code spans), keeping the table grid
/// intact.
fn cell_text(cell: Option<&Cell>) -> String {
    match cell {
        Some(Cell::Text(inlines)) => {
            render_inlines(inlines, InlineContext::Cell).replace('\n', "<br>")
        }
        Some(Cell::Checkbox(checked)) => if *checked { "[x]" } else { "[ ]" }.to_owned(),
        Some(Cell::FillIn) => "________".to_string(),
        _ => String::new(),
    }
}

/// Render a heading's inlines on its one line: hard breaks collapse to spaces,
/// and a trailing run of `#`s is escaped, as Markdown would otherwise take it
/// for a closing sequence and drop it.
fn heading_text(inlines: &[Inline]) -> String {
    let text = render_inlines(inlines, InlineContext::Heading).replace('\n', " ");
    let content = text.trim_end();
    let before = content.trim_end_matches('#');
    if before.len() < content.len() && (before.is_empty() || before.ends_with(char::is_whitespace))
    {
        format!("{before}\\{}", &text[before.len()..])
    } else {
        text
    }
}

/// Render a run of inlines to Markdown. In flowing text, a run that starts a
/// line is escaped against opening a block there.
fn render_inlines(inlines: &[Inline], context: InlineContext) -> String {
    let mut out = String::new();
    for inline in inlines {
        let line = out.trim_end_matches([' ', '\t']);
        let line_start =
            context == InlineContext::Flow && (line.is_empty() || line.ends_with('\n'));
        out.push_str(&render_inline(inline, context, line_start));
    }
    out
}

/// Render one inline run: an underscore blank for a fill-in, an inline code
/// span for `mono`, otherwise the escaped text wrapped in the run's emphasis
/// markers.
fn render_inline(inline: &Inline, context: InlineContext, line_start: bool) -> String {
    if inline.fill_in.is_some() {
        return "________".to_string();
    }
    if inline.mono {
        // An empty code span has no Markdown form; `mono("")` emits an empty
        // comment for the parser's sake, which has no place in display output.
        if inline.text.is_empty() {
            return String::new();
        }
        return match context {
            InlineContext::Flow | InlineContext::Heading => mono(&inline.text),
            InlineContext::Cell => mono_cell(&inline.text),
        };
    }
    // Emphasis markers precede the text, so it cannot open a block.
    let emphasized = inline.bold || inline.italic;
    let escaped = escape_text(&inline.text, context, line_start && !emphasized);
    let marker = match (inline.bold, inline.italic) {
        (true, true) => "***",
        (true, false) => "**",
        (false, true) => "*",
        (false, false) => return escaped,
    };
    // Emphasis markers must hug non-space text, so keep any surrounding
    // whitespace outside them.
    let start = escaped.len() - escaped.trim_start().len();
    let end = escaped.trim_end().len();
    if start >= end {
        return escaped;
    }
    format!(
        "{}{marker}{}{marker}{}",
        &escaped[..start],
        &escaped[start..end],
        &escaped[end..]
    )
}

/// Escape a run's text line by line: after a hard break, only flowing text
/// starts a new line (a heading joins its lines, a cell breaks with `<br>`).
fn escape_text(text: &str, context: InlineContext, line_start: bool) -> String {
    text.split('\n')
        .enumerate()
        .map(|(i, line)| {
            escape_line(
                line,
                if i == 0 {
                    line_start
                } else {
                    context == InlineContext::Flow
                },
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Turn `'\n'` hard breaks into Markdown hard breaks (a line ending in two
/// spaces).
fn hard_breaks(text: &str) -> String {
    text.replace('\n', "  \n")
}

#[cfg(test)]
mod tests {
    use crate::{
        build::{Textris, bold, cell, fill_in, mono, muted, text},
        model::{ListMarker, SectionContent},
    };

    #[test]
    fn headings_use_hash_prefixes() {
        let mut doc = Textris::new();
        doc.h1("Title");
        doc.h3("Section");
        let md = doc.to_markdown();
        assert!(md.contains("# Title"), "{md}");
        assert!(md.contains("### Section"), "{md}");
    }

    #[test]
    fn emphasis_maps_to_markers_and_hugs_whitespace() {
        let mut doc = Textris::new();
        doc.paragraph(text("a ").bold("b").normal(" ").italic("c").mono("d"));
        let md = doc.to_markdown();
        // The bold/italic markers sit against the words, not the spaces around
        // them, and the mono run is an inline code span.
        assert!(md.contains("a **b** *c*`d`"), "{md}");
    }

    #[test]
    fn metacharacters_are_escaped() {
        let mut doc = Textris::new();
        doc.paragraph("use *stars* and _underscores_ and a # hash");
        let md = doc.to_markdown();
        assert!(md.contains(r"\*stars\* and \_underscores\_"), "{md}");
        // A `#` only opens a heading at the start of a line.
        assert!(md.contains("and a # hash"), "{md}");
    }

    #[test]
    fn plain_punctuation_is_not_escaped() {
        let mut doc = Textris::new();
        doc.h4("Kandidaat nr. 18: Holthuizen, A.H. (Adrianus)");
        doc.table(["Woonplaats"], [[text("'s-Gravenhage")]]);
        doc.paragraph("Geboren 15-02-1904.");
        let md = doc.to_markdown();
        assert!(!md.contains('\\'), "{md}");
    }

    #[test]
    fn block_markers_are_escaped_where_they_open_a_line() {
        let mut doc = Textris::new();
        doc.paragraph(text("1. one").line_break().normal("- two # three"));
        doc.bullet_list(["> quote"]);
        // Mid-line, or behind emphasis markers, they are plain text.
        doc.paragraph(bold("- bold").normal(" > mid"));
        let md = doc.to_markdown();
        assert!(md.contains("1\\. one  \n\\- two # three"), "{md}");
        assert!(md.contains("- \\> quote"), "{md}");
        assert!(md.contains("**- bold** > mid"), "{md}");
    }

    #[test]
    fn a_trailing_hash_run_in_a_heading_is_escaped() {
        let mut doc = Textris::new();
        doc.h2("Rank #");
        doc.h2("C#");
        let md = doc.to_markdown();
        assert!(md.contains("## Rank \\#\n"), "{md}");
        assert!(md.contains("## C#\n"), "{md}");
    }

    #[test]
    fn mono_run_is_verbatim_inside_a_code_span() {
        let mut doc = Textris::new();
        // Emphasis characters inside a code span must not be escaped.
        doc.paragraph(mono("a*b_c"));
        assert!(doc.to_markdown().contains("`a*b_c`"));
    }

    #[test]
    fn mono_folds_hard_breaks_to_spaces() {
        let mut doc = Textris::new();
        // A code span cannot hold a line break, so the newline becomes a space.
        doc.paragraph(mono("STO\n2026"));
        assert!(doc.to_markdown().contains("`STO 2026`"));
    }

    #[test]
    fn hard_line_break_becomes_two_trailing_spaces() {
        let mut doc = Textris::new();
        doc.paragraph(text("one").line_break().normal("two"));
        assert!(doc.to_markdown().contains("one  \ntwo"));
    }

    #[test]
    fn table_carries_a_header_and_alignment_row() {
        let mut doc = Textris::new();
        doc.table(["a", "b"], [[text("1"), text("2")]]);
        let md = doc.to_markdown();
        assert!(md.contains("| a | b |"), "{md}");
        assert!(md.contains("| --- | --- |"), "{md}");
        assert!(md.contains("| 1 | 2 |"), "{md}");
    }

    #[test]
    fn label_table_still_emits_an_empty_header() {
        let mut doc = Textris::new();
        doc.label_table([[cell("Date"), fill_in()]]);
        let md = doc.to_markdown();
        // Header row present but empty, then the fill-in underscores.
        assert!(md.contains("|  |  |\n| --- | --- |"), "{md}");
        assert!(md.contains("| Date | ________ |"), "{md}");
    }

    #[test]
    fn an_inline_fill_in_becomes_an_underscore_run() {
        let mut doc = Textris::new();
        doc.paragraph(text("My name is ").fill_in(120.0).normal("."));
        let md = doc.to_markdown();
        assert!(md.contains("My name is ________."), "{md}");
    }

    #[test]
    fn pipes_in_cells_are_escaped() {
        let mut doc = Textris::new();
        doc.table(["a"], [[text("x | y")]]);
        assert!(doc.to_markdown().contains(r"| x \| y |"));
    }

    #[test]
    fn ordered_list_is_numeric_even_when_lettered() {
        let mut doc = Textris::new();
        doc.ordered_list_with(ListMarker::LowerAlpha, ["first", "second"]);
        let md = doc.to_markdown();
        assert!(md.contains("1. first"), "{md}");
        assert!(md.contains("2. second"), "{md}");
    }

    #[test]
    fn task_list_uses_checkboxes() {
        let mut doc = Textris::new();
        doc.task_list([(true, "done"), (false, "todo")]);
        let md = doc.to_markdown();
        assert!(md.contains("- [x] done"), "{md}");
        assert!(md.contains("- [ ] todo"), "{md}");
    }

    #[test]
    fn box_becomes_a_blockquote() {
        let mut doc = Textris::new();
        doc.boxed(|b| {
            b.paragraph(bold("Note."));
            b.paragraph("Body.");
        });
        let md = doc.to_markdown();
        assert!(md.contains("> **Note.**"), "{md}");
        // A blank quoted line keeps the two paragraphs in one blockquote.
        assert!(md.contains("> **Note.**\n>\n> Body."), "{md}");
    }

    #[test]
    fn page_breaks_and_spacers_are_dropped() {
        let mut doc = Textris::new();
        doc.paragraph("before");
        doc.page_break();
        doc.spacer(20.0);
        doc.paragraph("after");
        // Nothing between the two paragraphs but a single blank line.
        assert_eq!(doc.to_markdown(), "before\n\nafter\n");
    }

    #[test]
    fn headings_are_not_numbered_and_references_repeat_the_title() {
        let mut doc = Textris::new();
        doc.h3_numbered("Vision").anchor("vision");
        doc.paragraph(text("see ").section_ref("vision"));
        let md = doc.to_markdown();
        // The heading text stays plain, with no "1." prefix...
        assert!(md.contains("### Vision"), "{md}");
        assert!(!md.contains("### 1."), "{md}");
        // ...and the reference repeats the section title in quotes.
        assert!(md.contains(r#"see "Vision""#), "{md}");
    }

    #[test]
    fn footer_is_appended_at_the_bottom() {
        let mut doc = Textris::new();
        doc.paragraph("Body.");
        doc.footer_left(muted("Revision: ").mono("3"));
        // A page counter has no pages to count in Markdown and is dropped.
        doc.footer_right(SectionContent::page_counter(|page, total| {
            text(format!("Page {page} of {total}"))
        }));
        let md = doc.to_markdown();
        assert!(md.ends_with("---\n\nRevision: `3`\n"), "{md}");
        assert!(!md.contains("Page"), "page counter should be dropped: {md}");
    }

    #[test]
    fn footer_hard_breaks_become_markdown_hard_breaks() {
        let mut doc = Textris::new();
        doc.paragraph("Body.");
        doc.footer_left(text("one").line_break().normal("two"));
        assert!(doc.to_markdown().ends_with("---\n\none  \ntwo\n"));
    }

    #[test]
    fn document_without_a_footer_has_no_trailing_rule() {
        let mut doc = Textris::new();
        doc.paragraph("Body.");
        assert_eq!(doc.to_markdown(), "Body.\n");
    }
}
