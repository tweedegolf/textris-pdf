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
mod measure;
mod table;
#[cfg(feature = "docx")]
pub(crate) use table::distribute_columns;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
mod text;

pub(crate) use text::{collapses, invalid_pdf_char};

pub use display::{
    Element, Layout, NodeId, OutlineEntry, Page, StructNode, StructTag, Tagging, TextElement,
};

use measure::{Body, Flow, Measured, Paragraph};
use std::collections::BTreeSet;

use crate::{
    LimitError, Limits, Warning,
    fonts::{Fonts, Shaper, Style},
    limits::{charge, check_document},
    model::{Block, Document},
    theme::{BoxStyle, TextStyle, Theme},
};

type LayoutResult<T = ()> = Result<T, LimitError>;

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
///
/// This infallible entry point is for trusted models. Use [`layout_with_limits`]
/// to bound resource use or handle excessive nesting as an error.
pub fn layout(document: &Document, fonts: &Fonts) -> Layout {
    let mut trusted = Limits {
        max_pages: usize::MAX,
        max_items: usize::MAX,
        max_elements: usize::MAX,
        ..Limits::default()
    };
    layout_budgeted(document, fonts, &mut trusted).expect("unbounded layout exhausted usize")
}

/// Apply hard limits before and during layout. No partial layout is returned.
pub fn layout_with_limits(
    document: &Document,
    fonts: &Fonts,
    limits: &Limits,
) -> Result<Layout, LimitError> {
    check_document(document, *limits)?;
    let mut remaining = *limits;
    layout_budgeted(document, fonts, &mut remaining)
}

/// The builder has already checked model size before cloning. Carry the
/// remaining page, measurement and display-list budgets between bundle parts.
pub(crate) fn layout_budgeted(
    document: &Document,
    fonts: &Fonts,
    remaining: &mut Limits,
) -> LayoutResult<Layout> {
    charge(&mut remaining.max_pages, 1, LimitError::Pages)?;
    let shaper = Shaper::new(fonts, document.language.as_deref());
    let mut engine = Engine::with_limits(shaper, &document.theme, *remaining);
    engine.layout_document(document)?;
    *remaining = engine.remaining;
    if engine.removed_char.get() {
        engine.warnings.insert(Warning::InvalidCharacterRemoved);
    }
    Ok(Layout {
        warnings: engine.warnings,
        pages: engine.pages,
        structure: engine.structure.roots,
        outline: engine.outline,
        nodes: engine.structure.next_id,
        block_pages: engine.block_pages,
        block_tops: engine.block_tops,
    })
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

fn starts_section(block: &Block) -> bool {
    matches!(
        block,
        Block::Heading { .. } | Block::Display { level: Some(_), .. }
    )
}

/// Page breaks and vertical fill only affect top-level flow.
fn nested_blocks(blocks: &[Block]) -> impl Iterator<Item = &Block> {
    blocks
        .iter()
        .filter(|b| !matches!(b, Block::PageBreak | Block::VerticalFill))
}

/// The inner content width of a box laid out within `outer` width.
fn box_inner_width(style: &BoxStyle, outer: f32) -> f32 {
    (outer - 2.0 * style.margin_x - 2.0 * style.padding_x).max(1.0)
}

struct Engine<'a> {
    /// The fonts, shaping in the document's language.
    fonts: Shaper<'a>,
    theme: &'a Theme,
    remaining: Limits,
    warnings: BTreeSet<Warning>,
    removed_char: std::cell::Cell<bool>,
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
    #[cfg(test)]
    fn new(fonts: &'a Fonts, theme: &'a Theme) -> Self {
        Self::with_limits(Shaper::new(fonts, None), theme, Limits::default())
    }

    fn with_limits(fonts: Shaper<'a>, theme: &'a Theme, remaining: Limits) -> Self {
        Self {
            fonts,
            theme,
            remaining,
            warnings: BTreeSet::new(),
            removed_char: std::cell::Cell::new(false),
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
    fn layout_top_level_block(&mut self, block: &Measured) -> LayoutResult {
        let page = self.pages.len() - 1;
        let elements = self.pages[page].elements.len();
        self.record_block_start();
        self.layout_block(block)?;
        if self.pages.len() - 1 > page && self.pages[page].elements.len() == elements {
            *self.block_pages.last_mut().expect("just recorded") = page + 1;
            *self.block_tops.last_mut().expect("just recorded") = self.theme.page.content_top();
        }
        Ok(())
    }

    /// Width of the current content region.
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().expect("always at least one page")
    }

    fn reserve_elements(&mut self, n: usize) -> LayoutResult {
        charge(&mut self.remaining.max_elements, n, LimitError::Elements)
    }

    fn push(&mut self, element: Element) -> LayoutResult {
        self.reserve_elements(1)?;
        self.page().elements.push(element);
        Ok(())
    }

    fn new_page(&mut self) -> LayoutResult {
        charge(&mut self.remaining.max_pages, 1, LimitError::Pages)?;
        self.pages.push(Page::default());
        self.y = self.theme.page.content_top();
        Ok(())
    }

    /// Whether `height` no longer fits on the current page *and* breaking to a
    /// fresh page could help (we are not already at the top of one).
    fn needs_break(&self, height: f32) -> bool {
        let page = &self.theme.page;
        self.y + height > page.content_bottom() + FIT_EPSILON && self.y > page.content_top()
    }

    /// Break to a new page if `height` would not fit (see
    /// [`needs_break`](Self::needs_break)).
    fn ensure(&mut self, height: f32) -> LayoutResult {
        if self.needs_break(height) {
            self.new_page()?;
        }
        Ok(())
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
    fn force_page_break(&mut self) -> LayoutResult {
        if self.y > self.theme.page.content_top() || !self.page().elements.is_empty() {
            self.new_page()?;
        }
        Ok(())
    }

    /// Keep a plan only for the lookahead needed now: a single block,
    /// a section, or the tail that a vertical fill must bottom-align.
    fn layout_document(&mut self, document: &Document) -> LayoutResult {
        let mut blocks = document.blocks.as_slice();
        let boundary = |b: &Block| matches!(b, Block::PageBreak | Block::VerticalFill);
        let mut prev = None;
        while let Some((first, rest)) = blocks.split_first() {
            if matches!(first, Block::PageBreak) {
                self.force_page_break()?;
                self.record_block_start();
                prev = None;
                blocks = rest;
                continue;
            }
            let fill = matches!(first, Block::VerticalFill);
            let count = if fill {
                self.record_block_start();
                prev = None;
                blocks = rest;
                rest.iter().take_while(|b| !boundary(b)).count()
            } else if starts_section(first) {
                1 + rest
                    .iter()
                    .take_while(|b| !boundary(b) && !starts_section(b))
                    .count()
            } else {
                1
            };
            let (batch, tail) = blocks.split_at(count);
            blocks = tail;
            let width = self.width();
            let plans = batch
                .iter()
                .map(|b| self.measure(b, width))
                .collect::<LayoutResult<Vec<_>>>()?;
            if fill {
                let need = self.flow_height(&plans);
                self.ensure(need)?;
                self.y = self.y.max(self.theme.page.content_bottom() - need);
            }
            let mut pending = plans.as_slice();
            while let Some((block, rest)) = pending.split_first() {
                if block.section {
                    let end = 1 + rest.iter().take_while(|b| !b.section).count();
                    prev = Some(self.layout_section(&pending[..end], prev)?);
                    pending = &pending[end..];
                } else {
                    self.y += self.gap_before(prev, block.kind);
                    self.layout_top_level_block(block)?;
                    prev = Some(block.kind);
                    pending = rest;
                }
            }
        }
        Ok(())
    }

    fn layout_block(&mut self, block: &Measured) -> LayoutResult {
        if block.width_constrained {
            self.warnings.insert(Warning::WidthConstrained);
        }
        let right = self.right;
        self.right = self.left + block.width;
        match &block.body {
            Body::Text(text) => self.layout_display(text)?,
            Body::Rule(rule) => {
                self.ensure(0.)?;
                self.push(rule_element(
                    *rule,
                    (self.left, self.y),
                    (self.right, self.y),
                ))?;
            }
            Body::Space => self.y += block.height,
            Body::Table(table) => self.layout_table(table)?,
            Body::List(list) => self.layout_list(list)?,
            Body::Box(style, flow) => self.layout_box(style, flow)?,
            Body::Columns { groups, step } => self.layout_columns(groups, *step, block.height)?,
        }
        self.right = right;
        Ok(())
    }

    fn layout_display(&mut self, text: &Paragraph) -> LayoutResult {
        let tag = match &text.heading {
            Some((level, title)) => StructTag::Heading {
                level: *level,
                title: title.clone(),
            },
            None => StructTag::Paragraph,
        };
        self.current_tag = Tagging::Content(self.structure.leaf(tag));
        let (start, top) =
            self.layout_paragraph(&text.lines, text.size, text.align, self.theme.palette.text)?;
        if let Some((level, title)) = &text.heading {
            self.outline.push(OutlineEntry {
                level: *level,
                title: title.clone(),
                page_index: start,
                y: top,
            });
        }
        if let Some((rule, gap, extend)) = text.rule {
            self.reserve_elements(self.pages.len() - start)?;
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
        Ok(())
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

    fn layout_flow(&mut self, flow: &Flow) -> LayoutResult {
        for (gap, child) in &flow.children {
            self.y += gap;
            self.layout_block(child)?;
        }
        Ok(())
    }

    /// Lay out a boxed callout: a filled background with padding and margin,
    /// wrapping its child blocks. A box that fits on one page is kept
    /// together; a taller one flows across pages, its background drawn as one
    /// segment per page.
    fn layout_box(&mut self, style: &BoxStyle, flow: &Flow) -> LayoutResult {
        let box_left = self.left + style.margin_x;
        let box_right = self.right - style.margin_x;
        let box_width = box_right - box_left;
        let box_height = flow.height + 2. * style.padding_y;
        self.ensure(box_height + 2. * style.margin_y)?;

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
        self.layout_flow(flow)?;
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
            // to the visible text, as measured in the child flow.
            self.y - flow.trim_bottom + style.padding_y
        };

        let page = &self.theme.page;
        let (content_top, content_bottom) = (page.content_top(), page.content_bottom());
        self.reserve_elements(end_page - start_page + 1)?;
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
        Ok(())
    }

    /// Lay out a section (a heading plus its following blocks). A section below
    /// the keep-together threshold starts on a fresh page rather than breaking;
    /// a taller one flows, but the heading plus the start of its first block
    /// must fit or we break first (orphan control).
    ///
    /// Returns the kind of the section's last block, for the caller's spacing.
    fn layout_section(&mut self, section: &[Measured], prev: Option<Kind>) -> LayoutResult<Kind> {
        let heading = &section[0];
        let lead_gap = self.gap_before(prev, heading.kind);
        let page_height = self.theme.page.content_bottom() - self.theme.page.content_top();
        let height = self.flow_height(section);
        let need = if height <= self.theme.spacing.keep_together_max_fraction * page_height {
            height
        } else {
            heading.height
                + section.get(1).map_or(0., |next| {
                    self.gap_before(Some(heading.kind), next.kind) + next.start
                })
        };
        if self.needs_break(lead_gap + need) {
            self.new_page()?;
        } else {
            self.y += lead_gap;
        }
        let mut prev = None;
        for block in section {
            self.y += self.gap_before(prev, block.kind);
            self.layout_top_level_block(block)?;
            prev = Some(block.kind);
        }
        Ok(section[section.len() - 1].kind)
    }

    fn flow_height(&self, blocks: &[Measured]) -> f32 {
        let mut height = 0.;
        let mut prev = None;
        for block in blocks {
            height += self.gap_before(prev, block.kind) + block.height;
            prev = Some(block.kind);
        }
        height
    }

    fn layout_columns(&mut self, groups: &[Flow], step: Option<f32>, height: f32) -> LayoutResult {
        if step.is_some() {
            self.ensure(height)?;
        } else if groups.len() > 1 {
            self.warnings.insert(Warning::ColumnsStacked);
        }
        let (left, top) = (self.left, self.y);
        for (index, group) in groups.iter().enumerate() {
            if let Some(step) = step {
                self.left = left + index as f32 * step;
                self.y = top;
            }
            self.layout_flow(group)?;
        }
        self.left = left;
        if step.is_some() {
            self.y = top + height;
        }
        Ok(())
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
