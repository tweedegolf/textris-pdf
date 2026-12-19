//! Flowing text: tokenizing inlines into shaped words, greedy line breaking,
//! and emitting lines of merged same-style runs.
//!
//! Where a line may break follows the Unicode line breaking algorithm
//! (UAX #14), and a word too wide for a line splits between grapheme clusters
//! (UAX #29).

use std::sync::Arc;

use krilla::{color::rgb, text::KrillaGlyph};
use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    fonts::Style,
    layout::{Element, Engine, FIT_EPSILON, LayoutResult, Tagging, TextElement},
    model::Inline,
    theme::Align,
};

/// What a [`Word`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WordKind {
    /// A shaped run of glyphs.
    Text,
    /// A numeric fraction shaped as three runs. The offset is in UTF-8 bytes.
    Fraction { slash: usize },
    /// A zero-width marker for a hard line break (`'\n'`): [`Engine::wrap`]
    /// ends the current line here and the marker itself is never drawn.
    HardBreak,
    /// A glyph-less inline fill-in line of `width` points, participating in
    /// line breaking as an atomic word but drawn as a baseline stroke by
    /// [`Engine::draw_line`].
    FillIn { constrained: bool },
}

/// A shaped word plus its measured width, the atomic unit of line breaking.
#[derive(Debug, Clone)]
pub(super) struct Word {
    pub(super) style: Style,
    feature: Option<[u8; 4]>,
    pub(super) color: Option<rgb::Color>,
    pub(super) text: String,
    pub(super) glyphs: Arc<[KrillaGlyph]>,
    pub(super) width: f32,
    pub(super) kind: WordKind,
    /// The style of the whitespace separating this word from the one before
    /// it, if any: drawn as a single space of that style unless the word
    /// starts a line. The space belongs to the run it was typed in, so the
    /// one before `code` in "a `code`" is as wide as the one after it.
    pub(super) space_before: Option<Style>,
    /// Whether a line may break before this word. A word without it continues
    /// the previous one (the `,` after a `**bold**` run, or the `!` in
    /// `Bonjour !`): the two only break apart when they cannot share a line.
    /// A break needs no whitespace: `well-` and `known` are two words.
    pub(super) break_before: bool,
}

/// Stands in for a fill-in line when finding break opportunities. A letter, so
/// the line stays glued to adjoining text and punctuation like a word would.
const FILL_IN_STAND_IN: char = 'x';

impl Word {
    /// A glyph-less marker word (a hard break or a fill-in line).
    fn marker(kind: WordKind, color: Option<rgb::Color>, width: f32) -> Self {
        Self {
            style: Style::Regular,
            feature: None,
            color,
            text: String::new(),
            glyphs: Vec::new().into(),
            width,
            kind,
            space_before: None,
            break_before: false,
        }
    }
}

/// Text, font size and baseline shift for a diagonal fraction. Use the same
/// geometry for measuring and painting, even with partial OpenType support.
fn fraction_parts(text: &str, slash: usize, size: f32) -> [(&str, f32, f32); 3] {
    [
        (&text[..slash], size * 0.65, -size * 0.35),
        ("⁄", size, 0.),
        (&text[slash + '⁄'.len_utf8()..], size * 0.65, size * 0.12),
    ]
}

/// A soft hyphen: an invisible break opportunity inside a word, drawn as a
/// hyphen only where a line breaks at it.
const SOFT_HYPHEN: char = '\u{AD}';

/// Whether `word` ends in a soft hyphen, to be drawn if a line ends there.
fn ends_in_soft_hyphen(word: &Word) -> bool {
    word.kind == WordKind::Text && word.text.ends_with(SOFT_HYPHEN)
}

/// Whitespace that separates words and collapses into a single space: the
/// ASCII space, tabs and line separators. Every other Unicode space (em, thin,
/// no-break, …) is typographic and keeps its own width inside a word.
pub(crate) fn collapses(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// These code points cannot appear in PDF/A Unicode mappings.
pub(crate) fn invalid_pdf_char(c: char) -> bool {
    matches!(c, '\0' | '\u{feff}' | '\u{fffe}')
}

/// How many lines of a paragraph of `count` lines must share a page with
/// line `index`, counting itself, for a page break before it to leave no
/// orphan (a first line alone at the bottom of a page) or widow (a last line
/// alone at the top of one): at least two lines stay together on either side
/// of a break, which keeps a paragraph of up to three lines whole.
pub(super) fn kept_lines(index: usize, count: usize) -> usize {
    match index {
        0 if count <= 3 => count,
        0 => 2,
        _ if index + 2 == count => 2,
        _ => 1,
    }
}

/// Split a line into the pieces drawn as one: maximal runs of text in one
/// style and color (spaces included), and each fill-in line by itself.
fn runs(line: &[Word]) -> impl Iterator<Item = &[Word]> {
    line.chunk_by(|a, b| {
        a.kind == WordKind::Text
            && b.kind == WordKind::Text
            && a.style == b.style
            && a.feature == b.feature
            && a.color == b.color
            && b.space_before.is_none_or(|space| space == b.style)
    })
}

/// Append `glyphs` to `out`, shifting their text ranges so they point into a
/// merged string whose relevant piece starts at byte `offset`.
fn append_glyphs(out: &mut Vec<KrillaGlyph>, glyphs: &[KrillaGlyph], offset: usize) {
    for glyph in glyphs {
        let mut glyph = glyph.clone();
        glyph.text_range = glyph.text_range.start + offset..glyph.text_range.end + offset;
        out.push(glyph);
    }
}

impl Engine<'_> {
    pub(super) fn baseline_offset(&self, size: f32) -> f32 {
        if self.theme.spacing.trim_leading {
            self.fonts.cap_height(Style::Regular, size)
        } else {
            self.fonts.ascent(Style::Regular, size)
        }
    }

    pub(super) fn text_height(&self, lines: usize, size: f32) -> f32 {
        let advance = size * self.theme.spacing.line_height;
        if lines > 0 && self.theme.spacing.trim_leading {
            self.baseline_offset(size) + (lines - 1) as f32 * advance
        } else {
            lines as f32 * advance
        }
    }

    /// Draw measured lines, returning the first line's position for bookmarks.
    pub(super) fn layout_paragraph(
        &mut self,
        lines: &[Vec<Word>],
        size: f32,
        align: Align,
        color: rgb::Color,
    ) -> LayoutResult<(usize, f32)> {
        self.ensure(self.text_height(kept_lines(0, lines.len()), size))?;
        let start = (self.pages.len() - 1, self.y);
        let line_h = size * self.theme.spacing.line_height;
        let content_left = self.left;
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                self.ensure(self.text_height(kept_lines(index, lines.len()), size))?;
            }
            let top = self.y;
            let x = match align {
                Align::Left => content_left,
                Align::Center => content_left + (self.width() - self.line_width(line, size)) / 2.0,
                Align::Right => self.right - self.line_width(line, size),
            };
            self.draw_line(line, x, top, size, color)?;
            self.y += if index + 1 == lines.len() {
                self.text_height(1, size)
            } else {
                line_h
            };
        }
        Ok(start)
    }

    /// Draw `text` on one line from `x`, in `style` where its face has the
    /// glyphs and a fallback face where it does not.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_text(
        &mut self,
        style: Style,
        text: &str,
        mut x: f32,
        baseline: f32,
        size: f32,
        color: rgb::Color,
        tag: Tagging,
    ) -> LayoutResult {
        for (style, range) in self.fonts.split(style, text) {
            let text = &text[range];
            let shaped = self.fonts.shape(style, text);
            let width = shaped.width(size);
            self.push(Element::Text(TextElement {
                actual_text: None,
                x,
                baseline,
                size,
                color,
                style,
                glyphs: shaped.glyphs,
                text: text.to_string(),
                tag,
            }))?;
            x += width;
        }
        Ok(())
    }

    /// The width of the space drawn before `word` when it does not start a
    /// line.
    pub(super) fn space_width(&self, word: &Word, size: f32) -> f32 {
        word.space_before
            .map_or(0.0, |style| self.fonts.space_width(style, size))
    }

    /// The width of `words` on one line with every word shaped by itself: what
    /// line breaking budgets for, and never less than the
    /// [`line_width`](Self::line_width) they are drawn at.
    pub(super) fn words_width(&self, words: &[Word], size: f32) -> f32 {
        let mut width = 0.0;
        for (i, word) in words.iter().enumerate() {
            if i > 0 {
                width += self.space_width(word, size);
            }
            width += word.width;
        }
        width
    }

    /// The width one line of words is drawn at by
    /// [`draw_line`](Self::draw_line).
    pub(super) fn line_width(&self, line: &[Word], size: f32) -> f32 {
        let mut width = 0.0;
        for (i, run) in runs(line).enumerate() {
            if i > 0 {
                width += self.space_width(&run[0], size);
            }
            width += match run {
                [word] => word.width,
                _ => self.merge_run(run, size).2,
            };
        }
        width
    }

    pub(super) fn format_fractions(&self, words: &mut [Word], size: f32) {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        for word in words {
            if let Some((n, d)) = word.text.split_once('⁄')
                && digits(n)
                && digits(d)
            {
                let slash = n.len();
                word.kind = WordKind::Fraction { slash };
                word.width = fraction_parts(&word.text, slash, size)
                    .into_iter()
                    .map(|(text, font_size, _)| {
                        self.fonts
                            .shape_with_feature(word.style, text, word.feature)
                            .width(font_size)
                    })
                    .sum();
            }
        }
    }

    /// Emit one line of words starting at `(x_left, top)`, merging consecutive
    /// same-style, same-color words into a single text element.
    pub(super) fn draw_line(
        &mut self,
        line: &[Word],
        x_left: f32,
        top: f32,
        size: f32,
        color: rgb::Color,
    ) -> LayoutResult {
        let baseline = top + self.baseline_offset(size);
        let mut x = x_left;
        for (i, run) in runs(line).enumerate() {
            if i > 0 {
                x += self.space_width(&run[0], size);
            }
            let run_color = run[0].color.unwrap_or(color);
            if let WordKind::Fraction { slash } = run[0].kind {
                let word = &run[0];
                let mut actual = Some(word.text.clone());
                for (part, size, offset) in fraction_parts(&word.text, slash, size) {
                    let shaped = self
                        .fonts
                        .shape_with_feature(word.style, part, word.feature);
                    let width = shaped.width(size);
                    self.push(Element::Text(TextElement {
                        actual_text: Some(actual.take().unwrap_or_default()),
                        x,
                        baseline: baseline + offset,
                        size,
                        color: run_color,
                        style: word.style,
                        glyphs: shaped.glyphs,
                        text: part.into(),
                        tag: self.current_tag,
                    }))?;
                    x += width;
                }
                continue;
            }
            // A fill-in line draws a baseline stroke rather than glyphs.
            if let WordKind::FillIn { constrained } = run[0].kind {
                if constrained {
                    self.warnings.insert(crate::Warning::FillInConstrained);
                }
                let width = run[0].width;
                self.push(Element::Stroke {
                    actual_text: None,
                    dotted: false,
                    points: vec![(x, baseline), (x + width, baseline)],
                    width: 0.7,
                    color: run_color,
                    closed: false,
                })?;
                x += width;
                continue;
            }
            let (text, glyphs, width) = self.merge_run(run, size);
            self.push(Element::Text(TextElement {
                actual_text: None,
                x,
                baseline,
                size,
                color: run_color,
                style: run[0].style,
                glyphs,
                text,
                tag: self.current_tag,
            }))?;
            x += width;
        }
        Ok(())
    }

    /// Join same-style words into one text + glyph sequence, with a space
    /// between each pair that whitespace separates. The text is shaped as a
    /// whole, so kerning and ligatures apply across its words. Should that
    /// come out wider than the words shaped apart, which is what line
    /// breaking budgeted for, the words' own glyphs are joined instead.
    fn merge_run(&self, words: &[Word], size: f32) -> (String, Arc<[KrillaGlyph]>, f32) {
        if let [word] = words {
            return (word.text.clone(), word.glyphs.clone(), word.width);
        }
        let style = words[0].style;
        let mut text = String::new();
        for (i, word) in words.iter().enumerate() {
            if i > 0 && word.space_before.is_some() {
                text.push(' ');
            }
            text.push_str(&word.text);
        }
        let apart = self.words_width(words, size);
        let whole = self
            .fonts
            .shape_with_feature(style, &text, words[0].feature);
        if whole.width(size) <= apart + FIT_EPSILON {
            return (text, whole.glyphs.clone(), whole.width(size));
        }

        let space = self.fonts.shape(style, " ");
        let mut glyphs = Vec::new();
        let mut offset = 0;
        for (i, word) in words.iter().enumerate() {
            if i > 0 && word.space_before.is_some() {
                append_glyphs(&mut glyphs, &space.glyphs, offset);
                offset += 1;
            }
            append_glyphs(&mut glyphs, &word.glyphs, offset);
            offset += word.text.len();
        }
        (text, glyphs.into(), apart)
    }

    /// Shape the inlines into [`Word`]s: the pieces between whitespace, line
    /// break opportunities and run boundaries. Newlines become hard-break
    /// markers, honored by [`wrap`](Self::wrap); all other collapsible
    /// whitespace (tabs, `\r`, …) separates words like a space. Typographic
    /// spaces (no-break, em, thin, …) stay inside their word at their own
    /// width. A word is split further only where a fallback face takes over
    /// for characters the face of its style lacks. Break opportunities are found across the whole
    /// text, so a run boundary by itself neither spaces nor breaks:
    /// `**bold**,` stays together.
    pub(super) fn tokenize(
        &self,
        inlines: &[Inline],
        base_bold: bool,
        base_italic: bool,
        size: f32,
    ) -> Vec<Word> {
        self.tokenize_with_feature(inlines, base_bold, base_italic, size, None)
    }

    pub(super) fn tokenize_with_feature(
        &self,
        inlines: &[Inline],
        base_bold: bool,
        base_italic: bool,
        size: f32,
        feature: Option<[u8; 4]>,
    ) -> Vec<Word> {
        // The text of all runs, with the byte offset each run ends at.
        let mut text = String::new();
        let mut run_ends = Vec::with_capacity(inlines.len());
        for inline in inlines {
            match inline.fill_in {
                Some(_) => text.push(FILL_IN_STAND_IN),
                None => text.extend(inline.text.chars().filter(|&c| {
                    if invalid_pdf_char(c) {
                        self.removed_char.set(true);
                        false
                    } else {
                        true
                    }
                })),
            }
            run_ends.push(text.len());
        }

        let mut words = Vec::new();
        // The style of the first whitespace since the last word, if any.
        let mut space = None;
        let mut run = 0;
        let mut start = 0;
        for (end, opportunity) in linebreaks(&text) {
            // Only the first word of each unbreakable segment may start a line.
            let mut first = true;
            let mut add = |mut word: Word, space: &mut Option<Style>| {
                word.space_before = space.take();
                word.break_before = std::mem::take(&mut first);
                words.push(word);
            };
            while start < end {
                while run_ends[run] <= start {
                    run += 1;
                }
                let inline = &inlines[run];
                let piece_end = end.min(run_ends[run]);
                let color = inline.color.map(|c| c.resolve(&self.theme.palette));
                if let Some(length) = inline.fill_in {
                    // An atomic blank, not text to be tokenized.
                    add(
                        Word::marker(WordKind::FillIn { constrained: false }, color, length),
                        &mut space,
                    );
                } else {
                    let style = inline.resolve_style(base_bold, base_italic);
                    for (i, token) in text[start..piece_end].split(collapses).enumerate() {
                        if i > 0 {
                            space.get_or_insert(style);
                        }
                        // One word per face: a character the style's face
                        // lacks is drawn from a fallback face.
                        for (face, piece) in self.fonts.split(style, token) {
                            if !piece.is_empty() {
                                add(
                                    self.shape_word(face, color, &token[piece], size, feature),
                                    &mut space,
                                );
                            }
                        }
                    }
                }
                start = piece_end;
            }
            // The end of the text is a mandatory break too, but not a line.
            if opportunity == BreakOpportunity::Mandatory && text[..end].ends_with('\n') {
                words.push(Word::marker(WordKind::HardBreak, None, 0.0));
                space = None;
            }
        }
        words
    }

    /// Greedy line breaking: pack words until the next one would overflow,
    /// only breaking before a word that allows it. An unbreakable group wider
    /// than `max_width` breaks wherever it overflows: between its words, and
    /// within a word that is too wide by itself, between grapheme clusters.
    /// Hard-break markers end the current line unconditionally (two in a row
    /// yield an empty line). A line that ends at a soft hyphen draws it as a
    /// hyphen, which the line has room for.
    pub(super) fn wrap(&self, words: Vec<Word>, max_width: f32, size: f32) -> Vec<Vec<Word>> {
        // The units a line may not break inside.
        let mut units: Vec<Vec<Word>> = Vec::new();
        let mut words = words
            .into_iter()
            .map(|mut word| {
                if let WordKind::FillIn { constrained } = &mut word.kind {
                    let width = word.width.max(0.).min(max_width.max(0.));
                    *constrained = width != word.width;
                    word.width = width;
                }
                word
            })
            .peekable();
        while let Some(word) = words.next() {
            let mut group = vec![word];
            if group[0].kind != WordKind::HardBreak {
                while let Some(next) =
                    words.next_if(|w| w.kind != WordKind::HardBreak && !w.break_before)
                {
                    group.push(next);
                }
            }
            if self.words_width(&group, size) <= max_width + FIT_EPSILON {
                units.push(group);
                continue;
            }
            for word in group {
                // Over-wide fractions fall back to ordinary text fragments.
                if word.width > max_width + FIT_EPSILON
                    && matches!(word.kind, WordKind::Text | WordKind::Fraction { .. })
                {
                    units.extend(
                        self.break_word(&word, max_width, size)
                            .into_iter()
                            .map(|fragment| vec![fragment]),
                    );
                } else {
                    units.push(vec![word]);
                }
            }
        }

        let mut lines: Vec<Vec<Word>> = Vec::new();
        let mut line: Vec<Word> = Vec::new();
        let mut width = 0.0;

        for unit in units {
            if unit[0].kind == WordKind::HardBreak {
                lines.push(std::mem::take(&mut line));
                width = 0.0;
                continue;
            }
            let unit_width = self.words_width(&unit, size);
            let space = if line.is_empty() {
                0.0
            } else {
                self.space_width(&unit[0], size)
            };
            // A unit ending in a soft hyphen only fits with room for the
            // hyphen it gets should the line end there.
            let hyphen = match unit.last() {
                Some(last) if ends_in_soft_hyphen(last) => {
                    self.fonts.measure(last.style, "-", size)
                }
                _ => 0.0,
            };
            if !line.is_empty() && width + space + unit_width + hyphen > max_width + FIT_EPSILON {
                if let Some(last) = line.last_mut().filter(|last| ends_in_soft_hyphen(last)) {
                    let text = last.text.trim_end_matches(SOFT_HYPHEN).to_owned() + "-";
                    *last = Word {
                        space_before: last.space_before,
                        break_before: last.break_before,
                        ..self.shape_word(last.style, last.color, &text, size, last.feature)
                    };
                }
                lines.push(std::mem::take(&mut line));
                width = unit_width;
            } else {
                width += space + unit_width;
            }
            line.extend(unit);
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.is_empty() {
            lines.push(Vec::new());
        }
        lines
    }

    /// Shorten the last visible line at a grapheme boundary. If the
    /// ellipsis itself cannot fit, keep the full content for diagnostics.
    pub(super) fn ellipsize(
        &self,
        lines: &mut Vec<Vec<Word>>,
        limit: usize,
        width: f32,
        size: f32,
    ) -> bool {
        if limit == 0 || lines.len() <= limit {
            return false;
        }
        let line = &mut lines[limit - 1];
        let (style, color) = line
            .last()
            .map_or((Style::Regular, None), |w| (w.style, w.color));
        let ellipsis = self.shape_word(style, color, "…", size, None);
        let room = width - ellipsis.width;
        if room < 0. {
            return false;
        }
        while self.words_width(line, size) > room + FIT_EPSILON {
            let Some(word) = line.pop() else {
                break;
            };
            let gap = if line.is_empty() {
                0.
            } else {
                self.space_width(&word, size)
            };
            let remaining = room - self.words_width(line, size) - gap;
            if remaining > 0. && !word.text.is_empty() {
                let ends: Vec<_> = word
                    .text
                    .grapheme_indices(true)
                    .map(|(i, g)| i + g.len())
                    .collect();
                let count = ends.partition_point(|&end| {
                    self.fonts
                        .shape_with_feature(word.style, &word.text[..end], word.feature)
                        .width(size)
                        <= remaining
                });
                if count > 0 {
                    let mut prefix = self.shape_word(
                        word.style,
                        word.color,
                        &word.text[..ends[count - 1]],
                        size,
                        word.feature,
                    );
                    prefix.space_before = word.space_before;
                    line.push(prefix);
                }
                break;
            }
        }
        line.push(ellipsis);
        lines.truncate(limit);
        true
    }

    /// Break an over-wide word into re-shaped fragments of whole grapheme
    /// clusters; a single cluster wider than `max_width` is emitted on its
    /// own. Only the first fragment keeps the word's space before it.
    fn break_word(&self, word: &Word, max_width: f32, size: f32) -> Vec<Word> {
        // The byte offset each grapheme cluster ends at, and the width of the
        // word up to there. A fragment shaped by itself may differ a little
        // (a split ligature, lost kerning), so these only say where to try.
        let mut glyphs = word.glyphs.iter().peekable();
        let mut width = 0.0;
        let ends: Vec<(usize, f32)> = word
            .text
            .grapheme_indices(true)
            .map(|(index, grapheme)| {
                let end = index + grapheme.len();
                while let Some(glyph) = glyphs.next_if(|glyph| glyph.text_range.start < end) {
                    width += glyph.x_advance * size;
                }
                (end, width)
            })
            .collect();

        let mut fragments: Vec<Word> = Vec::new();
        let (mut first, mut start, mut start_width) = (0, 0, 0.0);
        while first < ends.len() {
            // The clusters that should fit; then fewer until they really do,
            // or more while they still do.
            let budget = start_width + max_width + FIT_EPSILON;
            let estimate = ends[first..]
                .partition_point(|&(_, width)| width <= budget)
                .max(1);
            let fitting = |count: usize| {
                let text = &word.text[start..ends[first + count - 1].0];
                let fragment = self.shape_word(word.style, word.color, text, size, word.feature);
                (count == 1 || fragment.width <= max_width + FIT_EPSILON).then_some(fragment)
            };
            let mut count = estimate;
            let mut fragment = loop {
                match fitting(count) {
                    Some(fragment) => break fragment,
                    None => count -= 1,
                }
            };
            if count == estimate {
                while first + count < ends.len()
                    && let Some(longer) = fitting(count + 1)
                {
                    fragment = longer;
                    count += 1;
                }
            }
            fragments.push(Word {
                space_before: word.space_before.filter(|_| fragments.is_empty()),
                break_before: true,
                ..fragment
            });
            first += count;
            (start, start_width) = ends[first - 1];
        }
        fragments
    }

    /// Shape a piece of text into a [`Word`] at the given size, to be placed
    /// by its caller: it neither follows a space nor allows a break.
    fn shape_word(
        &self,
        style: Style,
        color: Option<rgb::Color>,
        text: &str,
        size: f32,
        feature: Option<[u8; 4]>,
    ) -> Word {
        let shaped = self.fonts.shape_with_feature(style, text, feature);
        Word {
            feature,
            style,
            color,
            text: text.to_string(),
            width: shaped.width(size),
            glyphs: shaped.glyphs,
            kind: WordKind::Text,
            space_before: None,
            break_before: false,
        }
    }
}
