//! The layout engine: it turns the abstract [`Document`] model into a sequence of
//! [`Page`]s filled with absolutely-positioned drawing [`Element`]s.
//!
//! Layout is deliberately decoupled from PDF emission: the engine produces a
//! display list that the `render` module later paints with krilla, which keeps
//! the layout logic unit-testable without a PDF backend.
//!
//! The coordinate system matches krilla's page space: the origin is the top-left
//! corner and y grows downward. All values are in points.

mod display;
mod list;
mod pagination;
mod table;
#[cfg(feature = "docx")]
pub(crate) use table::distribute_columns;
#[cfg(test)]
mod tests;
mod text;

pub(crate) use text::collapses;
use text::kept_lines;

pub use display::{
    Element, Layout, NodeId, OutlineEntry, Page, StructNode, StructTag, Tagging, TextElement,
};

use crate::{
    fonts::{Fonts, Shaper, Style},
    model::{Block, Document, plain_text},
    theme::{BoxStyle, Theme},
};

/// Tolerance for "does this fit" checks on `f32` lengths, absorbing the
/// rounding that creeps in when a bound is derived from the very lengths
/// compared against it: a column sized to its widest word, a page sized to a
/// whole number of lines, a height measured in one go but laid out as a
/// running sum. Without it, content sized to fit exactly can register as a
/// hair too big and get wrapped, broken or paged needlessly. A hundredth of a
/// point is far below anything visible, yet well above the drift such
/// arithmetic accumulates (a few thousandths of a point over a page of lines).
const FIT_EPSILON: f32 = 0.01;

/// Lay out a whole document, using the document's own [`Theme`], into pages of
/// drawing primitives plus the logical structure and outline needed to render a
/// tagged, accessible PDF (see [`Layout`]).
pub fn layout(document: &Document, fonts: &Fonts) -> Layout {
    let mut engine = Engine::new(fonts, &document.theme);
    engine.fonts = Shaper::new(fonts, document.language.as_deref());
    engine.layout_flow(&document.blocks, false);
    Layout {
        pages: engine.pages,
        structure: engine.structure.roots,
        outline: engine.outline,
        nodes: engine.structure.next_id,
        block_pages: engine.block_pages,
        block_tops: engine.block_tops,
    }
}

/// Builds the logical structure tree incrementally as the engine walks the
/// document. Grouping elements are opened and closed around their children;
/// content leaves are allocated a [`NodeId`] the renderer collects
/// marked-content into. Nodes are attached in reading order.
#[derive(Default)]
struct StructureBuilder {
    /// Completed top-level nodes.
    roots: Vec<StructNode>,
    /// Currently open groups, innermost last; each holds its children so far.
    stack: Vec<(StructTag, Vec<StructNode>)>,
    /// The next content-leaf id to hand out (also the total id count).
    next_id: NodeId,
}

impl StructureBuilder {
    /// Add a content leaf under the innermost open group (or at the root) and
    /// return its fresh [`NodeId`].
    fn leaf(&mut self, tag: StructTag) -> NodeId {
        let id = self.next_id;
        self.next_id += 1;
        self.attach(StructNode::Leaf { tag, id });
        id
    }

    /// Open a new grouping element; subsequent nodes attach inside it until the
    /// matching [`close`](Self::close).
    fn open(&mut self, tag: StructTag) {
        self.stack.push((tag, Vec::new()));
    }

    /// Close the innermost open group and attach it to its parent.
    fn close(&mut self) {
        let (tag, children) = self.stack.pop().expect("close without a matching open");
        self.attach(StructNode::Group { tag, children });
    }

    fn attach(&mut self, node: StructNode) {
        match self.stack.last_mut() {
            Some((_, children)) => children.push(node),
            None => self.roots.push(node),
        }
    }
}

/// Which spacing rule applies before a block.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A heading at the given level.
    Heading(u8),
    /// A fixed spacer, which suppresses the gaps around it.
    Spacer,
    Other,
}

fn kind_of(block: &Block) -> Kind {
    match block.inner() {
        Block::Heading { level, .. } => Kind::Heading(*level),
        Block::Spacer(_) => Kind::Spacer,
        _ => Kind::Other,
    }
}

/// The inner content width of a box laid out within `outer` width.
fn box_inner_width(style: &BoxStyle, outer: f32) -> f32 {
    (outer - 2.0 * style.margin_x - 2.0 * style.padding_x).max(1.0)
}

struct Engine<'a> {
    /// The fonts, shaping in the document's language.
    fonts: Shaper<'a>,
    theme: &'a Theme,
    pages: Vec<Page>,
    /// Current vertical pen position (distance from the top of the page).
    y: f32,
    /// Available region, narrowed vertically by callout padding.
    top: f32,
    bottom: f32,
    /// Left edge of the current content region. Normally the page's content
    /// margin, but narrowed while laying out the inside of a box.
    left: f32,
    /// Right edge of the current content region.
    right: f32,
    /// The logical structure tree being assembled alongside the pages.
    structure: StructureBuilder,
    /// The structure node any emitted text run currently belongs to. Text is
    /// tagged with this; it is set before drawing each block's content.
    /// Defaults to [`Tagging::Artifact`] so stray text is never misattributed.
    current_tag: Tagging,
    /// Heading bookmarks collected for the outline, in document order.
    outline: Vec<OutlineEntry>,
    /// The page each top-level block started on; see [`Layout::block_pages`].
    block_pages: Vec<usize>,
    /// Each top-level block's top edge in page space, parallel to
    /// `block_pages`; see [`Layout::block_tops`].
    block_tops: Vec<f32>,
}

impl<'a> Engine<'a> {
    fn new(fonts: &'a Fonts, theme: &'a Theme) -> Self {
        Self {
            fonts: Shaper::new(fonts, None),
            theme,
            pages: vec![Page::default()],
            y: theme.page.content_top(),
            top: theme.page.content_top(),
            bottom: theme.page.content_bottom(),
            left: theme.page.content_left(),
            right: theme.page.content_right(),
            structure: StructureBuilder::default(),
            current_tag: Tagging::Artifact,
            outline: Vec::new(),
            block_pages: Vec::new(),
            block_tops: Vec::new(),
        }
    }

    /// Record that the next top-level block starts on the current page, at the
    /// current pen position.
    ///
    /// Called once per element of `Document::blocks`, in order, so the result
    /// stays parallel to it. Blocks nested inside a box are not top-level and
    /// are deliberately not recorded.
    fn record_block_start(&mut self) {
        self.block_pages.push(self.pages.len() - 1);
        self.block_tops.push(self.y);
    }

    /// Lay out one top-level block, recording where it starts.
    ///
    /// The recording happens before the layout, when the block's own page
    /// breaks have not run yet. A block that fits nothing on the current page
    /// therefore gets recorded a page early - so if the layout grew the page
    /// list without the block drawing anything on the recorded page, the
    /// record is patched to where the block really landed: the top of the
    /// next page ([`ensure`](Self::ensure) breaks exactly one page at a time,
    /// with content following immediately).
    fn layout_top_level_block(&mut self, block: &Block, attached: bool) {
        let page = self.pages.len() - 1;
        let elements = self.pages[page].elements.len();
        self.record_block_start();
        self.layout_block(block, attached);
        if self.pages.len() - 1 > page && self.pages[page].elements.len() == elements {
            *self.block_pages.last_mut().expect("just recorded") = page + 1;
            *self.block_tops.last_mut().expect("just recorded") = self.theme.page.content_top();
        }
    }

    /// Width of the current content region.
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().expect("always at least one page")
    }

    fn push(&mut self, element: Element) {
        self.page().elements.push(element);
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = self.top;
    }

    /// Whether `height` no longer fits on the current page *and* breaking to a
    /// fresh page could help (we are not already at the top of one).
    fn needs_break(&self, height: f32) -> bool {
        self.y + height > self.bottom + FIT_EPSILON && self.y > self.top
    }

    /// Break to a new page if `height` would not fit (see
    /// [`needs_break`](Self::needs_break)).
    fn ensure(&mut self, height: f32) {
        if self.needs_break(height) {
            self.new_page();
        }
    }

    /// Vertical gap to insert before a block of the given kind.
    fn gap_before(&self, prev: Option<Kind>, cur: Kind) -> f32 {
        let spacing = &self.theme.spacing;
        match (prev, cur) {
            (None, _) => 0.0,
            // A spacer *is* the gap between its neighbours.
            (Some(Kind::Spacer), _) | (_, Kind::Spacer) => 0.0,
            (Some(Kind::Heading(_)), Kind::Heading(_)) => 0.0,
            (_, Kind::Heading(level)) => spacing.heading_above.level(level),
            (Some(Kind::Heading(level)), _) => spacing.heading_below.level(level),
            _ => spacing.block,
        }
    }

    /// Start a new page, unless the current one is still empty (in which case
    /// breaking would leave a blank page behind).
    fn force_page_break(&mut self) {
        if self.y > self.theme.page.content_top() || !self.page().elements.is_empty() {
            self.new_page();
        }
    }

    fn layout_block(&mut self, block: &Block, attached: bool) {
        let text_color = self.theme.palette.text;
        match block {
            Block::Heading { level, content, .. } => {
                let title = plain_text(content);
                // A heading with no visible text draws nothing and is skipped
                // entirely: an empty title would fail PDF/UA validation.
                if title.trim().is_empty() {
                    return;
                }
                let size = self.theme.font_size.heading(*level);
                let id = self.structure.leaf(StructTag::Heading {
                    level: *level,
                    title: title.clone(),
                });
                self.current_tag = Tagging::Content(id);
                let (page_index, y) = self.layout_paragraph(content, size, true, false, text_color);
                self.outline.push(OutlineEntry {
                    level: *level,
                    title,
                    page_index,
                    y,
                });
            }
            Block::Paragraph(inlines) => {
                let size = self.theme.font_size.body;
                let id = self.structure.leaf(StructTag::Paragraph);
                self.current_tag = Tagging::Content(id);
                self.layout_paragraph(inlines, size, false, false, text_color);
            }
            Block::Table(table) => self.layout_table(table, attached),
            Block::Paginated { .. } => unreachable!("layout_flow unwraps blocks"),
            Block::TaskList(items) => self.layout_task_list(items),
            Block::BulletList(items) => self.layout_bullet_list(items),
            Block::OrderedList { marker, items } => self.layout_ordered_list(*marker, items),
            Block::Box { style, content } => self.layout_box(style, content),
            Block::PageBreak => self.force_page_break(),
            Block::Spacer(height) => self.y += height,
        }
    }

    /// The uniform font size of a block's text lines, when the block is flowing
    /// text (a heading or a paragraph). Other blocks return `None`.
    fn text_size(&self, block: &Block) -> Option<f32> {
        match block.inner() {
            Block::Heading { level, .. } => Some(self.theme.font_size.heading(*level)),
            Block::Paragraph(_) => Some(self.theme.font_size.body),
            _ => None,
        }
    }

    /// Dead space between a text block's first line-box top and the cap top of
    /// its text. Zero for blocks that are not flowing text.
    fn leading_above(&self, block: &Block) -> f32 {
        self.text_size(block).map_or(0.0, |size| {
            self.fonts.ascent(Style::Regular, size) - self.fonts.cap_height(Style::Regular, size)
        })
    }

    /// Dead space between a text block's last descender bottom and its line-box
    /// bottom (a line's extra line-height leading all sits below the text).
    /// Zero for blocks that are not flowing text.
    fn leading_below(&self, block: &Block) -> f32 {
        self.text_size(block).map_or(0.0, |size| {
            size * self.theme.spacing.line_height
                - self.fonts.ascent(Style::Regular, size)
                - self.fonts.descent(Style::Regular, size)
        })
    }

    /// Draw a callout segment on each page used by its children. The flow
    /// planner already reserved space for the first child and the padding.
    fn layout_box(&mut self, style: &BoxStyle, content: &[Block]) {
        let box_left = self.left + style.margin_x;
        let box_right = self.right - style.margin_x;
        let box_width = box_right - box_left;
        self.y += style.margin_y;
        let box_top = self.y;
        let start_page = self.pages.len() - 1;
        // The background is inserted here once the box's extent is known, so
        // it is painted behind the children.
        let start_element = self.page().elements.len();

        // Lay out the children within the padded inner region, grouped under a
        // generic container in the structure tree. The background fill is an
        // artifact and not part of the group.
        let (saved_left, saved_right) = (self.left, self.right);
        self.left = box_left + style.padding_x;
        self.right = box_right - style.padding_x;
        let (content_top, content_bottom) = (self.top, self.bottom);
        self.top += style.padding_y;
        self.bottom -= style.padding_y + style.margin_y;
        self.y = box_top + style.padding_y;
        self.structure.open(StructTag::Div);
        let last = self.layout_flow(content, true);
        self.structure.close();
        self.left = saved_left;
        self.right = saved_right;

        let end_page = self.pages.len() - 1;
        self.top = content_top;
        self.bottom = content_bottom;
        let bottom = (self.y - last.map_or(0.0, |block| self.leading_below(block))
            + style.padding_y)
            .min(content_bottom);
        let segments = self.pages[start_page..=end_page].iter_mut();
        for (index, segment) in (start_page..).zip(segments) {
            let top = if index == start_page {
                box_top
            } else {
                content_top
            };
            let at = if index == start_page {
                start_element
            } else {
                0
            };
            let segment_bottom = if index == end_page {
                bottom
            } else {
                content_bottom
            };
            segment.elements.insert(
                at,
                Element::Rect {
                    x: box_left,
                    y: top,
                    w: box_width,
                    h: (segment_bottom - top).max(0.0),
                    fill: style.background,
                },
            );
        }

        self.y = bottom + style.margin_y;
    }

    // --- Measurement (dry-run height, no drawing) ------------------------

    /// The total height a sequence of blocks would occupy at the given content
    /// width, including the inter-block spacing.
    fn measure_blocks(&self, blocks: &[Block], width: f32) -> f32 {
        let mut height = 0.0;
        let mut prev = None;
        for (index, block) in blocks.iter().enumerate() {
            let cur = kind_of(block);
            if index > 0 {
                height += self.gap_before(prev, cur);
            }
            height += self.measure_block(block, width);
            prev = Some(cur);
        }
        height
    }

    /// The height the contents of a box occupy: like
    /// [`measure_blocks`](Self::measure_blocks) but with the visible-edge gap
    /// accounting of [`layout_flow`](Self::layout_flow), and with
    /// the dead leading above the first and below the last text block trimmed
    /// so the box's padding measures to the visible text.
    fn measure_box_blocks(&self, blocks: &[Block], width: f32) -> f32 {
        let mut height = 0.0;
        let mut prev: Option<&Block> = None;
        for block in blocks {
            if matches!(block.inner(), Block::PageBreak) {
                continue;
            }
            height += self.flow_gap(prev, block, true);
            height += self.measure_block(block, width);
            prev = Some(block);
        }
        if let Some(last) = prev {
            height -= self.leading_below(last);
        }
        height.max(0.0)
    }

    /// The height a single block would occupy at the given content width.
    fn measure_block(&self, block: &Block, width: f32) -> f32 {
        match block.inner() {
            Block::Paginated { .. } => unreachable!("unwrapped above"),
            Block::Heading { level, content, .. } => {
                // Layout skips headings with no visible text.
                if plain_text(content).trim().is_empty() {
                    return 0.0;
                }
                let size = self.theme.font_size.heading(*level);
                self.paragraph_height(content, size, true, false, width)
            }
            Block::Paragraph(inlines) => {
                self.paragraph_height(inlines, self.theme.font_size.body, false, false, width)
            }
            Block::Table(table) => self.table_height(table, width),
            Block::TaskList(items) => self.task_list_height(items, width),
            Block::BulletList(items) => {
                self.list_height(items, self.theme.list.bullet_indent, width)
            }
            Block::OrderedList { marker, items } => {
                let indent = self.ordered_list_indent(*marker, items.len());
                self.list_height(items, indent, width)
            }
            Block::Box { style, content } => {
                let inner = self.measure_box_blocks(content, box_inner_width(style, width));
                inner + 2.0 * style.padding_y + 2.0 * style.margin_y
            }
            Block::PageBreak => 0.0,
            Block::Spacer(height) => *height,
        }
    }
}
