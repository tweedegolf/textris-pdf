//! Decide breaks using the same measurements that painting consumes.
use super::{
    Block, Body, Document, Engine, FIT_EPSILON, Flow, Kind, LayoutResult, Measured, starts_section,
};

type Children<'a> = [(f32, Measured<'a>)];

fn sticky(block: &Block) -> bool {
    starts_section(block)
        || block.pagination().0
        || matches!(block.inner(), Block::Spacer(_) | Block::Rule(_))
}

impl Measured<'_> {
    fn start_in(&self, room: f32) -> f32 {
        match &self.body {
            Body::Table(table) => table.start_in(room),
            Body::Box(style, flow) => {
                let edges = 2. * (style.margin_y + style.padding_y);
                edges + group_start(&flow.children, room - edges, flow.trim_bottom, 0.).0
            }
            _ => self.start,
        }
    }
}

/// Keep a chain through the first useful fragment. Drop an impossible
/// first link and reconsider the remaining chain at the next block.
fn group_start(children: &Children, capacity: f32, trim: f32, section_limit: f32) -> (f32, usize) {
    let mut height = 0.;
    for (i, (gap, block)) in children.iter().enumerate() {
        if i > 0 {
            height += gap;
        }
        let room = capacity - height;
        if block.section && section_limit > 0. {
            let mut section = block.height;
            let mut end = i + 1;
            for (gap, child) in &children[end..] {
                if child.section || section > section_limit {
                    break;
                }
                section += gap + child.height;
                end += 1;
            }
            if section <= section_limit.min(room) + FIT_EPSILON && end > i + 1 {
                return (height + section, end);
            }
        }
        let next = block.section || block.next || block.kind == Kind::Spacer;
        let whole = (next || block.together) && block.height <= room + FIT_EPSILON;
        let start = if whole {
            block.height
        } else {
            block.start_in(room)
        };
        height += start;
        if i + 1 == children.len() {
            height -= trim;
        }
        if height > capacity + FIT_EPSILON {
            let first = &children[0].1;
            return (
                if i == 0 {
                    height
                } else if first.height <= capacity {
                    first.height
                } else {
                    first.start_in(capacity)
                },
                1,
            );
        }
        if (!next && start > 0.) || (next && !whole) {
            return (height, i + 1);
        }
    }
    (height, children.len())
}

impl Engine<'_> {
    /// Bound lookahead to a keep chain, an opted-in section, or a fill's tail.
    pub(super) fn layout_document(&mut self, document: &Document) -> LayoutResult {
        let mut blocks = document.blocks.as_slice();
        let mut prev = None;
        while let Some((first, rest)) = blocks.split_first() {
            if matches!(first.inner(), Block::PageBreak) {
                self.force_page_break()?;
                self.record_block_start();
                prev = None;
                blocks = rest;
                continue;
            }
            let fill = matches!(first.inner(), Block::VerticalFill);
            if fill {
                self.record_block_start();
                blocks = rest;
                prev = None;
            }
            let mut count = 0;
            let mut section = false;
            for b in blocks {
                if matches!(b.inner(), Block::PageBreak | Block::VerticalFill) {
                    break;
                }
                if !fill
                    && count > 0
                    && !sticky(&blocks[count - 1])
                    && (!section || starts_section(b))
                {
                    break;
                }
                section |= starts_section(b) && self.theme.spacing.keep_together_max_fraction > 0.;
                count += 1;
            }
            let (batch, tail) = blocks.split_at(count);
            blocks = tail;
            let mut flow = self.measure_flow(batch, self.width(), false)?;
            if fill {
                self.ensure(flow.height)?;
                self.y = self.y.max(self.bottom - flow.height);
            }
            if let Some((gap, block)) = flow.children.first_mut() {
                *gap = self.gap_before(prev, block.kind);
            }
            self.place_flow(&flow, true, false)?;
            prev = flow.children.last().map(|(_, b)| b.kind);
        }
        Ok(())
    }

    pub(super) fn place_flow(&mut self, flow: &Flow, top_level: bool, boxed: bool) -> LayoutResult {
        let capacity = self.bottom - self.top;
        let mut covered = 0;
        for (i, (gap, block)) in flow.children.iter().enumerate() {
            let attached = i < covered || (boxed && i == 0);
            let mut advance = *gap;
            if i >= covered
                && (block.next
                    || block.together
                    || block.section
                    || matches!(block.body, Body::Box(..)))
            {
                let room = if attached {
                    self.bottom - self.y - gap
                } else {
                    capacity
                };
                let limit = if top_level {
                    capacity * self.theme.spacing.keep_together_max_fraction
                } else {
                    0.
                };
                let (need, count) = group_start(&flow.children[i..], room, flow.trim_bottom, limit);
                covered = i + count;
                let prefer_whole = if let Body::Box(style, _) = block.body {
                    let available =
                        self.bottom - self.y - gap - 2. * (style.margin_y + style.padding_y);
                    let budget = 2. * self.theme.font_size.body * self.theme.spacing.line_height;
                    available <= budget + FIT_EPSILON
                        && block.height <= capacity + FIT_EPSILON
                        && self.needs_break(gap + block.height)
                } else {
                    false
                };
                if !attached && (self.needs_break(gap + need) || prefer_whole) {
                    self.new_page()?;
                    advance = 0.;
                }
            }
            self.y += advance;
            if top_level {
                self.layout_top_level_block(block, attached)?;
            } else {
                let bottom = self.bottom;
                if i + 1 == flow.children.len() {
                    self.bottom += flow.trim_bottom;
                }
                self.layout_block(block, attached)?;
                self.bottom = bottom;
            }
        }
        Ok(())
    }
}
