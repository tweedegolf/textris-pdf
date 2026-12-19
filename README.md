# textris-pdf

A lightweight, opinionated document renderer that builds a clean, **accessible
PDF** from Rust code, using a small imperative Rust API for content and plain
Rust code for the design. Output is a fully tagged **PDF/A-2A + PDF/UA-1** file:
archival-grade and navigable by screen readers.

It is built on [`krilla`](https://crates.io/crates/krilla) (PDF backend) and
[`harfrust`](https://crates.io/crates/harfrust) (text shaping and measurement).

The bundled example is a multi-page field guide to the mantis shrimp; see
[`tests/render_example.rs`](tests/render_example.rs) for the full document built
with the API and the generated `tests/mantis-shrimp-example.pdf` for the output.

![The three pages of the bundled mantis shrimp field guide](docs/mantis-shrimp-example.png)

## Quick start

```rust
use textris_pdf::build::{Textris, text, mono};
use textris_pdf::fonts::Fonts;

let fonts = Fonts::from_variable_files("regular.ttf", "italic.ttf", "mono.ttf")?;

let mut doc = Textris::new();
doc.h2("Marine species profile");
doc.h1("The Mantis Shrimp");
doc.paragraph("Mantis shrimp are marine crustaceans of the order Stomatopoda …");
doc.h3("1. Classification");
doc.paragraph(text("The mantis shrimp belong to the order ").bold("Stomatopoda"));
doc.table(
    ["", "common name", "max. length"],
    [[text("1"), text("Peacock mantis shrimp"), mono("18 cm")]],
);

doc.render_to_file("out.pdf", &fonts)?;
```

Regenerate the bundled sample (`tests/mantis-shrimp-example.pdf`) from the
command line:

```bash
cargo test --test render_example
```

## Live editor

[`textris-web-editor/`](textris-web-editor/) is a browser editor for the
Markdown dialect: type on the left, see the rendered PDF on the right. The
whole renderer runs client-side as WebAssembly - no server, nothing uploaded.

**[Try it live](https://tweedegolf.github.io/textris-pdf/)** (published from
`main` by [`pages.yml`](.github/workflows/pages.yml))

![The editor: highlighted dialect source on the left, the rendered PDF on the right](docs/web-editor.png)

Or run it locally:

```bash
cargo install trunk && rustup target add wasm32-unknown-unknown
cd textris-web-editor && trunk serve      # http://localhost:8080
```

Nothing about the library is browser-specific: it does no font discovery, no
threading and no I/O, so the only thing wasm needs that a native build does not
is a creation date, since `wasm32-unknown-unknown` has no clock. Supply one
with [`Textris::created_at`](src/build/mod.rs); it also makes the output
reproducible. A render of the bundled sample takes about 6 ms in the browser.

The preview scrolls to the page you are editing, using
[`Textris::source_map`](src/build/mod.rs) (source line per parsed block) joined
with [`Layout::block_pages`](src/layout/display.rs) (page per top-level block).
Both are ordinary library API, so any editor integration can use them.

## Architecture

The pipeline has decoupled stages, each in its own module and independently
testable:

```
build / (markdown -> parse) -> model -> layout -> render -> PDF
```

| Module | Responsibility |
| --- | --- |
| [`build`](src/build/) | Imperative builder API for assembling a document from Rust |
| [`model`](src/model.rs) | Layout-agnostic document types (`Block`, `Inline`, `Table`, `TaskItem`, `Chrome`) |
| [`fonts`](src/fonts/) | Load fonts; shape and measure text with `harfrust` |
| [`layout`](src/layout/) | Turn blocks into positioned pages of drawing primitives (line breaking, tables, pagination) |
| [`render`](src/render.rs) | Paint the primitives into a tagged PDF with krilla; add the running header and footer, structure tree, metadata and outline |
| [`theme`](src/theme/) | Configurable design tokens (`Theme`): font sizes, colors, spacing, table/checkbox metrics, and per-table `TableStyle`s |

[Measurement](src/layout/measure.rs) produces wrapped lines, heights and
legal starting positions for pagination and painting. The engine retains
one block or the group needed for section placement or vertical fill.
Columns that stack at a different width are measured again.
[Table layout](src/layout/table.rs) coordinates
[column sizing](src/layout/table/columns.rs),
[row splitting](src/layout/table/fragment.rs) and
[painting](src/layout/table/paint.rs). Continuation pages reuse the
measured header.

### Other design choices

- **Shaping is done with `harfrust`, not krilla.** krilla can draw glyphs but
  keeps its font metrics private, so line breaking and column sizing need their
  own measurement path. We shape with HarfBuzz's official Rust port, built on
  the same fontations font-parsing stack krilla uses, so the widths we measure
  match exactly what krilla draws.
- **Layout is separated from PDF emission** by an intermediate display list
  (pages of `Text` / `Rect` / `Stroke` elements). This keeps the layout logic
  unit-testable without a PDF backend, and lets the renderer fill in the
  `Page N of M` counter once the total page count is known.
- **Accessibility is derived, not bolted on.** Alongside the display list, layout
  produces a logical structure tree (headings, paragraphs, lists, tables) in
  reading order and a heading outline. The renderer wraps every drawn run in a
  marked-content sequence - real content linked to its structure node, page
  furniture marked as an artifact - so the output is a valid tagged PDF. See
  [Accessibility](#accessibility).

## The builder API

Documents are assembled with [`Textris`](src/build/mod.rs):

| Method | Rendered as |
| --- | --- |
| `h1(text)` … `h5(text)` / `heading(level, text)` | Headings of decreasing size (`h1` largest) |
| `paragraph(text)` | A paragraph of flowing text |
| `boxed(\|b\| …)` | A boxed callout wrapping child blocks |
| `table(headers, rows)` / `table_with(..)` | Zebra-striped data table with italic headers |
| `label_table(rows)` | A label table (left labels, no striping); empty value cells become fill-in lines |
| `bullet_list(items)` | A plain bullet list |
| `ordered_list(items)` / `ordered_list_with(marker, items)` | A numbered or lettered ordered list |
| `task_list(items)` | Task list with filled / outlined checkboxes |
| `keep_with_next()` | Keep the preceding block with the start of the next block in PDF output |
| `keep_together()` | Keep the preceding block on one page when it fits |
| `page_break()` | Start a new page after the preceding content |
| `header_left/center/right(content)` | Running header shown on every page |
| `footer_left/center/right(content)` | Running footer shown on every page |
| `title(text)` / `language(tag)` | Document title and language for the PDF metadata (see [Accessibility](#accessibility)) |

Headings stay with the start of their content. Long paragraphs, list items
and callouts can continue on another page. To keep an introduction with a
table and keep the table whole when possible, use both controls.

```rust
use textris_pdf::build::Textris;

let mut doc = Textris::new();
doc.paragraph("Observed lengths").keep_with_next();
doc.table(["Species", "Length"], [["Peacock shrimp", "18 cm"]]).keep_together();
```

The Markdown dialect accepts `{ keep-with-next = true }` and
`{ keep-together = true }` directly above the relevant blocks. For the
previous half-page section threshold, set
`theme.spacing.keep_together_max_fraction = 0.5`. See [pagination](docs/pagination.md)
for the break rules and examples.

Anywhere text is accepted you can pass a plain `&str` for a regular run, or build
mixed emphasis with the [`Text`](src/build/text.rs) builder and the `text` / `bold` /
`italic` / `mono` helpers, e.g. `text("Length: ").bold("18 cm")`.

Header and footer sections additionally accept
`SectionContent::page_counter(|page, total| …)` for a `Page N of M` counter,
filled in once the total page count is known.

To append several documents into one PDF, each with its own chrome and
numbering, see [Several documents in one PDF](#several-documents-in-one-pdf).

## Several documents in one PDF

A [`Bundle`](src/build/mod.rs) appends whole documents into a single PDF file.
Each document keeps everything it dictates itself: its theme (so page sizes
may differ), its running header and footer, its page counter, which restarts
at 1 with that document's own page count as the total, and its section
numbering, which also counts from 1 again. Only what a file has one of, the
title, language and creation date in the PDF metadata, is set on the bundle;
left unset, it falls back to the first document's.

```rust
use textris_pdf::build::{Bundle, Textris};

let mut report = Textris::new();
report.h1("Report").footer_right("Report page");   // fill as usual
let mut appendix = Textris::new();
appendix.h1("Appendix").footer_right("Appendix page");

let mut bundle = Bundle::new();
bundle.title("Report with appendix").language("en");
bundle.push(report).push(appendix);           // Textris by value or reference, or a Document
bundle.render_to_file("out.pdf", &fonts)?;
```

In the tagged output each document becomes a `Part` of the structure tree, and
the bookmark outline nests each document's headings on their own. Code that
walks the pipeline by hand (as the web editor does, for its source map) can use
[`render::render_many`](src/render.rs), which takes already laid-out documents
plus a [`PdfMetadata`](src/render.rs). `tests/bundle.rs` exercises the whole
feature and writes `tests/bundle-example.pdf` for inspection.

## Markdown, docx

Besides the PDF pipeline there are structural exports, and a Markdown *input*
path, behind cargo features:

| Feature | Adds |
| --- | --- |
| `markdown` (default) | `Textris::to_markdown` / `write_markdown_to_file`: export as GitHub-flavored Markdown |
| `markdown-parser` | `Textris::push_markdown` / `markdown::parse_markdown`: author document bodies as Markdown text |
| `docx` | `Textris::to_docx` / `write_docx_to_file`: export as a Word file |

With `markdown-parser` enabled, a whole document can come from a (templated)
Markdown dialect string: the body as dialect blocks, and document chrome
(title, language, header/footer) as an optional `+++` front-matter block at the
top. Only the theme stays in Rust.

```rust
use textris_pdf::{build::Textris, markdown::ParseOptions};

let source = "\
+++
title = \"Observation form\"
language = \"en\"
header_right = \"Field guide\"
footer_right = \"Page {page} of {total}\"
+++

# Observation form

Record **one** animal per form.
";

let options = ParseOptions {
    numbered_heading_levels: vec![3], // `###` sections get "1.", "2.", …
    ..ParseOptions::default()
};
let mut doc = Textris::new();
doc.push_markdown(source, &options)?;   // applies the front-matter chrome too
doc.render_to_file("form.pdf", &fonts)?;
```

Chrome can equally be set on the builder in Rust; front matter just lets a
self-contained file carry it. A chrome value with `{page}` / `{total}`
placeholders becomes a page counter.

The body dialect is GitHub-flavored Markdown restricted to what the document
model can express, plus attribute lines (`{ striped = false, widths = "auto 4
3" }` binding to the next block) and directives (`@pagebreak`, `@spacer(2em)`).
A `{ style = "name" }` attribute line picks a named style from the theme:
`Theme::table_styles` for a table, `Theme::block_styles` for a heading,
paragraph, list or quote. Underscore runs are fill-in lines (`___(120)`
for an explicit width) and `[#label]` references a heading's section
number. The parser is strict: unknown attributes, malformed tables and
unterminated emphasis are errors with a line number, not best-effort text.
The full dialect reference lives in the
[`markdown::parse` rustdoc](src/markdown/parse.rs).
[`tests/mantis-shrimp-example-input.md`](tests/mantis-shrimp-example-input.md)
is a complete example: it re-authors the entire bundled field guide (chrome and
body) as dialect text, and a test asserts it parses back to the very same
document the builder produces.

The free [`markdown::parse_markdown`](src/markdown/parse.rs) function returns
body blocks only and rejects front matter (it has no document to apply chrome
to); use `Textris::push_markdown` for front matter.

When templating, interpolated data must pass through the crate's escape
functions (`markdown::escape`, `mono`, `mono_cell`) so untrusted values can
never change document structure; wire them up as the template engine's
auto-escaper and filters (askama: a custom escaper for the `.md` extension;
minijinja: `set_auto_escape_callback`). The output of `escape` is inert
wherever a template puts it: in a heading, a cell, directly inside `**…**`,
and for an empty value too. Never HTML-escape a dialect template.

## Accessibility

Every document renders to a **tagged PDF** that conforms to both **PDF/A-2A**
(the accessible archival profile of PDF 1.7) and **PDF/UA-1** (the universal
accessibility standard). krilla validates against both while serializing, so a
successful render is a conformant file - a violation surfaces as a `RenderError`
rather than a silently broken document.

What that gives you, for free, from the ordinary builder calls:

- **Logical structure & reading order.** Headings (`H1`–`Hn`), paragraphs (`P`),
  lists (`L` → `LI` → `Lbl` + `LBody`) and tables (`Table` → `TR` → `TH`/`TD`,
  with header cells scoped to their column) are emitted as a structure tree in
  reading order, independent of where things land on the page.
- **Marked content everywhere.** Text is tagged content linked to its structure
  node. Checkbox cells provide `[x]` or `[ ]` as PDF replacement text. Backgrounds,
  rules, task list markers and the running header/footer are marked as
  artifacts and excluded from the reading order. A table header repeated atop
  a continuation page is tagged once and redrawn as an artifact, so assistive
  technology reads it a single time.
- **Metadata & navigation.** The document title (shown by viewers), language,
  and a creation date are written to the metadata, and a bookmark outline is
  built from the headings.

Set the title and language explicitly; both are required for full conformance
and improve the reading experience:

```rust
let mut doc = Textris::new();
doc.title("The Mantis Shrimp: A Field Guide");
doc.language("en"); // BCP 47 / RFC 3066 tag, e.g. "en", "en-GB", "nl"
```

If you leave the title unset it falls back to the first heading; the language
defaults to `"en"`.

## Fonts

textris-pdf bakes in **no typeface**; you supply your own. It works best with
**variable fonts**: a roman and a matching italic that share a weight axis, plus
a monospace face. The five logical styles are then derived by setting the `wght`
axis, so no separate bold/italic files are needed:

| Style | Face | `wght` |
| --- | --- | --- |
| `Regular` | roman VF | 400 |
| `Bold` | roman VF | 700 |
| `Italic` | italic VF | 400 |
| `BoldItalic` | italic VF | 700 |
| `Mono` | monospace | 400 |

Variation coordinates are applied both when embedding the font (krilla's
`Font::new_variable`) and before every shaping pass (`harfrust`), so measurement
and drawing always agree on the exact instance.

Use `Fonts::with_fallback` for symbols or scripts outside the primary fonts.
If no face covers a character, the PDF renderer tries `�`, `□`, then `?` in
the original face. The printed mark keeps the original character available
for text extraction. Private-use symbols retain their glyph when available
and extract as a code such as `U+E000`. A font without a suitable mark can
still cause a validation error.

Three constructors, from most to least convenient:

```rust
use textris_pdf::fonts::{Fonts, FaceSource, WEIGHT};

// From files: roman + italic + mono, styles derived via `wght`.
let fonts = Fonts::from_variable_files("roman.ttf", "italic.ttf", "mono.ttf")?;

// From bytes embedded in the binary.
static ROMAN: &[u8] = include_bytes!("fonts/roman.ttf");
static ITALIC: &[u8] = include_bytes!("fonts/italic.ttf");
static MONO: &[u8] = include_bytes!("fonts/mono.ttf");
let fonts = Fonts::from_variable(ROMAN, ITALIC, MONO).unwrap();

// Fully general: pin every style to an arbitrary instance of any
// (variable or static) font.
let fonts = Fonts::from_faces(
    FaceSource::new(ROMAN).with_variation(WEIGHT, 350.0),
    FaceSource::new(ROMAN).with_variation(WEIGHT, 620.0),
    FaceSource::new(ITALIC).with_variation(WEIGHT, 350.0),
    FaceSource::new(ITALIC).with_variation(WEIGHT, 620.0),
    FaceSource::new(MONO),
).unwrap();
```

A `FaceSource` with no `.with_variation(...)` calls simply uses the font's
default instance, so static fonts work too.

Font bytes are `&'static [u8]`, so each face is parsed exactly once and reused
for the process lifetime, which keeps shaping fast. Embed them with
`include_bytes!` as above, or load them at runtime through
`FaceSource::from_owned` / `Fonts::from_variable_files`, which leak the bytes
once. Either way: construct `Fonts` once per process, not per document.

The bundled example and tests use [Newsreader](https://github.com/productiontype/Newsreader)
(roman + italic) and [Fira Code](https://github.com/tonsky/FiraCode),
both under the [SIL Open Font License 1.1](https://openfontlicense.org), which
permits bundling and redistribution within this software. Their license texts
ship alongside the fonts in [`tests/fonts`](tests/fonts).

## Testing

```bash
cargo test                       # unit + integration tests
cargo test --test render_example # just the end-to-end render test
```

The integration test builds the sample end-to-end, checks it is a valid,
non-trivial PDF, and writes it to `tests/mantis-shrimp-example.pdf` for inspection.

## Theming

The look is driven by a [`Theme`](src/theme/mod.rs) of design tokens. `Theme::default()`
reproduces the default design; override individual fields to re-skin, then hand
it to the builder with `Textris::with_theme`:

```rust
use textris_pdf::build::Textris;
use textris_pdf::theme::Theme;
use krilla::color::rgb;

let mut theme = Theme::default();
theme.palette.highlight = rgb::Color::new(0xEE, 0xF4, 0xFF); // bluer table stripes
theme.spacing.line_height = 1.5;                             // looser leading

let mut doc = Textris::with_theme(theme);
```

Tables are styled per-table. A [`TableStyle`](src/theme/style.rs) bundles the choices
for one table (header row, italics, striping, column sizing, horizontal and
vertical alignment, flush
label column, fill-in blanks). Define your styles up front and reference one when
adding a table; `TableStyle::data()` and `TableStyle::label()` are the built-in
presets:

```rust
use textris_pdf::build::{Textris, text};
use textris_pdf::theme::{Align, TableStyle, VerticalAlign};

// A data table without zebra striping.
let plain = TableStyle { striped: false, ..TableStyle::data() };

// Columns are left-aligned by default; the nth `align` entry aligns the nth
// column (header included), e.g. right-aligned amounts in the second column.
let amounts = TableStyle {
    align: vec![Align::Left, Align::Right],
    ..TableStyle::data()
};

// Cell content sits at the top of its row by default; `valign` centers it (or
// pushes it to the bottom) in rows taller than their content.
let centered = TableStyle { valign: VerticalAlign::Middle, ..TableStyle::data() };

let mut doc = Textris::new();
doc.table_styled(&plain, ["a", "b"], [[text("1"), text("2")]]); // referenced style
doc.table(["a", "b"], [[text("1"), text("2")]]);                // built-in data
doc.label_table([["Observer", "Value"]]);                       // built-in label
```

### Styling Markdown forms

Ordinary headings, task lists, blockquotes and pipe tables can carry the
content of a form. Give all tables the same PDF treatment with
`theme.table.format`. A specific `TableStyle::format` replaces that default
for one table. Column alignment in the Markdown still applies unless a
`CellStyle` overrides it.

```rust
use textris_pdf::{
    build::Textris,
    markdown::ParseOptions,
    theme::{Rule, TableFormat, Theme},
};

let source = "# Inspection

| Location | Checked |
| --- | :---: |
| Entrance | [x] |
| Exit | [ ] |

---

## Comments

Record any **outstanding** issues.
";

let mut theme = Theme::default();
let mut grid = TableFormat::default();
grid.header.bold = true;
grid.header.italic = Some(false);
grid.header.borders.bottom = Some(Rule::solid(1.0, theme.palette.text));
grid.body.min_height = Some(22.0);
theme.table.format = Some(Box::new(grid));
theme.page.chrome_line_height = Some(12.0);
theme.spacing.prose_width = 0.8;

let mut form = Textris::with_theme(theme);
form.header_left("Site inspection\nField team");
form.push_markdown(source, &ParseOptions {
    thematic_page_breaks: true,
    ..Default::default()
})?;
form.render_to_file("inspection.pdf", &fonts)?;
```

- A standalone `---` between blocks becomes a page break when enabled.
  The default parser still rejects thematic breaks. A cell containing only
  `[ ]`, `[x]` or `[X]` draws a checkbox. Escape the opening bracket for literal text.
- `Theme::headings` controls weight, width and a left rule per level.
  `trim_leading` measures from the first line's cap top to the last baseline.
  Set the block gaps to leave room for descenders.
- `TableFormat` separates header and body settings. Its `cells` vectors apply
  by column, starting at index zero. With `fixed_layout`, a long word wraps
  without widening a fractional column at the expense of a fixed field.
- `chrome_line_height` enables explicit newlines in running headers and footers
  (`<br>` in front matter). Headers grow down and footers grow up. Reserve
  enough room using the page margins and offsets.

For layouts that depend on the document structure, use `Textris::build()`
and style the resulting `Document::blocks` before calling `layout::layout`
and `render::render`. Rust can group existing blocks into equal-width
`Block::Columns`, insert a `Block::Rule`, use `Block::Display` for a subtitle,
or put `Block::VerticalFill` before a bottom-aligned total. Columns that
exceed one page stack at full width. Markdown and DOCX exports preserve
the column content in reading order and omit print-only rules and fill.

### Named styles and fixed sheets

Register a `TableStyle` in `theme.table_styles` or a `BlockStyle` in
`theme.block_styles`. Put the name immediately above the block in Markdown.

```markdown
{ style = question, numbered, label = inspection }
# What did you find?

{ style = observations }
| Location | Count |
| --- | ---: |
| Entrance | 12 |
```

- A styled heading keeps its level, label and source position. Use
  `BlockStyle::numbering` for custom prefixes or a counter restart.
  `SectionContent::RunningTitle` follows the first H1 on the page and
  accepts a shorter title via `BlockStyle::running_title`.
- A named fixed table with custom column widths checks the header and
  column count. Use `RowFormat::height` for an exact height including
  padding. Use `CellStyle::max_lines` only where a visible ellipsis is
  acceptable. The full value stays in the PDF's accessible text.
- `CellStyle::subdivisions` divides blank cells into digit boxes.
  `Cell::Digits` sets a single field explicitly. For a second header tier,
  wrap a table with `GroupedTable::new` and supply the column ranges.
- Set `CellStyle::font_feature` to `Some(*b"tnum")` for tabular figures
  in numeric columns. Set `fractions` to typeset values such as `17⁄20`
  with a raised numerator and lowered denominator.
- Build a fixed page with `Block::Sheet { body, bottom }`. The two regions
  move together, with the bottom region aligned to the lower margin.
  PDF rendering returns `RenderError::InvalidForm` if a fixed row overflows
  or a sheet cannot fit. Inspect layout warnings for positions.

A template can reserve a place for Rust-built blocks with a standalone
`@slot(name)`. See [assembling a form](docs/markdown-parser.md#assembling-a-form)
for the single-use insertion API.

## Limits and diagnostics

`Textris::render`, `Bundle::render` and `Textris::to_docx` use the default
[limits](src/limits.rs) and return bytes. To inspect adjustments or choose
limits for a particular export, use the corresponding `_with_limits` method.

```rust
use textris_pdf::{Limits, Warning};

let limits = Limits { max_pages: 200, ..Limits::default() };
let output = doc.render_with_limits(&fonts, &limits)?;
if output.warnings.contains(&Warning::GlyphSubstituted) {
    eprintln!("Some characters needed a replacement glyph.");
}
std::fs::write("out.pdf", output.bytes)?;
```

Each warning appears once per output. The live editor shows warnings below
the source and keeps the preview available. PDF warnings cover glyph substitution,
private-use mappings, removed characters, constrained widths and writing
space, stacked columns and headers that could not repeat. A row minimum
above `max_spacer_pages` (100 by default) falls back to one page of writing
space. Setting it to zero disables optional row minima. Text still flows
across pages. Word export caps inline fields at `max_fill_chars` (4,096
underscores) and all generated inline underscores at `max_text_bytes`.
It preserves eight levels of box styling and keeps deeper content in
reading order. Both adjustments produce warnings.

Hard limits stop the operation without returning a partial document.
PDF builders return `RenderError::Limit`. DOCX returns an `io::Error`
containing the `LimitError`. The defaults allow 8 MiB of static text,
32 nested boxes or columns (configurable up to 64), 500,000 model items
and up to 500,000 block measurements. Ragged tables count every cell in
the rectangular grid. PDF generation also allows 10,000 pages and
1,000,000 drawing elements. A bundle shares these budgets across its parts.
These counts bound specific operations. They do not cap total memory or
the work performed by caller-provided page counter functions.

`ParseOptions::limits` applies source byte and blockquote depth limits to
each Markdown parse. Set it separately when customizing both parsing and
export. For manual pipelines, use `layout::layout_with_limits` and
`render::render_with_diagnostics`. The infallible `layout::layout` is for
trusted models and skips the hard limits.

## Extending

- **Re-skin the output:** build a [`Theme`](src/theme/mod.rs) and pass it to
  `Textris::with_theme`; no layout code needs to change.
- **Support a new construct:** add a `Block`/`Inline` variant in
  [`model.rs`](src/model.rs), expose a builder method for it in
  [`build`](src/build/), and lay it out in [`layout`](src/layout/).
- **Change the PDF backend details:** everything krilla-specific lives in
  [`render.rs`](src/render.rs).
