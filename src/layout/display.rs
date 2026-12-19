//! The display list: absolutely-positioned drawing primitives produced by
//! layout and consumed by the renderer, plus the logical structure tree and
//! outline that make the rendered PDF tagged and accessible.
//!
//! Layout produces three things at once, bundled in [`Layout`]:
//!
//! * the [`Page`]s of drawing [`Element`]s (what to paint, and where);
//! * a [`StructNode`] tree describing the document's *logical* structure
//!   (headings, paragraphs, lists, tables) in reading order; and
//! * a flat list of [`OutlineEntry`] bookmarks, one per heading.
//!
//! Every text run carries a [`Tagging`] linking it to a structure node (or
//! marking it as a decorative artifact), so the renderer can wrap each piece of
//! drawn content in the marked-content sequence its structure node references.

use std::sync::Arc;

use krilla::{
    color::rgb,
    tagging::{ListNumbering, TableHeaderScope},
    text::KrillaGlyph,
};

use crate::fonts::Style;

/// Identifies a leaf node of the logical [structure tree](StructNode): the
/// renderer collects every marked-content sequence tagged with a given id under
/// that node.
pub type NodeId = usize;

/// The full output of a layout pass: the pages to paint plus the accessibility
/// metadata (logical structure and outline) needed to emit a tagged PDF.
///
/// Dereferences to the page slice, so existing code that only wants the pages
/// can treat a `Layout` as `&[Page]`.
#[derive(Debug, Default)]
pub struct Layout {
    /// Adjustments made while paginating this document.
    pub warnings: std::collections::BTreeSet<crate::Warning>,
    /// The laid-out pages, in order.
    pub pages: Vec<Page>,
    /// The logical structure tree's top-level nodes, in reading order.
    pub structure: Vec<StructNode>,
    /// One bookmark per heading, in document order, for the PDF outline.
    pub outline: Vec<OutlineEntry>,
    /// The number of allocated [`NodeId`]s, i.e. the size of the id space the
    /// renderer must collect marked-content identifiers into.
    pub nodes: usize,
    /// The 0-based page each top-level block started on, one entry per element
    /// of [`Document::blocks`](crate::model::Document::blocks) and in the same
    /// order.
    ///
    /// This maps a position in the document back to the page it landed on,
    /// which is what an editor needs to show the page it is editing. A block
    /// that spans pages is recorded at the page it *starts* on.
    pub block_pages: Vec<usize>,
    /// The top edge of each top-level block in page space (distance from the
    /// page top, in points - the same convention as [`OutlineEntry::y`]),
    /// parallel to [`block_pages`](Self::block_pages).
    ///
    /// Together the two pin every block to a `(page, y)` position, which is
    /// what an editor needs to map a click in a rendered page back to the
    /// block under it. A spacer's recorded top can exceed the content height;
    /// `(page, top)` is still non-decreasing in document order.
    pub block_tops: Vec<f32>,
}

impl Layout {
    /// One running title per page. The first chapter on a page wins.
    /// A page without a new chapter inherits the last preceding chapter.
    pub fn running_titles(&self) -> Vec<&str> {
        let mut titles = vec![""; self.pages.len()];
        let mut chapters = self.outline.iter().filter(|h| h.level == 1).peekable();
        let mut current = "";
        for (page, title) in titles.iter_mut().enumerate() {
            let mut first = None;
            while let Some(h) = chapters.next_if(|h| h.page_index <= page) {
                current = h.running_title.as_deref().unwrap_or(&h.title);
                first.get_or_insert(current);
            }
            *title = first.unwrap_or(current);
        }
        titles
    }
}

impl std::ops::Deref for Layout {
    type Target = [Page];

    fn deref(&self) -> &[Page] {
        &self.pages
    }
}

/// A single laid-out page: a flat list of drawing primitives.
#[derive(Debug, Default)]
pub struct Page {
    pub elements: Vec<Element>,
}

/// A drawing primitive positioned in page space.
///
/// A [`Text`](Element::Text) run belongs to the logical structure (its
/// [`Tagging`] says which node). Rectangles and unlabeled strokes are artifacts.
#[derive(Debug, Clone)]
pub enum Element {
    /// A run of shaped glyphs drawn from `(x, baseline)`.
    Text(TextElement),
    /// A filled rectangle.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: rgb::Color,
    },
    /// A stroked polyline; `closed` connects the last point back to the first.
    Stroke {
        points: Vec<(f32, f32)>,
        width: f32,
        color: rgb::Color,
        closed: bool,
        dotted: bool,
        /// Replacement text for a symbol that carries content, e.g. a checked cell.
        actual_text: Option<(NodeId, &'static str)>,
    },
}

/// How a drawn text run maps into the tagged PDF's logical structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tagging {
    /// Real content belonging to the structure [leaf](StructNode::Leaf) with
    /// this id; the renderer collects its marked-content sequence there.
    Content(NodeId),
    /// Content excluded from the logical structure and emitted as an artifact,
    /// e.g. a table header repeated at the top of a continuation page (the
    /// header is tagged once, on its first appearance).
    Artifact,
}

/// A positioned run of shaped text.
#[derive(Debug, Clone)]
pub struct TextElement {
    pub x: f32,
    pub baseline: f32,
    pub size: f32,
    pub color: rgb::Color,
    pub style: Style,
    /// Shaped glyphs, shared with the shaping cache (see [`crate::fonts::Shaped`]).
    pub glyphs: Arc<[KrillaGlyph]>,
    pub text: String,
    /// Logical text for a shortened cell or a typeset fraction.
    pub actual_text: Option<String>,
    /// Where this run belongs in the logical structure.
    pub tag: Tagging,
}

/// The semantic role of a [structure node](StructNode). Mapped to a concrete
/// krilla structure tag by the renderer.
#[derive(Debug, Clone)]
pub enum StructTag {
    /// A heading at the given level (1 = highest). `title` is the heading's
    /// plain text, required as the tag's title attribute for PDF/UA.
    Heading { level: u8, title: String },
    /// A paragraph of flowing text.
    Paragraph,
    /// A list, numbered in the given style (bullets use a bullet "numbering").
    List(ListNumbering),
    /// One item of a list.
    ListItem,
    /// A list item's label (its bullet or number).
    Label,
    /// A list item's body (its content).
    Body,
    /// A generic grouping element (used for boxed callouts).
    Div,
    /// A table.
    Table,
    /// A table row.
    TableRow,
    /// A header cell, scoped to its row and/or column.
    TableHeaderCell(TableHeaderScope),
    /// Column heading spanning the indicated number of rows and columns.
    SpanningHeader { rows: u32, columns: u32 },
    /// A data cell.
    TableCell,
}

/// A node in the logical structure tree, built during layout in reading order.
#[derive(Debug, Clone)]
pub enum StructNode {
    /// A grouping element with a semantic tag and structural children.
    Group {
        tag: StructTag,
        children: Vec<StructNode>,
    },
    /// A content leaf: the renderer wraps it around the marked-content
    /// sequences drawn with [`Tagging::Content(id)`](Tagging::Content).
    Leaf { tag: StructTag, id: NodeId },
}

/// A heading bookmark for the PDF outline: its level (for nesting) and the page
/// and vertical position it should jump to.
#[derive(Debug, Clone)]
pub struct OutlineEntry {
    /// Short form for a running header or footer.
    pub running_title: Option<String>,
    pub level: u8,
    pub title: String,
    pub page_index: usize,
    /// The heading's top edge in page space (distance from the page top).
    pub y: f32,
}
