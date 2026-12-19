//! Paint a laid-out document into a tagged, accessible PDF using krilla.
//!
//! This module is the only place that talks to krilla. It walks the display
//! list produced by the [`crate::layout`] engine and, for every page, also
//! draws the running header and footer (which depend on the total page count
//! and therefore cannot be produced during layout).
//!
//! [`render`] paints one document; [`render_many`] appends several laid-out
//! documents into a single PDF, each keeping its own theme, chrome and page
//! numbering (see [`crate::build::Bundle`] for the builder-level API).
//!
//! ## Accessibility
//!
//! The output conforms to **PDF/A-2A** (the accessible archival profile of PDF
//! 1.7) *and* **PDF/UA-1** (the universal-accessibility standard). To satisfy
//! these, the renderer produces a fully tagged PDF:
//!
//! * Every drawn piece of content is wrapped in a marked-content sequence.
//!   Real content (text) is linked to a node of the logical structure tree the
//!   layout engine built ([`crate::layout::StructNode`]); page furniture and
//!   decoration (header/footer, backgrounds, rules, task markers) is marked as an
//!   *artifact* and kept out of the structure tree.
//! * The structure tree - headings, paragraphs, lists (label + body), tables
//!   (rows and header/data cells) - is emitted in reading order.
//! * Document metadata carries a title, language and creation date; a bookmark
//!   outline is built from the headings.
//!
//! krilla validates the document while serializing; content that cannot conform
//! (for example a missing required attribute) surfaces as a [`RenderError`].

use std::{borrow::Cow, collections::BTreeSet, fmt, num::NonZeroU16};

use krilla::{
    Document as KrillaDocument, SerializeSettings,
    color::rgb,
    configure::{Accessibility, Archival, ConfigurationBuilder},
    destination::XyzDestination,
    error::KrillaError,
    geom::{PathBuilder, Point, Rect},
    metadata::{DateTime, Metadata},
    num::NormalizedF32,
    outline::{Outline, OutlineNode},
    page::PageSettings,
    paint::{Fill, Stroke},
    surface::Surface,
    tagging::{
        Artifact, ArtifactType, ContentTag, Identifier, Node, SpanTag, Tag, TagGroup, TagKind,
        TagTree,
    },
    text::KrillaGlyph,
};

use crate::{
    LimitError, Output, Warning,
    fonts::{Fonts, Shaper, Style},
    layout::{
        Element, Layout, OutlineEntry, StructNode, StructTag, Tagging, TextElement, collapses,
        invalid_pdf_char,
    },
    model::{Chrome, Document, Inline},
    theme::Theme,
};

/// An error produced while rendering the PDF.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderError {
    /// A configured budget was exhausted before a complete PDF was available.
    Limit(LimitError),
    /// A fixed sheet or row cannot be printed at its requested dimensions.
    InvalidForm(Warning),
    /// The theme's page width or height is not a positive, finite size.
    InvalidPageSize { width: f32, height: f32 },
    /// krilla failed to serialize the document, most commonly a validation
    /// failure against the PDF/A-2A or PDF/UA-1 profile.
    Serialize(KrillaError),
    /// [`render_many`] was given no documents; a PDF needs at least one page.
    NoDocuments,
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidForm(issue) => issue.fmt(f),
            Self::Limit(error) => error.fmt(f),
            Self::InvalidPageSize { width, height } => {
                write!(f, "invalid page size: {width} x {height} pt")
            }
            Self::Serialize(error) => write!(f, "failed to serialize PDF: {error}"),
            Self::NoDocuments => write!(f, "no documents to render"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<LimitError> for RenderError {
    fn from(error: LimitError) -> Self {
        Self::Limit(error)
    }
}

/// The document-level metadata written to the PDF: the title and language
/// (both required by PDF/UA) and the creation date (required by PDF/A).
///
/// Every field is optional and falls back the same way as the fields of
/// [`Document`] it mirrors: the title to the first heading in the output, the
/// language to `"en"`, the date to the system clock. [`render`] takes them
/// from the document itself (see [`From<&Document>`](#impl-From<%26Document>-for-PdfMetadata));
/// [`render_many`] takes them explicitly, because a PDF that appends several
/// documents has exactly one title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfMetadata {
    /// See [`Document::title`].
    pub title: Option<String>,
    /// See [`Document::language`].
    pub language: Option<String>,
    /// See [`Document::created`].
    pub created: Option<i64>,
}

impl PdfMetadata {
    /// Fill every unset field from `fallback`.
    pub fn or(self, fallback: &Self) -> Self {
        Self {
            title: self.title.or_else(|| fallback.title.clone()),
            language: self.language.or_else(|| fallback.language.clone()),
            created: self.created.or(fallback.created),
        }
    }
}

impl From<&Document> for PdfMetadata {
    fn from(document: &Document) -> Self {
        Self {
            title: document.title.clone(),
            language: document.language.clone(),
            created: document.created,
        }
    }
}

/// One laid-out document to paint, for [`render_many`].
///
/// `layout` must be the result of [`layout`](crate::layout::layout) for this
/// same `document` (and the same fonts the renderer is given): the structure
/// tree indexes into node ids allocated during layout, and a mismatched pair
/// panics.
#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    pub layout: &'a Layout,
    pub document: &'a Document,
}

/// Render a laid-out document plus its chrome into tagged PDF/A-2A + PDF/UA-1
/// bytes.
///
/// `layout` must be the result of [`layout`](crate::layout::layout) for this
/// same `document` (and the same `fonts`): the structure tree indexes into
/// node ids allocated during layout, and a mismatched pair panics.
pub fn render(layout: &Layout, document: &Document, fonts: &Fonts) -> Result<Vec<u8>, RenderError> {
    Ok(render_with_diagnostics(layout, document, fonts)?.bytes)
}

/// Paint an existing layout and report both layout and PDF adjustments.
pub fn render_with_diagnostics(
    layout: &Layout,
    document: &Document,
    fonts: &Fonts,
) -> Result<Output, RenderError> {
    render_many_with_diagnostics(
        &[Part { layout, document }],
        &PdfMetadata::from(document),
        fonts,
    )
}

/// Render several laid-out documents, appended in order, into one tagged
/// PDF/A-2A + PDF/UA-1 file.
///
/// Every document keeps what it dictates itself: its pages are painted with
/// its own [`Theme`] (so page sizes may differ), its running header and footer
/// appear on its pages only, and a page counter in its chrome counts *its*
/// pages - restarting at 1 and with a total equal to that document's page
/// count, exactly as if it had been rendered on its own. Section numbering is
/// resolved per document before layout, so it restarts as well.
///
/// What the file has only one of is provided by `metadata`: the title,
/// language and creation date (each falling back as described on
/// [`PdfMetadata`]). In the structure tree each document becomes a `Part`
/// under the implicit document root, and the bookmark outline nests each
/// document's headings on their own, so a document that opens with a
/// subheading is not filed under the previous document's title. Rendering a
/// single part is exactly [`render`]: no `Part` wrapper is added.
///
/// Returns [`RenderError::NoDocuments`] for an empty `parts`.
pub fn render_many(
    parts: &[Part<'_>],
    metadata: &PdfMetadata,
    fonts: &Fonts,
) -> Result<Vec<u8>, RenderError> {
    Ok(render_many_with_diagnostics(parts, metadata, fonts)?.bytes)
}

/// As [`render_many`], collecting warnings across all parts.
pub fn render_many_with_diagnostics(
    parts: &[Part<'_>],
    metadata: &PdfMetadata,
    fonts: &Fonts,
) -> Result<Output, RenderError> {
    let mut warnings = BTreeSet::new();
    if parts.is_empty() {
        return Err(RenderError::NoDocuments);
    }
    // Check every part before serializing any of them.
    for part in parts {
        if let Some(issue) = part.layout.warnings.iter().find(|w| {
            matches!(
                w,
                Warning::InvalidSheet { .. } | Warning::RowOverflow { .. }
            )
        }) {
            return Err(RenderError::InvalidForm(*issue));
        }
    }
    let configuration = ConfigurationBuilder::new()
        .with_archival_validator(Archival::A2_A)
        .with_accessibility_validator(Accessibility::UA1)
        .finish()
        .expect("PDF/A-2A + PDF/UA-1 is a valid configuration");
    let mut pdf = KrillaDocument::new_with(SerializeSettings {
        configuration,
        ..Default::default()
    });

    // Marked-content identifiers collected per structure-tree leaf, indexed by
    // part and then by node id (each part's layout has its own id space).
    // Filled as content is drawn, then woven into the tag tree below.
    let mut idents: Vec<Vec<Vec<Identifier>>> = parts
        .iter()
        .map(|part| vec![Vec::new(); part.layout.nodes])
        .collect();
    // The 0-based index of each part's first page in the combined file, for
    // the outline destinations.
    let mut first_pages = Vec::with_capacity(parts.len());
    let mut pages_so_far = 0;

    for (part, idents) in parts.iter().zip(&mut idents) {
        let Part { layout, document } = *part;
        first_pages.push(pages_so_far);
        pages_so_far += layout.pages.len();

        let total = layout.pages.len();
        let theme = &document.theme;
        // Chrome is shaped here, in the document’s language like its body.
        warnings.extend(layout.warnings.iter().copied());
        let mut painter = Painter {
            fonts: Shaper::new(fonts, document.language.as_deref()),
            warnings: &mut warnings,
        };
        let header_baseline = theme.page.content_top() - theme.page.header_offset;
        let footer_baseline = theme.page.content_bottom() + theme.page.footer_offset;

        let titles = layout.running_titles();
        for (index, page) in layout.pages.iter().enumerate() {
            let settings = PageSettings::from_wh(theme.page.width, theme.page.height).ok_or(
                RenderError::InvalidPageSize {
                    width: theme.page.width,
                    height: theme.page.height,
                },
            )?;
            let mut krilla_page = pdf.start_page_with(settings);
            let mut surface = krilla_page.surface();

            let page_number = index + 1;
            draw_chrome(
                &mut surface,
                &mut painter,
                theme,
                &document.header,
                titles[index],
                header_baseline,
                page_number,
                total,
                ArtifactType::Header,
            );
            for element in &page.elements {
                draw_element(&mut surface, &mut painter, element, idents);
            }
            draw_chrome(
                &mut surface,
                &mut painter,
                theme,
                &document.footer,
                titles[index],
                footer_baseline,
                page_number,
                total,
                ArtifactType::Footer,
            );

            surface.finish();
            krilla_page.finish();
        }
    }

    // Logical structure tree, in reading order. krilla wraps these top-level
    // nodes in an implicit Document root. A single document's nodes sit
    // directly under it; appended documents each get a Part of their own.
    let mut tree = TagTree::new();
    for (part, idents) in parts.iter().zip(&idents) {
        let nodes = part
            .layout
            .structure
            .iter()
            .map(|node| build_node(node, idents));
        if parts.len() == 1 {
            tree.children.extend(nodes);
        } else {
            tree.push(Node::Group(TagGroup::with_children(
                Tag::Part,
                nodes.collect(),
            )));
        }
    }
    pdf.set_tag_tree(tree);

    // Metadata: a title and language are required by PDF/UA, a creation date by
    // PDF/A. Fall back to the first heading for the title and to English for the
    // language when left unset.
    let title = metadata
        .title
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            parts
                .iter()
                .flat_map(|part| &part.layout.outline)
                .map(|e| e.title.clone())
                .find(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "Untitled document".to_string());
    let language = metadata
        .language
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    pdf.set_metadata(
        Metadata::new()
            .title(title.clone())
            .language(language)
            .creation_date(creation_date(metadata.created)),
    );

    // A bookmark outline (required by PDF/UA), nested by heading level within
    // each document.
    let outlines: Vec<(usize, &[OutlineEntry])> = parts
        .iter()
        .zip(first_pages)
        .map(|(part, first_page)| (first_page, part.layout.outline.as_slice()))
        .collect();
    pdf.set_outline(build_outline(&outlines, &title));

    let bytes = pdf.finish().map_err(RenderError::Serialize)?;
    Ok(Output { bytes, warnings })
}

struct Painter<'a> {
    fonts: Shaper<'a>,
    warnings: &'a mut BTreeSet<Warning>,
}

/// Draw one display-list element, wrapped in the marked-content sequence its
/// tagging calls for: real text is linked to its structure node (its identifier
/// recorded in `idents`), everything else is an artifact excluded from the
/// structure tree.
fn draw_element(
    surface: &mut Surface,
    painter: &mut Painter,
    element: &Element,
    idents: &mut [Vec<Identifier>],
) {
    match element {
        Element::Text(text) => match text.tag {
            Tagging::Content(node) => {
                let id = surface.start_tagged(ContentTag::Span(
                    SpanTag::empty().with_actual_text(text.actual_text.as_deref()),
                ));
                draw_text(surface, painter, text);
                surface.end_tagged();
                idents[node].push(id);
            }
            Tagging::Artifact => {
                surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
                    ArtifactType::Other,
                )));
                draw_text(surface, painter, text);
                surface.end_tagged();
            }
        },
        Element::Rect { x, y, w, h, fill } => {
            surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
                ArtifactType::Layout,
            )));
            draw_rect(surface, *x, *y, *w, *h, *fill);
            surface.end_tagged();
        }
        Element::Stroke {
            points,
            width,
            color,
            closed,
            dotted,
            actual_text,
        } => {
            if let Some((node, label)) = actual_text {
                let id = surface.start_tagged(ContentTag::Span(
                    SpanTag::empty().with_actual_text(Some(label)),
                ));
                idents[*node].push(id);
            } else {
                surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
                    ArtifactType::Layout,
                )));
            }
            draw_stroke(surface, points, *width, *color, *closed, *dotted);
            surface.end_tagged();
        }
    }
}

/// PDF/A forbids glyph zero (.notdef). After exhausting font fallbacks,
/// substitute a visible marker in the same face. Keep the original text
/// ranges for extraction and advances for layout, leaving cached glyphs intact.
fn printable_glyphs<'a>(
    fonts: &Shaper,
    style: Style,
    glyphs: &'a [KrillaGlyph],
) -> Cow<'a, [KrillaGlyph]> {
    let missing = |g: &KrillaGlyph| g.glyph_id.to_u32() == 0;
    if !glyphs.iter().any(missing) {
        return Cow::Borrowed(glyphs);
    }
    let marker = ["�", "□", "?"].into_iter().find_map(|s| {
        let shaped = fonts.shape(style, s);
        match &*shaped.glyphs {
            [g] if !missing(g) => Some(g.glyph_id),
            _ => None,
        }
    });
    let Some(marker) = marker else {
        return Cow::Borrowed(glyphs);
    };
    let mut printable = glyphs.to_vec();
    for glyph in &mut printable {
        if missing(glyph) {
            glyph.glyph_id = marker;
        }
    }
    Cow::Owned(printable)
}

/// PDF/A cannot map a glyph to a private-use code point. Keep the
/// supplied font's symbol, but make its code (e.g. U+E000) extractable.
/// All glyphs in a cluster must still refer to the same range.
fn draw_run(
    surface: &mut Surface,
    painter: &mut Painter,
    style: Style,
    start: Point,
    size: f32,
    text: &str,
    glyphs: &[KrillaGlyph],
) {
    let mut glyphs = printable_glyphs(&painter.fonts, style, glyphs);
    if matches!(glyphs, Cow::Owned(_)) {
        painter.warnings.insert(Warning::GlyphSubstituted);
    }
    let private =
        |c: char| matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    let mut mapped = String::new();
    let mut text = text;
    if text.chars().any(private) {
        painter.warnings.insert(Warning::PrivateUseMapping);
        for cluster in glyphs
            .to_mut()
            .chunk_by_mut(|a, b| a.text_range == b.text_range)
        {
            let from = mapped.len();
            for c in text[cluster[0].text_range.clone()].chars() {
                if private(c) {
                    mapped.push_str(&format!("U+{:04X}", c as u32));
                } else {
                    mapped.push(c);
                }
            }
            for glyph in cluster {
                glyph.text_range = from..mapped.len();
            }
        }
        text = &mapped;
    }
    surface.draw_glyphs(
        start,
        &glyphs,
        painter.fonts.krilla_font(style),
        text,
        size,
        false,
    );
}

/// Draw a run of already-shaped glyphs (no tagging; the caller wraps it).
fn draw_text(surface: &mut Surface, painter: &mut Painter, text: &TextElement) {
    surface.set_stroke(None);
    surface.set_fill(Some(solid_fill(text.color)));
    draw_run(
        surface,
        painter,
        text.style,
        Point::from_xy(text.x, text.baseline),
        text.size,
        &text.text,
        &text.glyphs,
    );
}

fn draw_rect(surface: &mut Surface, x: f32, y: f32, w: f32, h: f32, fill: rgb::Color) {
    let mut builder = PathBuilder::new();
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        builder.push_rect(rect);
    }
    if let Some(path) = builder.finish() {
        surface.set_stroke(None);
        surface.set_fill(Some(solid_fill(fill)));
        surface.draw_path(&path);
    }
}

fn draw_stroke(
    surface: &mut Surface,
    points: &[(f32, f32)],
    width: f32,
    color: rgb::Color,
    closed: bool,
    dotted: bool,
) {
    if points.len() < 2 {
        return;
    }
    let mut builder = PathBuilder::new();
    builder.move_to(points[0].0, points[0].1);
    for point in &points[1..] {
        builder.line_to(point.0, point.1);
    }
    if closed {
        builder.close();
    }
    if let Some(path) = builder.finish() {
        surface.set_fill(None);
        let mut stroke = solid_stroke(color, width);
        if dotted {
            stroke.dash = Some(krilla::paint::StrokeDash {
                array: vec![width, width * 2.0],
                offset: 0.0,
            });
        }
        surface.set_stroke(Some(stroke));
        surface.draw_path(&path);
    }
}

/// Draw one row of page chrome (the running header or footer): its left section
/// starts at the content edge, its center section is centered in the content
/// width, and its right section ends at the right content edge. The whole row
/// is a pagination artifact, kept out of the logical structure tree.
#[allow(clippy::too_many_arguments)]
fn draw_chrome(
    surface: &mut Surface,
    painter: &mut Painter,
    theme: &Theme,
    chrome: &Chrome,
    title: &str,
    baseline: f32,
    page: usize,
    total: usize,
    artifact: ArtifactType,
) {
    let footer = matches!(artifact, ArtifactType::Footer);
    let geometry = &theme.page;
    for (slot, content) in [&chrome.left, &chrome.center, &chrome.right]
        .into_iter()
        .enumerate()
    {
        let Some(content) = content else { continue };
        let size = if footer && slot == 2 {
            geometry.footer_right_size
        } else {
            None
        }
        .unwrap_or(theme.font_size.chrome);
        let mut spans = match content {
            crate::model::SectionContent::RunningTitle => vec![Inline::new(title)],
            _ => content.resolve(page, total),
        };
        for span in &mut spans {
            if let Some(width) = &mut span.fill_in {
                let allowed = width.max(0.).min(geometry.content_width().max(0.));
                if *width != allowed {
                    painter.warnings.insert(Warning::FillInConstrained);
                    *width = allowed;
                }
            }
        }
        if spans.iter().any(|span| {
            span.text
                .chars()
                .any(|c| invalid_pdf_char(c) || (c.is_control() && !collapses(c)))
        }) {
            painter.warnings.insert(Warning::InvalidCharacterRemoved);
        }
        let lines = if geometry.chrome_line_height.is_some() {
            chrome_lines(spans)
        } else {
            vec![spans]
        };
        let advance = |line: &Vec<Inline>| {
            if line.is_empty() {
                geometry.chrome_blank_height
            } else {
                None
            }
            .or(geometry.chrome_line_height)
            .unwrap_or(0.0)
        };
        let mut y = if footer {
            baseline - lines.iter().take(lines.len() - 1).map(advance).sum::<f32>()
        } else {
            baseline
        };
        for line in lines {
            let x = match slot {
                0 => geometry.content_left(),
                1 => {
                    geometry.content_left()
                        + (geometry.content_width() - spans_width(&line, &painter.fonts, size))
                            / 2.0
                }
                _ => geometry.content_right() - spans_width(&line, &painter.fonts, size),
            };
            draw_spans(surface, painter, theme, &line, x, y, size, artifact);
            y += advance(&line);
        }
    }
}

fn chrome_lines(spans: Vec<Inline>) -> Vec<Vec<Inline>> {
    let mut lines = vec![vec![]];
    for mut span in spans {
        let text = std::mem::take(&mut span.text);
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                lines.push(vec![]);
            }
            if !part.is_empty() || span.fill_in.is_some() {
                lines.last_mut().unwrap().push(Inline {
                    text: part.into(),
                    ..span.clone()
                });
            }
        }
    }
    lines
}

/// Within each line of chrome, fold the whitespace that separates words in body
/// text (including the hard breaks it honors there) to a space and drop other
/// control characters, which have no glyph and would fail shaping.
/// Typographic spaces keep their own width, as in body text.
fn chrome_text(text: &str) -> String {
    text.chars()
        .filter_map(|c| {
            if collapses(c) {
                Some(' ')
            } else if c.is_control() || invalid_pdf_char(c) {
                None
            } else {
                Some(c)
            }
        })
        .collect()
}

/// The rendered width of a sequence of styled runs, for alignment purposes.
/// Mirrors how [`draw_spans`] advances, including fill-in blanks.
fn spans_width(spans: &[Inline], fonts: &Shaper, size: f32) -> f32 {
    spans
        .iter()
        .map(|sp| match sp.fill_in {
            Some(width) => width,
            None => {
                let text = chrome_text(&sp.text);
                fonts
                    .split(sp.resolve_style(false, false), &text)
                    .into_iter()
                    .map(|(face, piece)| fonts.measure(face, &text[piece], size))
                    .sum()
            }
        })
        .sum()
}

/// Draw a sequence of styled runs left-to-right starting at `x`, each run its
/// own artifact marked-content sequence. A fill-in run draws its blank line
/// along the baseline, as in body text.
#[allow(clippy::too_many_arguments)]
fn draw_spans(
    surface: &mut Surface,
    painter: &mut Painter,
    theme: &Theme,
    spans: &[Inline],
    mut x: f32,
    baseline: f32,
    size: f32,
    artifact: ArtifactType,
) {
    let text_color = theme.palette.text;
    for span in spans {
        let style = span.resolve_style(false, false);
        let color = span
            .color
            .map(|c| c.resolve(&theme.palette))
            .unwrap_or(text_color);
        surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(artifact)));
        if let Some(width) = span.fill_in {
            draw_stroke(
                surface,
                &[(x, baseline), (x + width, baseline)],
                0.7,
                color,
                false,
                false,
            );
            x += width;
        } else {
            let text = chrome_text(&span.text);
            surface.set_stroke(None);
            surface.set_fill(Some(solid_fill(color)));
            // One piece per face: a fallback draws what the style's face lacks.
            for (face, piece) in painter.fonts.split(style, &text) {
                let text = &text[piece];
                let shaped = painter.fonts.shape(face, text);
                draw_run(
                    surface,
                    painter,
                    face,
                    Point::from_xy(x, baseline),
                    size,
                    text,
                    &shaped.glyphs,
                );
                x += shaped.width(size);
            }
        }
        surface.end_tagged();
    }
}

/// Recursively turn a layout structure node into a krilla tag-tree node. A leaf
/// becomes a tag group whose children are the marked-content identifiers drawn
/// for it; a group recurses over its structural children.
fn build_node(node: &StructNode, idents: &[Vec<Identifier>]) -> Node {
    match node {
        StructNode::Leaf { tag, id } => {
            let children: Vec<Node> = idents[*id].iter().copied().map(Node::Leaf).collect();
            Node::Group(TagGroup::with_children(to_tag_kind(tag), children))
        }
        StructNode::Group { tag, children } => {
            let kids: Vec<Node> = children.iter().map(|c| build_node(c, idents)).collect();
            Node::Group(TagGroup::with_children(to_tag_kind(tag), kids))
        }
    }
}

/// Map a layout structure role to a concrete krilla structure tag.
fn to_tag_kind(tag: &StructTag) -> TagKind {
    match tag {
        StructTag::Heading { level, title } => {
            let level = NonZeroU16::new((*level).max(1) as u16).expect("level is at least 1");
            Tag::Hn(level, Some(title.clone())).into()
        }
        StructTag::Paragraph => Tag::P.into(),
        StructTag::List(numbering) => Tag::L(*numbering).into(),
        StructTag::ListItem => Tag::LI.into(),
        StructTag::Label => Tag::Lbl.into(),
        StructTag::Body => Tag::LBody.into(),
        StructTag::Div => Tag::Div.into(),
        StructTag::Table => Tag::Table.into(),
        StructTag::TableRow => Tag::TR.into(),
        StructTag::TableHeaderCell(scope) => Tag::TH(*scope).into(),
        StructTag::SpanningHeader { rows, columns } => {
            Tag::TH(krilla::tagging::TableHeaderScope::Column)
                .with_row_span(std::num::NonZeroU32::new(*rows))
                .with_col_span(std::num::NonZeroU32::new(*columns))
                .into()
        }
        StructTag::TableCell => Tag::TD.into(),
    }
}

/// Build the bookmark outline from the headings of each document, given as
/// `(first page, entries)`: the 0-based index of the document's first page in
/// the combined file, and its headings in document order (page indices
/// relative to the document). Within a document each entry nests under the
/// most recent shallower one; levels need not be contiguous. Nesting restarts
/// at every document, so its headings never file under the previous
/// document's. A destination points at the heading's top on its page.
fn build_outline(documents: &[(usize, &[OutlineEntry])], fallback_title: &str) -> Outline {
    let mut outline = Outline::new();

    // PDF/UA requires an outline; if no document has a heading, point a single
    // entry at the start of the file so one always exists.
    if documents.iter().all(|(_, entries)| entries.is_empty()) {
        outline.push_child(OutlineNode::new(
            fallback_title.to_string(),
            XyzDestination::new(0, Point::from_xy(0.0, 0.0)),
        ));
        return outline;
    }

    for &(first_page, entries) in documents {
        // A stack of open ancestors (by level). A new entry closes every open
        // node at its level or deeper, attaching each to its parent, then
        // becomes the new deepest open node.
        let mut stack: Vec<(u8, OutlineNode)> = Vec::new();
        for entry in entries {
            let node = OutlineNode::new(
                entry.title.clone(),
                XyzDestination::new(first_page + entry.page_index, Point::from_xy(0.0, entry.y)),
            );
            while stack.last().is_some_and(|(level, _)| *level >= entry.level) {
                let (_, done) = stack.pop().expect("checked non-empty");
                attach_outline(&mut stack, &mut outline, done);
            }
            stack.push((entry.level, node));
        }
        while let Some((_, done)) = stack.pop() {
            attach_outline(&mut stack, &mut outline, done);
        }
    }
    outline
}

/// Attach a completed outline node to its parent: the innermost still-open
/// ancestor, or the outline root when there is none.
fn attach_outline(stack: &mut [(u8, OutlineNode)], outline: &mut Outline, node: OutlineNode) {
    match stack.last_mut() {
        Some((_, parent)) => parent.push_child(node),
        None => outline.push_child(node),
    }
}

/// The document's creation date as a krilla [`DateTime`] (required by PDF/A):
/// [`Document::created`] when set, otherwise the current UTC time.
fn creation_date(created: Option<i64>) -> DateTime {
    let now = created
        .and_then(|seconds| time::OffsetDateTime::from_unix_timestamp(seconds).ok())
        .unwrap_or_else(system_now);
    DateTime::new(now.year().clamp(0, 9999) as u16)
        .month(now.month() as u8)
        .day(now.day())
        .hour(now.hour())
        .minute(now.minute())
        .second(now.second())
        .utc_offset_hour(0)
}

/// The current UTC time.
#[cfg(not(target_arch = "wasm32"))]
fn system_now() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}

/// `wasm32-unknown-unknown` has no clock - reading one panics - so documents
/// that want a real creation date set [`Document::created`].
#[cfg(target_arch = "wasm32")]
fn system_now() -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH
}

fn solid_fill(color: rgb::Color) -> Fill {
    Fill {
        paint: color.into(),
        opacity: NormalizedF32::ONE,
        rule: Default::default(),
    }
}

fn solid_stroke(color: rgb::Color, width: f32) -> Stroke {
    Stroke {
        paint: color.into(),
        width,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::chrome_text;

    #[test]
    fn multiline_chrome_preserves_style_and_empty_lines() {
        let mut span = super::Inline::new("one\n\ntwo");
        span.bold = true;
        let lines = super::chrome_lines(vec![span, super::Inline::new(" more")]);
        assert_eq!(lines.len(), 3);
        assert!(lines[1].is_empty());
        assert!(lines[2][0].bold);
        assert_eq!(lines[2][0].text, "two");
        assert_eq!(lines[2][1].text, " more");
    }

    #[test]
    fn chrome_text_folds_breaks_and_keeps_typographic_spaces() {
        assert_eq!(chrome_text("a\tb\nc\u{0}d"), "a b cd");
        // An em space and a no-break space stay what they are, as in body text.
        assert_eq!(chrome_text("10\u{2003}km\u{A0}x"), "10\u{2003}km\u{A0}x");
    }
}
