//! Plan a break before emitting a heading or author-specified group. The
//! final block only has to fit its first useful fragment. The same planner
//! handles the first children of a callout, at their narrower width.

use super::{Block, Engine, FIT_EPSILON, box_inner_width, kept_lines, kind_of};

#[derive(Default)]
struct Start {
    height: f32,
    /// Number of blocks covered by this fit check, including the final one.
    count: usize,
}

impl Engine<'_> {
    /// Inside boxes gaps measure between visible edges instead of line boxes.
    pub(super) fn flow_gap(&self, prev: Option<&Block>, block: &Block, boxed: bool) -> f32 {
        let gap = self.gap_before(prev.map(kind_of), kind_of(block));
        if boxed {
            gap - prev.map_or(0.0, |p| self.leading_below(p)) - self.leading_above(block)
        } else {
            gap
        }
    }

    pub(super) fn layout_flow<'b>(
        &mut self,
        blocks: &'b [Block],
        boxed: bool,
    ) -> Option<&'b Block> {
        let mut prev = None;
        let mut covered = 0;
        for (i, block) in blocks.iter().enumerate() {
            let inner = block.inner();
            if matches!(inner, Block::PageBreak) {
                if !boxed {
                    self.force_page_break();
                    self.record_block_start();
                    prev = None;
                }
                continue;
            }

            let gap = self.flow_gap(prev, block, boxed);
            // The outer fit check already placed the first group in a box.
            // Carry its keep through a nested heading to the first table row.
            if boxed && prev.is_none() {
                covered = if matches!(inner, Block::Heading { .. } | Block::Spacer(_))
                    || block.pagination().0
                {
                    i + self
                        .flow_start(&blocks[i..], self.width(), true, self.bottom - self.y - gap)
                        .count
                } else {
                    i + 1
                };
            }
            let attached = i < covered;
            let mut advance = gap;
            if !attached
                && (matches!(inner, Block::Heading { .. } | Block::Box { .. })
                    || block.pagination() != (false, false))
            {
                let capacity = self.bottom - self.top;
                let start = self.flow_start(&blocks[i..], self.width(), boxed, capacity);
                covered = i + start.count;
                let available = self.bottom - self.y - gap;
                if self.needs_break(gap + start.height)
                    || self.prefer_whole_callout(inner, available, capacity)
                {
                    self.new_page();
                    advance = 0.0;
                }
            }
            self.y += advance;
            if boxed {
                // Text padding is measured to the last descender. Allow the
                // unused trailing leading to occupy the bottom padding.
                let bottom = self.bottom;
                if i + 1 == blocks.len() {
                    self.bottom += self.leading_below(inner);
                }
                self.layout_block(inner, attached);
                self.bottom = bottom;
            } else {
                self.layout_top_level_block(inner, attached);
            }
            prev = Some(block);
        }
        prev
    }

    /// Compare the cost of a split background with the space saved here.
    /// A break is worth up to two body lines for a standalone callout.
    /// Only measure the whole box in that small window. An attached callout
    /// always honors the decision already made for its heading.
    fn prefer_whole_callout(&self, block: &Block, available: f32, capacity: f32) -> bool {
        let Block::Box { style, .. } = block else {
            return false;
        };
        let usable = available - 2.0 * (style.margin_y + style.padding_y);
        let budget = 2.0 * self.theme.font_size.body * self.theme.spacing.line_height;
        if self.y <= self.top || usable > budget + FIT_EPSILON {
            return false;
        }
        let full = self.measure_block(block, self.width());
        full > available + FIT_EPSILON && full <= capacity + FIT_EPSILON
    }

    /// The caller handles the gap before the group. Stop at a manual break
    /// or the first visible non-sticky block. If the chain itself cannot fit
    /// on a fresh page, drop the first link and reconsider the suffix later.
    fn flow_start(&self, blocks: &[Block], width: f32, boxed: bool, capacity: f32) -> Start {
        let mut start = Start::default();
        let mut prev = None;
        for (i, block) in blocks.iter().enumerate() {
            let inner = block.inner();
            if matches!(inner, Block::PageBreak) {
                if boxed {
                    continue;
                }
                break;
            }
            if prev.is_some() {
                start.height += self.flow_gap(prev, block, boxed);
            }
            let room = capacity - start.height;
            let (next, together) = block.pagination();
            let heading = matches!(inner, Block::Heading { .. });
            let sticky = heading || next || matches!(inner, Block::Spacer(_));
            let full = (sticky || together).then(|| self.measure_block(inner, width));
            let height = match full {
                Some(h) if h <= room + FIT_EPSILON => h,
                _ => self.min_start_height(inner, width, room),
            };
            start.height += height;
            if boxed && i + 1 == blocks.len() {
                start.height -= self.leading_below(inner);
            }
            start.count = i + 1;
            if start.height > capacity + FIT_EPSILON {
                let first = blocks[0].inner();
                let full = self.measure_block(first, width);
                let height = if full <= capacity + FIT_EPSILON {
                    full
                } else {
                    self.min_start_height(first, width, capacity)
                };
                return Start { height, count: 1 };
            }
            // Optional compatibility policy. Avoid measuring a whole section
            // in the default path, especially for large tables and lists.
            let fraction = self.theme.spacing.keep_together_max_fraction;
            if heading && fraction > 0.0 && !boxed {
                let end = blocks[i + 1..]
                    .iter()
                    .position(|b| matches!(b.inner(), Block::Heading { .. } | Block::PageBreak))
                    .map_or(blocks.len(), |j| i + 1 + j);
                let section = self.measure_blocks(&blocks[i..end], width);
                if section <= (self.bottom - self.top) * fraction
                    && section <= room + FIT_EPSILON
                    && end > i + 1
                {
                    start.height += section - height;
                    start.count = end;
                    break;
                }
            }
            if full.is_some_and(|h| h > room + FIT_EPSILON) || (!sticky && height > 0.0) {
                break;
            }
            prev = Some(block);
        }
        start
    }

    fn min_start_height(&self, block: &Block, width: f32, capacity: f32) -> f32 {
        let body = self.theme.font_size.body;
        let text = |inlines: &[_], size, bold, width| {
            let count = self.paragraph_lines(inlines, size, bold, false, width);
            kept_lines(0, count) as f32 * size * self.theme.spacing.line_height
        };
        match block {
            Block::Heading { level, content, .. } => {
                text(content, self.theme.font_size.heading(*level), true, width)
            }
            Block::Paragraph(inlines) => text(inlines, body, false, width),
            Block::Table(table) => self.table_start_height(table, width, capacity),
            Block::TaskList(items) => items.first().map_or(0.0, |item| {
                let checkbox = &self.theme.checkbox;
                text(
                    &item.content,
                    body,
                    false,
                    width - checkbox.size - checkbox.gap,
                )
                .max(checkbox.size)
            }),
            Block::BulletList(items) => items.first().map_or(0.0, |item| {
                text(item, body, false, width - self.theme.list.bullet_indent)
            }),
            Block::OrderedList { marker, items } => items.first().map_or(0.0, |item| {
                text(
                    item,
                    body,
                    false,
                    width - self.ordered_list_indent(*marker, items.len()),
                )
            }),
            Block::Box { style, content } => {
                let edges = 2.0 * (style.margin_y + style.padding_y);
                let inner = box_inner_width(style, width);
                let first = content
                    .iter()
                    .find(|b| !matches!(b.inner(), Block::PageBreak));
                let trim = first.map_or(0.0, |b| self.leading_above(b));
                let start = self.flow_start(content, inner, true, capacity - edges + trim);
                edges + start.height - trim
            }
            Block::Spacer(height) => *height,
            Block::PageBreak => 0.0,
            Block::Paginated { .. } => unreachable!("caller unwraps blocks"),
        }
    }
}
