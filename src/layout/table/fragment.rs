//! Split a measured row into page fragments. This module has no page,
//! tagging or drawing state. Each column advances at its own line height.

use super::{FIT_EPSILON, Row, Word};

pub(super) struct Fragment<'a> {
    pub lines: Vec<&'a [Vec<Word>]>,
    pub height: f32,
    pub first: bool,
    pub last: bool,
}

impl<'a> Fragment<'a> {
    pub fn whole(row: &'a Row) -> Self {
        Self {
            lines: row.content.iter().map(|c| c.lines.as_slice()).collect(),
            height: row.height,
            first: true,
            last: true,
        }
    }
}

pub(super) struct Cursor<'a> {
    row: &'a Row<'a>,
    offsets: Vec<usize>,
    minimum: f32,
    first: bool,
}

impl<'a> Cursor<'a> {
    pub fn new(row: &'a Row) -> Self {
        Self {
            row,
            offsets: vec![0; row.content.len()],
            minimum: row.minimum,
            first: true,
        }
    }

    pub fn take(&mut self, available: f32) -> Fragment<'a> {
        let room = (available - self.row.padding).max(0.);
        let mut height = self.minimum.min(room);
        let mut lines = Vec::with_capacity(self.offsets.len());
        let mut finished = true;
        for (cell, offset) in self.row.content.iter().zip(&mut self.offsets) {
            let start = *offset;
            // Keep making progress even on pages too short for one line.
            while *offset < cell.lines.len() {
                let need = cell.first_height + (*offset - start) as f32 * cell.advance;
                if *offset > start && need > room + FIT_EPSILON {
                    break;
                }
                height = height.max(need);
                *offset += 1;
            }
            lines.push(&cell.lines[start..*offset]);
            finished &= *offset == cell.lines.len();
        }
        let previous = self.minimum;
        self.minimum = (self.minimum - height).max(0.);
        // If even a blank page has no usable space, abandon only the padding.
        let last = finished && (self.minimum <= FIT_EPSILON || self.minimum >= previous);
        Fragment {
            lines,
            height: height + self.row.padding,
            first: std::mem::take(&mut self.first),
            last,
        }
    }
}
