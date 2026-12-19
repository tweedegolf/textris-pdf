//! Per-element presentation styles: how one table or one callout box looks.
//!
//! Unlike the document-wide [`Theme`](super::Theme) tokens, these are chosen per
//! element when it is added to the document. Define a set of styles up front and
//! pass one when adding a table or box.

use krilla::color::rgb;

use super::em;

/// Horizontal alignment of a column's cell content, including its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// Align lines to the left cell edge.
    #[default]
    Left,
    /// Center lines within the cell.
    Center,
    /// Align lines to the right cell edge.
    Right,
}

/// Vertical alignment of a cell's content within its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerticalAlign {
    /// Align the first line to the cell's top inset.
    #[default]
    Top,
    /// Center the content between the cell's insets.
    Middle,
    /// Align the last line to the cell's bottom inset.
    Bottom,
}

/// How a single column is sized within a [`ColumnWidths::Custom`] layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColumnWidth {
    /// Size the column to its content (its max-content width, clamped to fit).
    Auto,
    /// Take a share of the leftover space (after `Auto` and `Absolute` columns),
    /// proportional to this weight relative to the other fractional columns.
    Fraction(u32),
    /// A fixed width in points.
    Absolute(f32),
}

/// How a table's columns are sized.
#[derive(Debug, Clone, PartialEq)]
pub enum ColumnWidths {
    /// Size every column to its content (min/max-content, distributing slack).
    Auto,
    /// Label layout: a two-column table gets a 1:2 label/value split; any other
    /// column count is divided equally.
    Labels,
    /// Size each column explicitly. The `n`th entry sizes the `n`th column;
    /// columns past the end of the list fall back to [`ColumnWidth::Auto`].
    ///
    /// ```
    /// use textris_pdf::theme::{ColumnWidth, ColumnWidths};
    ///
    /// // Four columns: content-sized, a 3:7 fractional split, then a fixed 300pt.
    /// let widths = ColumnWidths::custom([
    ///     ColumnWidth::Auto,
    ///     ColumnWidth::Fraction(3),
    ///     ColumnWidth::Fraction(7),
    ///     ColumnWidth::Absolute(300.0),
    /// ]);
    /// ```
    Custom(Vec<ColumnWidth>),
}

impl ColumnWidths {
    /// Build a [`ColumnWidths::Custom`] from any iterator of [`ColumnWidth`].
    pub fn custom(widths: impl IntoIterator<Item = ColumnWidth>) -> Self {
        Self::Custom(widths.into_iter().collect())
    }
}

/// The presentation of a single table.
///
/// Build the common cases with [`TableStyle::data`] / [`TableStyle::label`],
/// then tweak individual fields:
///
/// ```
/// use textris_pdf::theme::TableStyle;
///
/// // A data table with the zebra striping turned off.
/// let plain = TableStyle { striped: false, ..TableStyle::data() };
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TableStyle {
    /// Optional per-row and per-column PDF styling.
    pub format: Option<Box<TableFormat>>,
    /// Treat the first row as a header, rendered in the header style. A header
    /// row is still omitted when its cells are all blank.
    pub header: bool,
    /// Render the header row in italics.
    pub header_italic: bool,
    /// Zebra-stripe alternating body rows with [`Palette::highlight`](super::Palette::highlight).
    pub striped: bool,
    /// Drop the left inset on the first column (a flush key column).
    pub flush_first_column: bool,
    /// How column widths are computed.
    pub columns: ColumnWidths,
    /// Per-column horizontal alignment. The `n`th entry aligns the `n`th
    /// column; columns past the end of the list fall back to [`Align::Left`].
    ///
    /// ```
    /// use textris_pdf::theme::{Align, TableStyle};
    ///
    /// // A data table with right-aligned amounts in the last of three columns.
    /// let amounts = TableStyle {
    ///     align: vec![Align::Left, Align::Left, Align::Right],
    ///     ..TableStyle::data()
    /// };
    /// ```
    pub align: Vec<Align>,
    /// Vertical alignment of cell content within its row, for rows taller than
    /// their own content (a row minimum height, or a cell next to a taller
    /// one). Defaults to [`VerticalAlign::Top`].
    ///
    /// ```
    /// use textris_pdf::theme::{TableStyle, VerticalAlign};
    ///
    /// // A data table whose cells center vertically in tall rows.
    /// let centered = TableStyle {
    ///     valign: VerticalAlign::Middle,
    ///     ..TableStyle::data()
    /// };
    /// ```
    pub valign: VerticalAlign,
    /// Font size for the table's cells, in points. `None` uses the theme's
    /// [body size](super::FontSizes::body).
    pub font_size: Option<f32>,
    /// Minimum height of a row's content area, in points. Rows still grow to fit
    /// taller content. `None` uses the theme's
    /// [`TableMetrics::row_min_height`](super::TableMetrics::row_min_height).
    pub row_min_height: Option<f32>,
    /// The [`Theme::table_styles`](super::Theme::table_styles) entry this
    /// style was selected from in Markdown, if any.
    pub name: Option<String>,
}

impl TableStyle {
    /// A data table: italic header row, zebra-striped body rows, content-sized
    /// columns.
    pub fn data() -> Self {
        Self {
            format: None,
            header: true,
            header_italic: true,
            striped: true,
            flush_first_column: false,
            columns: ColumnWidths::Auto,
            align: Vec::new(),
            valign: VerticalAlign::Top,
            font_size: None,
            row_min_height: None,
            name: None,
        }
    }

    /// A label table: no header, a flush left label column, and a 1:2
    /// label/value column split. Use [`Cell::FillIn`](crate::model::Cell) (via
    /// the builder's `fill_in()` helper) for value cells that should render as
    /// a blank line to fill in.
    pub fn label() -> Self {
        Self {
            format: None,
            header: false,
            header_italic: false,
            striped: false,
            flush_first_column: true,
            columns: ColumnWidths::Labels,
            align: Vec::new(),
            valign: VerticalAlign::Top,
            font_size: None,
            row_min_height: None,
            name: None,
        }
    }
}

impl Default for TableStyle {
    fn default() -> Self {
        Self::data()
    }
}

/// The presentation of a boxed callout.
///
/// A box draws its child blocks on a filled background, with `padding` between the
/// background edge and the content and `margin` between the background edge and
/// the surrounding blocks. Build the common case with [`BoxStyle::callout`], then
/// tweak individual fields:
///
/// ```
/// use textris_pdf::{Color, theme::BoxStyle};
///
/// // A callout tinted blue instead of grey.
/// let note = BoxStyle {
///     background: Color::new(0xEE, 0xF4, 0xFF),
///     ..BoxStyle::callout()
/// };
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxStyle {
    /// Background fill drawn behind the box's content.
    pub background: rgb::Color,
    /// Horizontal space between the background edge and the content.
    pub padding_x: f32,
    /// Vertical space between the background edge and the content.
    pub padding_y: f32,
    /// Horizontal space between the surrounding content edge and the background,
    /// inset on both sides.
    pub margin_x: f32,
    /// Vertical space reserved above and below the background.
    pub margin_y: f32,
}

impl BoxStyle {
    /// A grey callout box, suited to highlighted notes and warnings.
    pub fn callout() -> Self {
        Self {
            background: rgb::Color::new(0xEC, 0xEC, 0xEC),
            padding_x: em(1.0),
            padding_y: em(1.0),
            margin_x: 0.0,
            margin_y: 0.0,
        }
    }
}

impl Default for BoxStyle {
    fn default() -> Self {
        Self::callout()
    }
}

/// A named style for a heading, paragraph, list or quote, selected in Markdown
/// with a `{ style = "name" }` attribute line (see
/// [`Theme::block_styles`](super::Theme::block_styles)). It sets the gaps
/// around the block, draws rules above and below it, and can restyle the text
/// of a heading or paragraph.
///
/// Decorations move with their block. Explicit outer spacing replaces
/// the usual paragraph or heading gap.
///
/// ```
/// use textris_pdf::{Color, theme::{Align, BlockStyle, Rule, TextStyle}};
///
/// // A large title under a thick rule.
/// let title = BlockStyle {
///     text: Some(TextStyle::Custom { size: 24.0, bold: true, align: Align::Left }),
///     rule_above: Some(Rule::solid(2.0, Color::new(0, 0, 0))),
///     rule_gap_above: Some(20.0),
///     ..BlockStyle::default()
/// };
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockStyle {
    /// Change typography while keeping the semantic level in the outline.
    /// A heading preset also selects that preset’s width and left rule.
    pub text: Option<super::TextStyle>,
    /// Display a numbered heading with custom affixes, keeping references numeric.
    pub numbering: Option<Numbering>,
    /// Override this heading's title in running headers and footers.
    pub running_title: Option<String>,
    /// Drop bold and italic from the text of a heading or paragraph.
    pub plain: bool,
    /// The gap above the block.
    pub space_above: Option<f32>,
    /// A rule above the block.
    pub rule_above: Option<Rule>,
    /// The gap between the rule above and the block.
    pub rule_gap_above: Option<f32>,
    /// The gap between the block and the rule below.
    pub rule_gap_below: Option<f32>,
    /// A rule below the block.
    pub rule_below: Option<Rule>,
    /// The gap below the block.
    pub space_below: Option<f32>,
}

impl BlockStyle {
    pub(crate) fn above(&self) -> f32 {
        self.space_above.unwrap_or_default() + self.rule_gap_above.unwrap_or_default()
    }

    pub(crate) fn below(&self) -> f32 {
        self.space_below.unwrap_or_default() + self.rule_gap_below.unwrap_or_default()
    }
}

/// Presentation of a section number, e.g. `Deel 1` or `B1 - 2.3`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Numbering {
    pub prefix: String,
    pub suffix: String,
    /// Start a new numbering sequence at this heading level.
    pub restart: bool,
}

/// A decorative rule. Dotted rules use a dash and gap proportional to the stroke.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub width: f32,
    pub color: rgb::Color,
    pub dotted: bool,
}

impl Rule {
    pub fn solid(width: f32, color: rgb::Color) -> Self {
        Self {
            width,
            color,
            dotted: false,
        }
    }
}

/// Borders are painted inside the layout pass as artifacts. For a shared
/// edge, specify a border on only one of the neighbouring cells.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Borders {
    pub top: Option<Rule>,
    pub bottom: Option<Rule>,
    pub left: Option<Rule>,
    pub right: Option<Rule>,
}

/// PDF presentation of a column, independent of its textual content.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CellStyle {
    pub background: Option<rgb::Color>,
    pub color: Option<rgb::Color>,
    pub borders: Borders,
    pub align: Option<Align>,
    pub font_size: Option<f32>,
    pub inset_x: Option<f32>,
    /// Enable one OpenType feature in this column, e.g. `Some(*b"tnum")`
    /// for tabular figures or `Some(*b"ss09")` for a stylistic set.
    pub font_feature: Option<[u8; 4]>,
    /// Raise the numerator and lower the denominator of numeric fractions
    /// written with a fraction slash (e.g. `17⁄20`). Ordinary slashes stay literal.
    pub fractions: bool,
    /// Shorten overflowing text with an ellipsis after this many lines.
    /// The full value stays available to assistive technology. Zero disables it.
    pub max_lines: Option<u8>,
    /// Split a blank field into equally spaced writing boxes.
    pub subdivisions: Option<(u8, Rule)>,
    /// A horizontal rule through the center, for blank cells beside a label.
    pub center_rule: Option<Rule>,
}

/// Row-wide defaults plus optional individual column treatments.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowFormat {
    pub font_size: Option<f32>,
    pub bold: bool,
    /// Override the table's default header/body slant.
    pub italic: Option<bool>,
    pub valign: Option<VerticalAlign>,
    pub min_height: Option<f32>,
    /// Exact PDF row height including both insets. Content that cannot fit
    /// produces a diagnostic in layout and an error when rendering.
    pub height: Option<f32>,
    pub inset_y: Option<f32>,
    pub borders: Borders,
    pub separators: Option<Rule>,
    pub cells: Vec<CellStyle>,
}

/// Optional presentation for forms and ruled tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableFormat {
    /// Keep explicitly sized and fractional columns independent of cell
    /// content. Long words wrap within their share. Auto columns still
    /// measure their content.
    pub fixed_layout: bool,
    pub header: RowFormat,
    pub body: RowFormat,
    pub inset_x: Option<f32>,
    /// Stripe the second, fourth, ... body rows instead of the first, third, ...
    pub stripe_even: bool,
}
