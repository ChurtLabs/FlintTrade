//! Chart drawings and the saved-drawing format.
//!
//! The terminal saves a chart's drawings per instrument as a versioned
//! envelope, `{"version": 1, "drawings": [...]}` ([`DrawingSet`]). Each
//! drawing is tagged by `kind` ([`DrawingKind`]) and anchored at points in
//! time (whole Unix seconds) and price ([`Decimal`]). Its style is codes and
//! numbers: an RGB colour ([`Rgb`], written `#rrggbb`), a line width of 1 to
//! 4 and a line-style code.
//!
//! Three ways in:
//!
//! - [`parse_set`] reads a saved envelope strictly: an unknown kind, colour,
//!   width or style, or a version other than [`DRAWINGS_VERSION`], fails
//!   closed with its [`Fault`] code.
//! - [`normalise`] reads whatever is stored the way the terminal does today,
//!   dropping each drawing it cannot read and filling a partial style from
//!   the kind's defaults, and reports what it dropped.
//! - [`validate`] checks the rules a drawing must keep once read: anchors in
//!   the time range, the right number of points, Elliott waves in time
//!   order, and a position's entry between its target and stop.

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::contract::{
    ContractError, Fault, decimal_from_f64, fault_error, price, price_opt, seconds, time_in_range,
};

/// The saved-drawing format version this build writes and reads.
pub const DRAWINGS_VERSION: u32 = 1;

contract_codes! {
    /// What a drawing is.
    DrawingKind, UnknownDrawingKind {
        /// A horizontal line at a price.
        HLine => "hline",
        /// A vertical line at a time.
        VLine => "vline",
        /// A line between two points.
        Trendline => "trendline",
        /// A line from one point through another, onwards.
        Ray => "ray",
        /// A line through two points, both ways.
        ExtendedLine => "extended_line",
        /// Two parallel lines: a base line and a third point for the width.
        ParallelChannel => "parallel_channel",
        /// Fibonacci retracement between two points.
        Fib => "fib",
        /// Fibonacci extension over three points.
        FibExtension => "fib_extension",
        /// A long position: entry, target and stop.
        LongPosition => "long_position",
        /// A short position: entry, target and stop.
        ShortPosition => "short_position",
        /// A rectangle between two corners.
        Rect => "rect",
        /// A circle from centre to edge.
        Circle => "circle",
        /// A freehand stroke.
        Brush => "brush",
        /// An Elliott impulse wave, points 0 to 5.
        ElliottImpulse => "elliott_impulse",
        /// An Elliott corrective wave, points 0, A, B and C.
        ElliottCorrection => "elliott_correction",
        /// A price and bar-count measurement between two points.
        Measure => "measure",
        /// A text note at a point.
        Text => "text",
        /// A callout at a point.
        Callout => "callout",
        /// A price label at a point.
        PriceLabel => "price_label",
    }
}

contract_codes! {
    /// How a drawing's lines are dashed.
    LineStyle, UnknownLineStyle {
        /// Solid.
        Solid => "solid",
        /// Dotted.
        Dotted => "dotted",
        /// Dashed.
        Dashed => "dashed",
    }
}

impl LineStyle {
    /// The chart library's numeric line-style code.
    #[must_use]
    pub const fn chart_code(self) -> u8 {
        match self {
            Self::Solid => 0,
            Self::Dotted => 1,
            Self::Dashed => 2,
        }
    }
}

/// An RGB colour, written `#rrggbb` in lower case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red, 0 to 255.
    pub r: u8,
    /// Green, 0 to 255.
    pub g: u8,
    /// Blue, 0 to 255.
    pub b: u8,
}

impl Rgb {
    /// A colour from its channels.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Reads `#rrggbb`, in either case.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
        Some(Self::new(channel(0)?, channel(2)?, channel(4)?))
    }

    /// Writes `#rrggbb` in lower case.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text).ok_or_else(|| fault_error(Fault::InvalidColour, text))
    }
}

/// A line width of 1 to 4 pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineWidth(u8);

impl LineWidth {
    /// A width of 1 to 4, or `None`.
    #[must_use]
    pub const fn new(width: u8) -> Option<Self> {
        if width >= 1 && width <= 4 {
            Some(Self(width))
        } else {
            None
        }
    }

    /// The width in pixels.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Serialize for LineWidth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for LineWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        line_width_of(&value).ok_or_else(|| fault_error(Fault::InvalidLineWidth, value))
    }
}

fn line_width_of(value: &Value) -> Option<LineWidth> {
    let number = value.as_f64()?;
    if number.fract() != 0.0 || !(1.0..=4.0).contains(&number) {
        return None;
    }
    // In 1..=4 and whole, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    LineWidth::new(number as u8)
}

/// A drawing's style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingStyle {
    /// Line colour.
    pub color: Rgb,
    /// Line width.
    pub line_width: LineWidth,
    /// Line style.
    pub line_style: LineStyle,
}

const fn style(r: u8, g: u8, b: u8, width: u8, line_style: LineStyle) -> DrawingStyle {
    DrawingStyle {
        color: Rgb::new(r, g, b),
        line_width: LineWidth(width),
        line_style,
    }
}

impl DrawingKind {
    /// The style a drawing of this kind gets when it names none, and the
    /// base a partial style is filled from.
    #[must_use]
    pub const fn default_style(self) -> DrawingStyle {
        use LineStyle::{Dashed, Dotted, Solid};
        match self {
            Self::HLine => style(0xea, 0xb3, 0x08, 1, Dashed),
            Self::VLine => style(0x64, 0x74, 0x8b, 1, Dotted),
            Self::Trendline => style(0x3b, 0x82, 0xf6, 1, Solid),
            Self::Ray => style(0xf9, 0x73, 0x16, 1, Solid),
            Self::ExtendedLine => style(0x60, 0xa5, 0xfa, 1, Solid),
            Self::ParallelChannel | Self::PriceLabel => style(0x38, 0xbd, 0xf8, 1, Solid),
            Self::Fib => style(0x38, 0xbd, 0xf8, 1, Dashed),
            Self::FibExtension | Self::LongPosition => style(0x22, 0xc5, 0x5e, 1, Dashed),
            Self::ShortPosition => style(0xef, 0x44, 0x44, 1, Dashed),
            Self::Rect => style(0x8b, 0x5c, 0xf6, 1, Dotted),
            Self::Circle => style(0x06, 0xb6, 0xd4, 1, Solid),
            Self::Brush => style(0xf9, 0x73, 0x16, 2, Solid),
            Self::ElliottImpulse | Self::Text => style(0xfa, 0xcc, 0x15, 1, Solid),
            Self::ElliottCorrection => style(0xa8, 0x55, 0xf7, 1, Solid),
            Self::Measure => style(0x22, 0xc5, 0x5e, 1, Dotted),
            Self::Callout => style(0xf9, 0x73, 0x16, 1, Solid),
        }
    }

    /// How many points an Elliott wave of this kind has, if it is one.
    #[must_use]
    pub const fn elliott_points(self) -> Option<usize> {
        match self {
            Self::ElliottImpulse => Some(6),
            Self::ElliottCorrection => Some(4),
            _ => None,
        }
    }
}

/// An anchor point: a time and a price.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Point {
    /// Unix seconds.
    #[serde(with = "seconds")]
    pub time: i64,
    /// Price.
    #[serde(with = "price")]
    pub price: Decimal,
}

/// Two anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Segment {
    /// The first point.
    pub p1: Point,
    /// The second point.
    pub p2: Point,
}

/// Three anchors. For a position: entry, target and stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Triple {
    /// The first point (a position's entry).
    pub p1: Point,
    /// The second point (a position's target).
    pub p2: Point,
    /// The third point (a position's stop).
    pub p3: Point,
}

/// A point with text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Note {
    /// Where.
    pub point: Point,
    /// The user's text, kept as written.
    pub label: String,
}

/// A drawing's kind and anchors.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Figure {
    /// `hline`.
    HLine(Decimal),
    /// `vline`, in Unix seconds.
    VLine(i64),
    /// `trendline`.
    Trendline(Segment),
    /// `ray`.
    Ray(Segment),
    /// `extended_line`.
    ExtendedLine(Segment),
    /// `fib`.
    Fib(Segment),
    /// `rect`.
    Rect(Segment),
    /// `circle`.
    Circle(Segment),
    /// `measure`.
    Measure(Segment),
    /// `parallel_channel`.
    ParallelChannel(Triple),
    /// `fib_extension`.
    FibExtension(Triple),
    /// `long_position`.
    LongPosition(Triple),
    /// `short_position`.
    ShortPosition(Triple),
    /// `elliott_impulse`.
    ElliottImpulse(Vec<Point>),
    /// `elliott_correction`.
    ElliottCorrection(Vec<Point>),
    /// `brush`.
    Brush(Vec<Point>),
    /// `text`.
    Text(Note),
    /// `callout`.
    Callout(Note),
    /// `price_label`.
    PriceLabel(Point),
}

impl Figure {
    /// The kind code.
    #[must_use]
    pub const fn kind(&self) -> DrawingKind {
        match self {
            Self::HLine(_) => DrawingKind::HLine,
            Self::VLine(_) => DrawingKind::VLine,
            Self::Trendline(_) => DrawingKind::Trendline,
            Self::Ray(_) => DrawingKind::Ray,
            Self::ExtendedLine(_) => DrawingKind::ExtendedLine,
            Self::Fib(_) => DrawingKind::Fib,
            Self::Rect(_) => DrawingKind::Rect,
            Self::Circle(_) => DrawingKind::Circle,
            Self::Measure(_) => DrawingKind::Measure,
            Self::ParallelChannel(_) => DrawingKind::ParallelChannel,
            Self::FibExtension(_) => DrawingKind::FibExtension,
            Self::LongPosition(_) => DrawingKind::LongPosition,
            Self::ShortPosition(_) => DrawingKind::ShortPosition,
            Self::ElliottImpulse(_) => DrawingKind::ElliottImpulse,
            Self::ElliottCorrection(_) => DrawingKind::ElliottCorrection,
            Self::Brush(_) => DrawingKind::Brush,
            Self::Text(_) => DrawingKind::Text,
            Self::Callout(_) => DrawingKind::Callout,
            Self::PriceLabel(_) => DrawingKind::PriceLabel,
        }
    }

    /// Every anchor time, in the order the drawing lists them.
    #[must_use]
    pub fn times(&self) -> Vec<i64> {
        match self {
            Self::HLine(_) => Vec::new(),
            Self::VLine(time) => vec![*time],
            Self::Trendline(s)
            | Self::Ray(s)
            | Self::ExtendedLine(s)
            | Self::Fib(s)
            | Self::Rect(s)
            | Self::Circle(s)
            | Self::Measure(s) => vec![s.p1.time, s.p2.time],
            Self::ParallelChannel(t)
            | Self::FibExtension(t)
            | Self::LongPosition(t)
            | Self::ShortPosition(t) => vec![t.p1.time, t.p2.time, t.p3.time],
            Self::ElliottImpulse(points)
            | Self::ElliottCorrection(points)
            | Self::Brush(points) => points.iter().map(|p| p.time).collect(),
            Self::Text(note) | Self::Callout(note) => vec![note.point.time],
            Self::PriceLabel(point) => vec![point.time],
        }
    }
}

/// One drawing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Raw", into = "Raw")]
pub struct Drawing {
    /// The drawing's id, unique on its chart.
    pub id: String,
    /// Kind and anchors.
    pub figure: Figure,
    /// Hidden from the chart. Absent means shown.
    pub hidden: Option<bool>,
    /// Locked against moves. Absent means unlocked.
    pub locked: Option<bool>,
    /// Style. Absent means the kind's [`DrawingKind::default_style`].
    pub style: Option<DrawingStyle>,
}

impl Drawing {
    /// The kind code.
    #[must_use]
    pub const fn kind(&self) -> DrawingKind {
        self.figure.kind()
    }

    /// The style to draw with: its own, or the kind's default.
    #[must_use]
    pub const fn effective_style(&self) -> DrawingStyle {
        match self.style {
            Some(style) => style,
            None => self.figure.kind().default_style(),
        }
    }
}

mod seconds_opt {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::contract::{Fault, fault_error};

    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(value: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(seconds) => serializer.serialize_i64(*seconds),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<i64>, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.is_null() {
            return Ok(None);
        }
        value
            .as_i64()
            .map(Some)
            .ok_or_else(|| fault_error(Fault::TimeOutOfRange, value))
    }
}

/// The wire form: one flat object, tagged by `kind`.
#[derive(Serialize, Deserialize)]
struct Raw {
    kind: DrawingKind,
    id: String,
    #[serde(default, with = "price_opt", skip_serializing_if = "Option::is_none")]
    price: Option<Decimal>,
    #[serde(default, with = "seconds_opt", skip_serializing_if = "Option::is_none")]
    time: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p1: Option<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p2: Option<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p3: Option<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    points: Option<Vec<Point>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    point: Option<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style: Option<DrawingStyle>,
}

fn missing(field: &str) -> String {
    format!("{}: missing {field}", Fault::InvalidShape.code())
}

impl TryFrom<Raw> for Drawing {
    type Error = String;

    fn try_from(raw: Raw) -> Result<Self, String> {
        use DrawingKind as K;
        let segment = |raw: &Raw| -> Result<Segment, String> {
            Ok(Segment {
                p1: raw.p1.ok_or_else(|| missing("p1"))?,
                p2: raw.p2.ok_or_else(|| missing("p2"))?,
            })
        };
        let triple = |raw: &Raw| -> Result<Triple, String> {
            Ok(Triple {
                p1: raw.p1.ok_or_else(|| missing("p1"))?,
                p2: raw.p2.ok_or_else(|| missing("p2"))?,
                p3: raw.p3.ok_or_else(|| missing("p3"))?,
            })
        };
        let note = |raw: &Raw| -> Result<Note, String> {
            Ok(Note {
                point: raw.point.ok_or_else(|| missing("point"))?,
                label: raw.label.clone().ok_or_else(|| missing("label"))?,
            })
        };
        let points = |raw: &Raw| raw.points.clone().ok_or_else(|| missing("points"));
        let figure = match raw.kind {
            K::HLine => Figure::HLine(raw.price.ok_or_else(|| missing("price"))?),
            K::VLine => Figure::VLine(raw.time.ok_or_else(|| missing("time"))?),
            K::Trendline => Figure::Trendline(segment(&raw)?),
            K::Ray => Figure::Ray(segment(&raw)?),
            K::ExtendedLine => Figure::ExtendedLine(segment(&raw)?),
            K::Fib => Figure::Fib(segment(&raw)?),
            K::Rect => Figure::Rect(segment(&raw)?),
            K::Circle => Figure::Circle(segment(&raw)?),
            K::Measure => Figure::Measure(segment(&raw)?),
            K::ParallelChannel => Figure::ParallelChannel(triple(&raw)?),
            K::FibExtension => Figure::FibExtension(triple(&raw)?),
            K::LongPosition => Figure::LongPosition(triple(&raw)?),
            K::ShortPosition => Figure::ShortPosition(triple(&raw)?),
            K::ElliottImpulse => Figure::ElliottImpulse(points(&raw)?),
            K::ElliottCorrection => Figure::ElliottCorrection(points(&raw)?),
            K::Brush => Figure::Brush(points(&raw)?),
            K::Text => Figure::Text(note(&raw)?),
            K::Callout => Figure::Callout(note(&raw)?),
            K::PriceLabel => Figure::PriceLabel(raw.point.ok_or_else(|| missing("point"))?),
        };
        Ok(Self {
            id: raw.id,
            figure,
            hidden: raw.hidden,
            locked: raw.locked,
            style: raw.style,
        })
    }
}

impl From<Drawing> for Raw {
    fn from(drawing: Drawing) -> Self {
        let mut raw = Self {
            kind: drawing.figure.kind(),
            id: drawing.id,
            price: None,
            time: None,
            p1: None,
            p2: None,
            p3: None,
            points: None,
            point: None,
            label: None,
            hidden: drawing.hidden,
            locked: drawing.locked,
            style: drawing.style,
        };
        match drawing.figure {
            Figure::HLine(price) => raw.price = Some(price),
            Figure::VLine(time) => raw.time = Some(time),
            Figure::Trendline(s)
            | Figure::Ray(s)
            | Figure::ExtendedLine(s)
            | Figure::Fib(s)
            | Figure::Rect(s)
            | Figure::Circle(s)
            | Figure::Measure(s) => {
                raw.p1 = Some(s.p1);
                raw.p2 = Some(s.p2);
            }
            Figure::ParallelChannel(t)
            | Figure::FibExtension(t)
            | Figure::LongPosition(t)
            | Figure::ShortPosition(t) => {
                raw.p1 = Some(t.p1);
                raw.p2 = Some(t.p2);
                raw.p3 = Some(t.p3);
            }
            Figure::ElliottImpulse(points)
            | Figure::ElliottCorrection(points)
            | Figure::Brush(points) => raw.points = Some(points),
            Figure::Text(note) | Figure::Callout(note) => {
                raw.point = Some(note.point);
                raw.label = Some(note.label);
            }
            Figure::PriceLabel(point) => raw.point = Some(point),
        }
        raw
    }
}

/// The saved-drawing envelope.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DrawingSet {
    /// The format version, [`DRAWINGS_VERSION`].
    #[serde(deserialize_with = "version")]
    pub version: u32,
    /// The drawings, in the order they were drawn.
    pub drawings: Vec<Drawing>,
}

impl DrawingSet {
    /// An envelope at [`DRAWINGS_VERSION`].
    #[must_use]
    pub const fn new(drawings: Vec<Drawing>) -> Self {
        Self {
            version: DRAWINGS_VERSION,
            drawings,
        }
    }
}

fn version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = Value::deserialize(deserializer)?;
    match value.as_u64() {
        Some(v) if v == u64::from(DRAWINGS_VERSION) => Ok(DRAWINGS_VERSION),
        _ => Err(fault_error(Fault::UnsupportedVersion, value)),
    }
}

/// Reads a saved envelope strictly. A bare array, as the terminal wrote
/// before the envelope, reads as version 1.
///
/// # Errors
///
/// The [`ContractError`] for the first part that does not fit.
pub fn parse_set(text: &str) -> Result<DrawingSet, ContractError> {
    let value: Value = crate::contract::parse(text)?;
    if value.is_array() {
        let drawings = crate::contract::from_value(value)?;
        return Ok(DrawingSet::new(drawings));
    }
    crate::contract::from_value(value)
}

/// Checks the rules a drawing keeps once read.
///
/// # Errors
///
/// The first [`Fault`]: [`Fault::EmptyId`], [`Fault::TimeOutOfRange`],
/// [`Fault::PointCount`], [`Fault::TimesNotAscending`] or
/// [`Fault::PositionOrder`].
pub fn validate(drawing: &Drawing) -> Result<(), Fault> {
    if drawing.id.trim().is_empty() {
        return Err(Fault::EmptyId);
    }
    if !drawing.figure.times().into_iter().all(time_in_range) {
        return Err(Fault::TimeOutOfRange);
    }
    match &drawing.figure {
        Figure::ElliottImpulse(points) | Figure::ElliottCorrection(points) => {
            let wanted = drawing.kind().elliott_points().unwrap_or_default();
            if points.len() != wanted {
                return Err(Fault::PointCount);
            }
            if points.windows(2).any(|pair| pair[1].time < pair[0].time) {
                return Err(Fault::TimesNotAscending);
            }
        }
        Figure::Brush(points) if points.len() < 2 => return Err(Fault::PointCount),
        Figure::LongPosition(t) if !(t.p2.price > t.p1.price && t.p1.price > t.p3.price) => {
            return Err(Fault::PositionOrder);
        }
        Figure::ShortPosition(t) if !(t.p2.price < t.p1.price && t.p1.price < t.p3.price) => {
            return Err(Fault::PositionOrder);
        }
        _ => {}
    }
    Ok(())
}

/// Checks every drawing in a set.
///
/// # Errors
///
/// The first fault, at `drawings[<index>]`.
pub fn validate_set(set: &DrawingSet) -> Result<(), ContractError> {
    for (index, drawing) in set.drawings.iter().enumerate() {
        validate(drawing)
            .map_err(|fault| ContractError::new(fault, format!("drawings[{index}]")))?;
    }
    Ok(())
}

/// What [`normalise`] kept and dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Normalised {
    /// The drawings it could read, as a version 1 envelope.
    pub set: DrawingSet,
    /// Why the whole payload was refused, if it was.
    pub refused: Option<Fault>,
    /// The index and fault of each drawing it dropped.
    pub dropped: Vec<(usize, Fault)>,
}

/// Reads stored drawings the way the terminal does: a bare array or an
/// envelope, dropping each drawing it cannot read. Text that is not JSON or
/// not a drawings payload reads as no drawings.
///
/// Two rules are stricter than the terminal's: anchor times must be whole
/// Unix seconds, and an envelope must be version 1.
#[must_use]
pub fn normalise(text: &str) -> Normalised {
    let refuse = |fault: Fault| Normalised {
        set: DrawingSet::new(Vec::new()),
        refused: Some(fault),
        dropped: Vec::new(),
    };
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return refuse(Fault::InvalidJson);
    };
    let items = match value {
        Value::Array(items) => items,
        Value::Object(mut map) => {
            if let Some(version) = map.get("version")
                && version.as_u64() != Some(u64::from(DRAWINGS_VERSION))
            {
                return refuse(Fault::UnsupportedVersion);
            }
            match map.remove("drawings") {
                Some(Value::Array(items)) => items,
                _ => return refuse(Fault::InvalidShape),
            }
        }
        _ => return refuse(Fault::InvalidShape),
    };
    let mut drawings = Vec::with_capacity(items.len());
    let mut dropped = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match normalise_one(item) {
            Ok(drawing) => drawings.push(drawing),
            Err(fault) => dropped.push((index, fault)),
        }
    }
    Normalised {
        set: DrawingSet::new(drawings),
        refused: None,
        dropped,
    }
}

fn decimal_of(value: &Value) -> Result<Decimal, Fault> {
    let Value::Number(number) = value else {
        return Err(Fault::InvalidShape);
    };
    if let Some(whole) = number.as_i64() {
        return Ok(Decimal::from(whole));
    }
    number
        .as_f64()
        .map_or(Err(Fault::NumberOutOfRange), decimal_from_f64)
}

fn time_of(value: Option<&Value>) -> Result<i64, Fault> {
    match value {
        None | Some(Value::Null) => Err(Fault::InvalidShape),
        Some(value) => value.as_i64().ok_or(Fault::TimeOutOfRange),
    }
}

fn point_of(value: Option<&Value>) -> Result<Point, Fault> {
    let Some(Value::Object(map)) = value else {
        return Err(Fault::InvalidShape);
    };
    let time = time_of(map.get("time"))?;
    let price = decimal_of(map.get("price").ok_or(Fault::InvalidShape)?)?;
    Ok(Point { time, price })
}

fn style_of(value: Option<&Value>, kind: DrawingKind) -> Option<DrawingStyle> {
    let Some(Value::Object(map)) = value else {
        return None;
    };
    let color = map
        .get("color")
        .and_then(Value::as_str)
        .and_then(|text| Rgb::from_hex(text.trim()));
    let line_width = map.get("lineWidth").and_then(line_width_of);
    let line_style = map
        .get("lineStyle")
        .and_then(Value::as_str)
        .and_then(LineStyle::from_code);
    if color.is_none() && line_width.is_none() && line_style.is_none() {
        return None;
    }
    let base = kind.default_style();
    Some(DrawingStyle {
        color: color.unwrap_or(base.color),
        line_width: line_width.unwrap_or(base.line_width),
        line_style: line_style.unwrap_or(base.line_style),
    })
}

fn normalise_one(item: &Value) -> Result<Drawing, Fault> {
    use DrawingKind as K;
    let Value::Object(map) = item else {
        return Err(Fault::InvalidShape);
    };
    let text = |key: &str| map.get(key).and_then(Value::as_str);
    let id = text("id").ok_or(Fault::InvalidShape)?;
    if id.trim().is_empty() {
        return Err(Fault::EmptyId);
    }
    let kind_code = text("kind").ok_or(Fault::InvalidShape)?;
    let kind = DrawingKind::from_code(kind_code).ok_or(Fault::UnknownDrawingKind)?;
    let point = |key: &str| point_of(map.get(key));
    let segment = || -> Result<Segment, Fault> {
        Ok(Segment {
            p1: point("p1")?,
            p2: point("p2")?,
        })
    };
    let triple = || -> Result<Triple, Fault> {
        Ok(Triple {
            p1: point("p1")?,
            p2: point("p2")?,
            p3: point("p3")?,
        })
    };
    let path = |wanted: fn(usize) -> bool| -> Result<Vec<Point>, Fault> {
        let points: Vec<Point> = match map.get("points") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| point_of(Some(item)).ok())
                .collect(),
            _ => Vec::new(),
        };
        if wanted(points.len()) {
            Ok(points)
        } else {
            Err(Fault::PointCount)
        }
    };
    let note = || -> Result<Note, Fault> {
        let point = point("point")?;
        let label = text("label").ok_or(Fault::InvalidShape)?.to_owned();
        Ok(Note { point, label })
    };
    let figure = match kind {
        K::HLine => Figure::HLine(decimal_of(map.get("price").ok_or(Fault::InvalidShape)?)?),
        K::VLine => Figure::VLine(time_of(map.get("time"))?),
        K::Trendline => Figure::Trendline(segment()?),
        K::Ray => Figure::Ray(segment()?),
        K::ExtendedLine => Figure::ExtendedLine(segment()?),
        K::Fib => Figure::Fib(segment()?),
        K::Rect => Figure::Rect(segment()?),
        K::Circle => Figure::Circle(segment()?),
        K::Measure => Figure::Measure(segment()?),
        K::ParallelChannel => Figure::ParallelChannel(triple()?),
        K::FibExtension => Figure::FibExtension(triple()?),
        K::LongPosition => Figure::LongPosition(triple()?),
        K::ShortPosition => Figure::ShortPosition(triple()?),
        K::ElliottImpulse => Figure::ElliottImpulse(path(|n| n == 6)?),
        K::ElliottCorrection => Figure::ElliottCorrection(path(|n| n == 4)?),
        K::Brush => Figure::Brush(path(|n| n >= 2)?),
        K::Text => Figure::Text(note()?),
        K::Callout => Figure::Callout(note()?),
        K::PriceLabel => Figure::PriceLabel(point("point")?),
    };
    let flag = |key: &str| (map.get(key) == Some(&Value::Bool(true))).then_some(true);
    Ok(Drawing {
        id: id.to_owned(),
        figure,
        hidden: flag("hidden"),
        locked: flag("locked"),
        style: style_of(map.get("style"), kind),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::to_json;

    const T: i64 = 1_711_900_000;

    #[test]
    fn kinds_and_styles_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for &kind in DrawingKind::ALL {
            assert!(seen.insert(kind.code()));
            assert_eq!(DrawingKind::from_code(kind.code()), Some(kind));
        }
        for &style in LineStyle::ALL {
            assert_eq!(LineStyle::from_code(style.code()), Some(style));
        }
    }

    #[test]
    fn an_envelope_round_trips() {
        let text = format!(
            r##"{{"version":1,"drawings":[{{"kind":"hline","id":"a","price":24000.5,"locked":true}},{{"kind":"trendline","id":"b","p1":{{"time":{T},"price":100}},"p2":{{"time":{},"price":101.25}},"style":{{"color":"#3b82f6","lineWidth":2,"lineStyle":"dashed"}}}},{{"kind":"text","id":"c","point":{{"time":{T},"price":99}},"label":"note"}}]}}"##,
            T + 300
        );
        let set = parse_set(&text).unwrap();
        assert_eq!(to_json(&set), text);
        assert!(validate_set(&set).is_ok());
    }

    #[test]
    fn unknown_codes_fail_closed() {
        let cases = [
            (
                r#"{"version":1,"drawings":[{"kind":"pitchfork","id":"a"}]}"#,
                Fault::UnknownDrawingKind,
            ),
            (r#"{"version":2,"drawings":[]}"#, Fault::UnsupportedVersion),
            (
                r#"{"version":1,"drawings":[{"kind":"hline","id":"a","price":1,"style":{"color":"red","lineWidth":1,"lineStyle":"solid"}}]}"#,
                Fault::InvalidColour,
            ),
            (
                r##"{"version":1,"drawings":[{"kind":"hline","id":"a","price":1,"style":{"color":"#ffffff","lineWidth":5,"lineStyle":"solid"}}]}"##,
                Fault::InvalidLineWidth,
            ),
            (
                r##"{"version":1,"drawings":[{"kind":"hline","id":"a","price":1,"style":{"color":"#ffffff","lineWidth":1,"lineStyle":"wavy"}}]}"##,
                Fault::UnknownLineStyle,
            ),
            (
                r#"{"version":1,"drawings":[{"kind":"vline","id":"a","time":"2026-01-01"}]}"#,
                Fault::TimeOutOfRange,
            ),
            (
                r#"{"version":1,"drawings":[{"kind":"ray","id":"a","p1":{"time":1,"price":1}}]}"#,
                Fault::InvalidShape,
            ),
        ];
        for (text, fault) in cases {
            assert_eq!(parse_set(text).unwrap_err().fault, fault, "{text}");
        }
    }

    #[test]
    fn positions_keep_entry_between_target_and_stop() {
        let p = |price: i64| Point {
            time: T,
            price: Decimal::from(price),
        };
        let long = Drawing {
            id: "p".into(),
            figure: Figure::LongPosition(Triple {
                p1: p(100),
                p2: p(110),
                p3: p(95),
            }),
            hidden: None,
            locked: None,
            style: None,
        };
        assert_eq!(validate(&long), Ok(()));
        let mut short = long.clone();
        short.figure = Figure::ShortPosition(Triple {
            p1: p(100),
            p2: p(110),
            p3: p(95),
        });
        assert_eq!(validate(&short), Err(Fault::PositionOrder));
    }

    #[test]
    fn elliott_waves_go_forward_in_time() {
        let points: Vec<Point> = [0, 300, 600, 500]
            .iter()
            .map(|dt| Point {
                time: T + dt,
                price: Decimal::ONE,
            })
            .collect();
        let wave = Drawing {
            id: "w".into(),
            figure: Figure::ElliottCorrection(points),
            hidden: None,
            locked: None,
            style: None,
        };
        assert_eq!(validate(&wave), Err(Fault::TimesNotAscending));
    }

    #[test]
    fn normalise_fills_partial_styles_and_drops_what_it_cannot_read() {
        let text = r##"[{"kind":"hline","id":"a","price":5,"hidden":false,"style":{"color":"#ABCDEF"}},{"kind":"nope","id":"b"},{"kind":"brush","id":"c","points":[{"time":1711900000,"price":1}]}]"##;
        let out = normalise(text);
        assert_eq!(out.refused, None);
        assert_eq!(
            out.dropped,
            vec![(1, Fault::UnknownDrawingKind), (2, Fault::PointCount)]
        );
        let drawing = &out.set.drawings[0];
        assert_eq!(drawing.hidden, None);
        let style = drawing.style.unwrap();
        assert_eq!(style.color, Rgb::new(0xab, 0xcd, 0xef));
        assert_eq!(style.line_style, LineStyle::Dashed);
        assert_eq!(normalise("nope").refused, Some(Fault::InvalidJson));
    }
}
