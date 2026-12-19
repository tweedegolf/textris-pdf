//! Width-dependent work. Pagination and painting borrow the same wrapped
//! lines, row heights and child plans. Only a change of width requires reflow.

use super::{
    Engine, FIT_EPSILON, Kind, box_inner_width, kind_of,
    list::List,
    nested_blocks, starts_section,
    table::MeasuredTable,
    text::{Word, kept_lines},
};
use crate::{
    LimitError,
    limits::charge,
    model::{Block, Inline, plain_text},
    theme::{Align, BlockStyle, BoxStyle, Rule, TextStyle},
};

pub(super) struct Measured<'d> {
    pub kind: Kind,
    pub style: Option<&'d BlockStyle>,
    pub section: bool,
    pub next: bool,
    pub together: bool,
    pub width: f32,
    pub width_constrained: bool,
    pub height: f32,
    /// Space required before the first legal page break.
    pub start: f32,
    pub body: Body<'d>,
}

pub(super) enum Body<'d> {
    Text(Paragraph),
    Sheet {
        body: Flow<'d>,
        bottom: Flow<'d>,
    },
    Table(MeasuredTable<'d>),
    List(List),
    Box(&'d BoxStyle, Flow<'d>),
    Columns {
        groups: Vec<Flow<'d>>,
        step: Option<f32>,
    },
    Rule(Rule),
    Space,
}

pub(super) struct Paragraph {
    pub lines: Vec<Vec<Word>>,
    pub size: f32,
    pub align: Align,
    pub heading: Option<(u8, String)>,
    pub rule: Option<(Rule, f32, f32)>,
}

/// Nested blocks have fixed gaps, including the optical corrections inside a box.
#[derive(Default)]
pub(super) struct Flow<'d> {
    pub children: Vec<(f32, Measured<'d>)>,
    pub height: f32,
    pub trim_bottom: f32,
}

impl Measured<'_> {
    pub fn content_height(&self) -> f32 {
        self.height - self.style.map_or(0., |s| s.above() + s.below())
    }

    pub fn before(&self) -> Kind {
        if self.style.is_some_and(|s| s.space_above.is_some()) {
            Kind::Spacer
        } else {
            self.kind
        }
    }

    pub fn after(&self) -> Kind {
        if self.style.is_some_and(|s| s.space_below.is_some()) {
            Kind::Spacer
        } else {
            self.kind
        }
    }
}

impl Engine<'_> {
    pub(super) fn measure<'d>(
        &mut self,
        block: &'d Block,
        available: f32,
    ) -> Result<Measured<'d>, LimitError> {
        charge(&mut self.remaining.max_items, 1, LimitError::Items)?;
        let (next, together) = block.pagination();
        let style = block.presentation();
        let text = style.and_then(|s| s.text);
        let block = block.inner();
        let (width, width_constrained) = if let Some(TextStyle::Heading(level)) = text {
            let fraction = self.theme.heading(level).width;
            (
                (available * fraction.clamp(0., 1.)).max(1.),
                !(0.0..=1.0).contains(&fraction),
            )
        } else if text.is_some() {
            (available, false)
        } else {
            self.block_width(block, available)
        };
        let (body, height, start) = match block {
            Block::Sheet { body, bottom } => {
                let body = self.measure_flow(body, width, false)?;
                let bottom = self.measure_flow(bottom, width, false)?;
                let height = body.height + bottom.height;
                (Body::Sheet { body, bottom }, height, height)
            }
            Block::Styled { .. } | Block::Paginated { .. } => unreachable!("unwrapped above"),
            Block::Paragraph(content) => self.measure_text(
                content,
                None,
                text.unwrap_or(TextStyle::Custom {
                    size: self.theme.font_size.body,
                    bold: false,
                    align: Align::Left,
                }),
                width,
            ),
            Block::Heading { level, content, .. } => self.measure_text(
                content,
                Some(*level),
                text.unwrap_or(TextStyle::Heading(*level)),
                width,
            ),
            Block::Display {
                content,
                level,
                style,
            } => self.measure_text(content, *level, *style, width),
            Block::Table(table) => self.measure_table(table, width).into_body(),
            Block::GroupedTable(grouped) => self
                .measure_banded(grouped.table(), width, grouped.groups())
                .into_body(),
            Block::TaskList(items) => self.measure_tasks(items, width).into_body(),
            Block::BulletList(items) => self.measure_list(items, None, width).into_body(),
            Block::OrderedList { marker, items } => {
                self.measure_list(items, Some(*marker), width).into_body()
            }
            Block::Box { style, content } => {
                let flow = self.measure_flow(content, box_inner_width(style, width), true)?;
                let height = flow.height + 2. * style.padding_y + 2. * style.margin_y;
                (Body::Box(style, flow), height, height)
            }
            Block::Columns { columns, gap } => self.measure_columns(columns, *gap, width)?,
            Block::Spacer(h) => (Body::Space, *h, *h),
            Block::Rule(rule) => (Body::Rule(*rule), 0., 0.),
            // These delimit top-level batches and are filtered out of nested flow.
            Block::PageBreak | Block::VerticalFill => (Body::Space, 0., 0.),
        };
        let above = style.map_or(0., BlockStyle::above);
        let below = style.map_or(0., BlockStyle::below);
        Ok(Measured {
            style,
            kind: kind_of(block),
            section: starts_section(block),
            next,
            together,
            width,
            width_constrained,
            height: above + height + below,
            start: above + start + if height == start { below } else { 0. },
            body,
        })
    }

    fn measure_text(
        &self,
        content: &[Inline],
        level: Option<u8>,
        style: TextStyle,
        width: f32,
    ) -> (Body<'static>, f32, f32) {
        let heading = level.map(|l| (l, plain_text(content)));
        if heading
            .as_ref()
            .is_some_and(|(_, title)| title.trim().is_empty())
        {
            return (Body::Space, 0., 0.);
        }
        let (size, bold, align) = style.resolve(self.theme);
        let rule = match style {
            TextStyle::Heading(l) => self.theme.heading(l).left_rule,
            _ => None,
        };
        let lines = self.wrap(self.tokenize(content, bold, false, size), width, size);
        let height = self.text_height(lines.len(), size);
        let start = self.text_height(kept_lines(0, lines.len()), size);
        (
            Body::Text(Paragraph {
                lines,
                size,
                align,
                heading,
                rule,
            }),
            height,
            start,
        )
    }

    pub(super) fn measure_flow<'d>(
        &mut self,
        blocks: &'d [Block],
        width: f32,
        optical: bool,
    ) -> Result<Flow<'d>, LimitError> {
        let mut flow = Flow::default();
        let mut prev = None;
        for block in nested_blocks(blocks) {
            let child = self.measure(block, width)?;
            let mut gap = self.gap_before(prev, child.before());
            if optical {
                gap -= flow.trim_bottom + self.leading_above(block);
                flow.trim_bottom = self.leading_below(block);
            }
            flow.height += gap + child.height;
            prev = Some(child.after());
            flow.children.push((gap, child));
        }
        flow.height = (flow.height - flow.trim_bottom).max(0.);
        Ok(flow)
    }

    fn measure_columns<'d>(
        &mut self,
        columns: &'d [Vec<Block>],
        gap: f32,
        width: f32,
    ) -> Result<(Body<'d>, f32, f32), LimitError> {
        let n = columns.len().max(1) as f32;
        let w = (width - (n - 1.) * gap) / n;
        let capacity = self.bottom - self.top;
        if w >= 1. {
            let mut groups = Vec::new();
            let mut height = 0_f32;
            for column in columns {
                let flow = self.measure_flow(column, w, false)?;
                height = height.max(flow.height);
                groups.push(flow);
                if height > capacity + FIT_EPSILON {
                    if columns.len() == 1 {
                        return Ok((Body::Columns { groups, step: None }, height, height));
                    }
                    break;
                }
            }
            if height <= capacity + FIT_EPSILON {
                return Ok((
                    Body::Columns {
                        groups,
                        step: Some(w + gap),
                    },
                    height,
                    height,
                ));
            }
        }
        let groups = columns
            .iter()
            .map(|col| self.measure_flow(col, width, false))
            .collect::<Result<Vec<_>, _>>()?;
        let height = groups.iter().map(|flow| flow.height).sum();
        Ok((Body::Columns { groups, step: None }, height, height))
    }

    // Defer the warning until emission. A trial column width can be
    // discarded if the final layout stacks these blocks at full width.
    fn block_width(&self, block: &Block, width: f32) -> (f32, bool) {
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
            _ => return (width, false),
        };
        let actual = (width * fraction.clamp(0.0, 1.0)).max(1.0);
        (actual, actual != width * fraction)
    }
}
