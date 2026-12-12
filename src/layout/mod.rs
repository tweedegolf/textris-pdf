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
    theme::{Align, BoxStyle, TextStyle, Theme},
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
    engine.layout_document(document);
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
    match block {
        Block::Heading { level, .. }
        | Block::Display {
            style: TextStyle::Heading(level),
            ..
        } => Kind::Heading(*level),
        Block::VerticalFill | Block::Spacer(_) => Kind::Spacer,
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
    fn layout_top_level_block(&mut self, block: &Block) {
        let page = self.pages.len() - 1;
        let elements = self.pages[page].elements.len();
        self.record_block_start();
        self.layout_block(block);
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
        self.y = self.theme.page.content_top();
    }

    /// Whether `height` no longer fits on the current page *and* breaking to a
    /// fresh page could help (we are not already at the top of one).
    fn needs_break(&self, height: f32) -> bool {
        let page = &self.theme.page;
        self.y + height > page.content_bottom() + FIT_EPSILON && self.y > page.content_top()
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
            (Some(Kind::Heading(a)), Kind::Heading(b)) => {
                if spacing.space_adjacent_headings {
                    spacing
                        .heading_below
                        .level(a)
                        .max(spacing.heading_above.level(b))
                } else {
                    0.0
                }
            }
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

    fn layout_document(&mut self, document: &Document) {
        let blocks = &document.blocks;
        let mut prev: Option<Kind> = None;
        let mut i = 0;
        while i < blocks.len() {
            if matches!(blocks[i], Block::VerticalFill) {
                let tail = &blocks[i + 1..];
                let end = tail
                    .iter()
                    .position(|b| matches!(b, Block::PageBreak | Block::VerticalFill))
                    .unwrap_or(tail.len());
                self.record_block_start();
                let need = self.measure_blocks(&tail[..end], self.width());
                self.ensure(need);
                self.y = self.y.max(self.theme.page.content_bottom() - need);
                prev = None;
                i += 1;
            } else if matches!(blocks[i], Block::PageBreak) {
                self.force_page_break();
                // Recorded after the break, so a cursor sitting on the
                // `@pagebreak` maps to the page it opens rather than the one
                // it closes.
                self.record_block_start();
                prev = None;
                i += 1;
            } else if matches!(blocks[i], Block::Heading { .. }) {
                // Group the heading with everything up to the next heading or
                // page break, so the section can be kept together across page
                // breaks.
                let start = i;
                i += 1;
                while i < blocks.len()
                    && !matches!(
                        blocks[i],
                        Block::Heading { .. } | Block::PageBreak | Block::VerticalFill
                    )
                {
                    i += 1;
                }
                prev = Some(self.layout_section(&blocks[start..i], prev));
            } else {
                let cur = kind_of(&blocks[i]);
                self.y += self.gap_before(prev, cur);
                self.layout_top_level_block(&blocks[i]);
                prev = Some(cur);
                i += 1;
            }
        }
    }

    fn block_width(&self, block: &Block, width: f32) -> f32 {
        let fraction = match block {
            Block::Heading { level, .. }
            | Block::Display {
                style: TextStyle::Heading(level),
                ..
            } => self.theme.heading(*level).width,
            Block::Paragraph(_)
            | Block::BulletList(_)
            | Block::OrderedList { .. }
            | Block::TaskList(_) => self.theme.spacing.prose_width,
            _ => return width,
        };
        (width * fraction.clamp(0.0, 1.0)).max(1.0)
    }

    fn layout_block(&mut self, block: &Block) {
        let right = self.right;
        self.right = self.left + self.block_width(block, self.width());
        self.layout_block_content(block);
        self.right = right;
    }

    fn layout_block_content(&mut self, block: &Block) {
        let text_color = self.theme.palette.text;
        match block {
            Block::Heading { level, content, .. } => {
                self.layout_display(content, Some(*level), TextStyle::Heading(*level))
            }
            Block::Display {
                content,
                level,
                style,
            } => self.layout_display(content, *level, *style),
            Block::Paragraph(inlines) => {
                let size = self.theme.font_size.body;
                let id = self.structure.leaf(StructTag::Paragraph);
                self.current_tag = Tagging::Content(id);
                self.layout_paragraph(inlines, size, false, Align::Left, text_color);
            }
            Block::Rule(rule) => self.push(rule_element(
                *rule,
                (self.left, self.y),
                (self.right, self.y),
            )),
            Block::Table(table) => self.layout_table(table),
            Block::TaskList(items) => self.layout_task_list(items),
            Block::BulletList(items) => self.layout_bullet_list(items),
            Block::OrderedList { marker, items } => self.layout_ordered_list(*marker, items),
            Block::Box { style, content } => self.layout_box(style, content),
            Block::VerticalFill => {}
            Block::Columns { columns, gap } => self.layout_columns(columns, *gap),
            Block::PageBreak => self.force_page_break(),
            Block::Spacer(height) => self.y += height,
        }
    }

    /// Typography may be shared between headings and ordinary text. The
    /// semantic level alone determines tagging and bookmarks.
    fn layout_display(
        &mut self,
        content: &[crate::model::Inline],
        level: Option<u8>,
        style: TextStyle,
    ) {
        let (size, bold, align) = style.resolve(self.theme);
        let tag = if let Some(level) = level {
            let title = plain_text(content);
            // Empty heading titles fail PDF/UA validation.
            if title.trim().is_empty() {
                return;
            }
            StructTag::Heading { level, title }
        } else {
            StructTag::Paragraph
        };
        self.current_tag = Tagging::Content(self.structure.leaf(tag.clone()));
        let (start, top) =
            self.layout_paragraph(content, size, bold, align, self.theme.palette.text);
        if let StructTag::Heading { level, title } = tag {
            self.outline.push(OutlineEntry {
                level,
                title,
                page_index: start,
                y: top,
            });
        }
        if let TextStyle::Heading(l) = style
            && let Some((rule, gap, extend)) = self.theme.heading(l).left_rule
        {
            let x = self.left - gap;
            for i in start..self.pages.len() {
                let y0 = if i == start {
                    top
                } else {
                    self.theme.page.content_top()
                };
                let y1 = if i + 1 == self.pages.len() {
                    self.y
                } else {
                    self.theme.page.content_bottom()
                };
                self.pages[i]
                    .elements
                    .push(rule_element(rule, (x, y0 - extend), (x, y1 + extend)));
            }
        }
    }

    /// The uniform font size of a block's text lines, when the block is flowing
    /// text (a heading or a paragraph). Other blocks return `None`.
    fn text_size(&self, block: &Block) -> Option<f32> {
        match block {
            Block::Heading { level, .. } => Some(self.theme.font_size.heading(*level)),
            Block::Display { style, .. } => Some(style.resolve(self.theme).0),
            Block::Paragraph(_) => Some(self.theme.font_size.body),
            _ => None,
        }
    }

    /// Dead space between a text block's first line-box top and the cap top of
    /// its text. Zero for blocks that are not flowing text.
    fn leading_above(&self, block: &Block) -> f32 {
        if self.theme.spacing.trim_leading {
            return 0.0;
        }
        self.text_size(block).map_or(0.0, |size| {
            self.fonts.ascent(Style::Regular, size) - self.fonts.cap_height(Style::Regular, size)
        })
    }

    /// Dead space between a text block's last descender bottom and its line-box
    /// bottom (a line's extra line-height leading all sits below the text).
    /// Zero for blocks that are not flowing text.
    fn leading_below(&self, block: &Block) -> f32 {
        if self.theme.spacing.trim_leading {
            return 0.0;
        }
        self.text_size(block).map_or(0.0, |size| {
            size * self.theme.spacing.line_height
                - self.fonts.ascent(Style::Regular, size)
                - self.fonts.descent(Style::Regular, size)
        })
    }

    /// Lay out the contents of a box, inserting the usual inter-block gaps.
    /// Padding and gaps are measured against the visible edges of text blocks
    /// (cap top / descender bottom) rather than their line boxes: a box's
    /// background makes the leading below a line visible, so a heading would
    /// otherwise hug the top edge and push its content away. Unlike
    /// [`layout_section`](Self::layout_section) this applies no keep-together
    /// logic. Walks the same gap arithmetic as
    /// [`measure_box_blocks`](Self::measure_box_blocks), so the two agree on
    /// where content lands. Returns the last block laid out, whose trailing
    /// leading the caller trims off the box bottom.
    fn layout_box_blocks<'b>(&mut self, blocks: &'b [Block]) -> Option<&'b Block> {
        let mut prev: Option<&Block> = None;
        for block in blocks {
            // A page break inside a callout has no meaning.
            if matches!(block, Block::PageBreak) {
                continue;
            }
            match prev {
                None => self.y -= self.leading_above(block),
                Some(prev) => {
                    self.y += self.gap_before(Some(kind_of(prev)), kind_of(block))
                        - self.leading_below(prev)
                        - self.leading_above(block);
                }
            }
            self.layout_block(block);
            prev = Some(block);
        }
        prev
    }

    /// Lay out a boxed callout: a filled background with padding and margin,
    /// wrapping its child blocks. A box that fits on one page is kept
    /// together; a taller one flows across pages, its background drawn as one
    /// segment per page.
    fn layout_box(&mut self, style: &BoxStyle, content: &[Block]) {
        let box_left = self.left + style.margin_x;
        let box_right = self.right - style.margin_x;
        let box_width = box_right - box_left;
        let inner_width = box_inner_width(style, self.width());

        let inner_height = self.measure_box_blocks(content, inner_width);
        let box_height = inner_height + 2.0 * style.padding_y;

        // Break before the box if it (plus its vertical margin) would not fit.
        self.ensure(box_height + 2.0 * style.margin_y);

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
        self.y = box_top + style.padding_y;
        self.structure.open(StructTag::Div);
        let last = self.layout_box_blocks(content);
        self.structure.close();
        self.left = saved_left;
        self.right = saved_right;

        let end_page = self.pages.len() - 1;
        let bottom = if end_page == start_page {
            // Kept on one page: the measured height, which the layout walk
            // mirrors, keeps the background and pen exactly in sync.
            box_top + box_height
        } else {
            // The pen sits at the last line box's bottom; the padding measures
            // to the visible text, like `measure_box_blocks`.
            self.y - last.map_or(0.0, |block| self.leading_below(block)) + style.padding_y
        };

        let page = &self.theme.page;
        let (content_top, content_bottom) = (page.content_top(), page.content_bottom());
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
                    h: segment_bottom - top,
                    fill: style.background,
                },
            );
        }

        self.y = bottom + style.margin_y;
    }

    /// Lay out a section (a heading plus its following blocks). A section below
    /// the keep-together threshold starts on a fresh page rather than breaking;
    /// a taller one flows, but the heading plus the start of its first block
    /// must fit or we break first (orphan control).
    ///
    /// Returns the kind of the section's last block, for the caller's spacing.
    fn layout_section(&mut self, section: &[Block], prev: Option<Kind>) -> Kind {
        let Block::Heading { level, .. } = &section[0] else {
            unreachable!("a section starts with its heading");
        };
        let lead_gap = self.gap_before(prev, Kind::Heading(*level));
        let page_height = self.theme.page.content_bottom() - self.theme.page.content_top();
        let section_height = self.measure_blocks(section, self.width());
        let keep_together =
            section_height <= self.theme.spacing.keep_together_max_fraction * page_height;

        let need = if keep_together {
            lead_gap + section_height
        } else {
            let heading_height = self.measure_block(&section[0], self.width());
            let follow = section.get(1).map_or(0.0, |next| {
                self.gap_before(Some(Kind::Heading(*level)), kind_of(next))
                    + self.min_start_height(next, self.width())
            });
            lead_gap + heading_height + follow
        };

        if self.needs_break(need) {
            self.new_page();
        } else {
            self.y += lead_gap;
        }

        let mut prev = None;
        for (index, block) in section.iter().enumerate() {
            if index > 0 {
                self.y += self.gap_before(prev, kind_of(block));
            }
            self.layout_top_level_block(block);
            prev = Some(kind_of(block));
        }
        prev.expect("a section is never empty")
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
    /// accounting of [`layout_box_blocks`](Self::layout_box_blocks), and with
    /// the dead leading above the first and below the last text block trimmed
    /// so the box's padding measures to the visible text.
    fn measure_box_blocks(&self, blocks: &[Block], width: f32) -> f32 {
        let mut height = 0.0;
        let mut prev: Option<&Block> = None;
        for block in blocks {
            if matches!(block, Block::PageBreak) {
                continue;
            }
            match prev {
                None => height -= self.leading_above(block),
                Some(prev) => {
                    height += self.gap_before(Some(kind_of(prev)), kind_of(block))
                        - self.leading_below(prev)
                        - self.leading_above(block);
                }
            }
            height += self.measure_block(block, width);
            prev = Some(block);
        }
        if let Some(last) = prev {
            height -= self.leading_below(last);
        }
        height.max(0.0)
    }

    /// The smallest height a block claims at the bottom of a page before its
    /// own page-breaking logic can continue it on the next one: one line for
    /// a heading, the lines a paragraph keeps together at its start, the first item for lists, the header plus first row (or
    /// row fragment) for tables, and the whole box for boxes (which are kept
    /// together when they fit). Used for orphan control under headings.
    fn min_start_height(&self, block: &Block, width: f32) -> f32 {
        let width = self.block_width(block, width);
        let line = |size: f32| self.text_height(1, size);
        match block {
            Block::Heading { level, .. } => line(self.theme.font_size.heading(*level)),
            Block::Paragraph(inlines) => {
                let size = self.theme.font_size.body;
                let lines = self.paragraph_lines(inlines, size, false, false, width);
                self.text_height(kept_lines(0, lines), size)
            }
            Block::Display { content, style, .. } => {
                let (size, bold, _) = style.resolve(self.theme);
                let lines = self.paragraph_lines(content, size, bold, false, width);
                self.text_height(kept_lines(0, lines), size)
            }
            Block::Table(table) => self.table_start_height(table, width),
            Block::TaskList(items) => items
                .first()
                .map_or(0.0, |item| self.task_item_height(item, width)),
            Block::BulletList(items) => items.first().map_or(0.0, |item| {
                self.marker_item_height(item, self.theme.list.bullet_indent, width)
            }),
            Block::OrderedList { marker, items } => {
                let indent = self.ordered_list_indent(*marker, items.len());
                items
                    .first()
                    .map_or(0.0, |item| self.marker_item_height(item, indent, width))
            }
            Block::Columns { .. } | Block::Box { .. } => self.measure_block(block, width),
            Block::Rule(_) | Block::VerticalFill | Block::PageBreak => 0.0,
            Block::Spacer(height) => *height,
        }
    }

    /// The height a single block would occupy at the given content width.
    fn measure_block(&self, block: &Block, width: f32) -> f32 {
        let width = self.block_width(block, width);
        match block {
            Block::Heading { level, content, .. } => {
                // Layout skips headings with no visible text.
                if plain_text(content).trim().is_empty() {
                    return 0.0;
                }
                let size = self.theme.font_size.heading(*level);
                self.paragraph_height(content, size, self.theme.heading(*level).bold, false, width)
            }
            Block::Paragraph(inlines) => {
                self.paragraph_height(inlines, self.theme.font_size.body, false, false, width)
            }
            Block::Columns { columns, gap } => self.column_geometry(columns, *gap, width).1,
            Block::Display {
                content,
                style,
                level,
            } => {
                if level.is_some() && plain_text(content).trim().is_empty() {
                    return 0.;
                }
                let (size, bold, _) = style.resolve(self.theme);
                self.paragraph_height(content, size, bold, false, width)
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
            Block::Rule(_) | Block::VerticalFill | Block::PageBreak => 0.0,
            Block::Spacer(height) => *height,
        }
    }
}

fn rule_element(rule: crate::theme::Rule, a: (f32, f32), b: (f32, f32)) -> Element {
    Element::Stroke {
        actual_text: None,
        points: vec![a, b],
        color: rule.color,
        width: rule.width,
        dotted: rule.dotted,
        closed: false,
    }
}

impl Engine<'_> {
    /// Return the column width and group height. When the columns cannot fit
    /// together, flow them one below another at the full available width.
    fn column_geometry(&self, columns: &[Vec<Block>], gap: f32, width: f32) -> (Option<f32>, f32) {
        let n = columns.len().max(1) as f32;
        let w = (width - (n - 1.0) * gap) / n;
        if w >= 1.0 {
            let h = columns
                .iter()
                .map(|c| self.measure_blocks(c, w))
                .fold(0.0, f32::max);
            if h <= self.theme.page.content_bottom() - self.theme.page.content_top() + FIT_EPSILON {
                return (Some(w), h);
            }
        }
        (
            None,
            columns.iter().map(|c| self.measure_blocks(c, width)).sum(),
        )
    }

    fn layout_columns(&mut self, columns: &[Vec<Block>], gap: f32) {
        let (width, height) = self.column_geometry(columns, gap, self.width());
        if width.is_some() {
            self.ensure(height);
        }
        let (left, right, top) = (self.left, self.right, self.y);
        for (index, column) in columns.iter().enumerate() {
            if let Some(w) = width {
                self.left = left + index as f32 * (w + gap);
                self.right = self.left + w;
                self.y = top;
            }
            let mut prev = None;
            for block in column {
                if matches!(block, Block::PageBreak | Block::VerticalFill) {
                    continue;
                }
                let kind = kind_of(block);
                self.y += self.gap_before(prev, kind);
                self.layout_block(block);
                prev = Some(kind);
            }
        }
        self.left = left;
        self.right = right;
        if width.is_some() {
            self.y = top + height;
        }
    }
}
