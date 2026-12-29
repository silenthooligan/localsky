//! Measurements as types, and sentences that carry their values.
//!
//! A [`Depth`] or a [`Temp`] is built from a named unit and read back in a
//! named unit. It has no `Display`: how it is written depends on who reads it.
//!
//! ```compile_fail
//! let rain = localsky_model::measure::Depth::inches(0.25);
//! println!("{rain}");
//! ```
//!
//! ```compile_fail
//! use localsky_model::measure::{Depth, Temp};
//! fn freezes(at: Temp) -> bool { at.as_f() < 32.0 }
//! freezes(Depth::inches(0.25));
//! ```
//!
//! A sentence is a [`Text`], made by [`say!`](crate::say). It keeps each value
//! as it was measured, so one sentence reads right in every reader's units:
//!
//! ```
//! use localsky_model::{measure::Temp, say, units::{IMPERIAL, METRIC}};
//! let frost = say!("Soil frost ({} < {} threshold)",
//!     Temp::fahrenheit(29.5).tenths(), Temp::fahrenheit(33.0).whole());
//! assert_eq!(frost.show(IMPERIAL), "Soil frost (29.5°F < 33°F threshold)");
//! assert_eq!(frost.show(METRIC), "Soil frost (-1.4°C < 1°C threshold)");
//! ```
//!
//! The values stand after the sentence. A name inside it does not compile:
//!
//! ```compile_fail
//! let low = localsky_model::measure::Temp::fahrenheit(30.0).whole();
//! localsky_model::say!("Freeze risk now ({low})");
//! ```
//!
//! `canonical()` is the wording of the records, the same for every reader:
//! the units and digits the sentence was written in. `from_record()` reads
//! such a sentence back.

use crate::model::Units;
use crate::units::{self, UnitPrefs};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Around a value inside a [`Text`]: private-use characters, which no words
/// may carry.
const OPEN: char = '\u{F8F0}';
const SHUT: char = '\u{F8F1}';

/// A value as it was given. A figure given in millimeters prints the same
/// digits again, without a trip through inches.
#[derive(Clone, Copy, Debug)]
struct Given {
    /// Not a number for a value nobody reported.
    value: f64,
    metric: bool,
}

impl Given {
    fn new(value: impl Into<Option<f64>>, metric: bool) -> Self {
        Self {
            value: value.into().unwrap_or(f64::NAN),
            metric,
        }
    }
}

/// One kind of measurement: its two units, by name, and the way between them.
macro_rules! quantity {
    (
        $(#[$doc:meta])*
        $name:ident: $imperial:ident $as_imperial:ident, $metric:ident $as_metric:ident,
        $to_metric:path, $to_imperial:path
    ) => {
        $(#[$doc])*
        ///
        /// `None` is a value nobody reported. A sentence calls it "unknown".
        #[derive(Clone, Copy, Debug)]
        pub struct $name(Given);

        impl $name {
            pub fn $imperial(value: impl Into<Option<f64>>) -> Self {
                Self(Given::new(value, false))
            }

            pub fn $metric(value: impl Into<Option<f64>>) -> Self {
                Self(Given::new(value, true))
            }

            pub fn $as_imperial(self) -> f64 {
                if self.0.metric {
                    $to_imperial(self.0.value)
                } else {
                    self.0.value
                }
            }

            pub fn $as_metric(self) -> f64 {
                if self.0.metric {
                    self.0.value
                } else {
                    $to_metric(self.0.value)
                }
            }
        }
    };
}

quantity! {
    /// A depth of water, or of soil.
    Depth: inches as_inches, mm as_mm, units::in_to_mm, units::mm_to_in
}
quantity! {
    /// How fast rain falls, or a sprinkler puts water down.
    RainRate: inches_per_hour as_inches_per_hour, mm_per_hour as_mm_per_hour,
    units::in_to_mm, units::mm_to_in
}
quantity! {
    /// A temperature on the scale.
    Temp: fahrenheit as_f, celsius as_c, units::f_to_c, units::c_to_f
}
quantity! {
    /// The difference of two temperatures: 9°F apart is 5°C apart.
    TempStep: fahrenheit as_f, celsius as_c, units::f_step_to_c, units::c_step_to_f
}
quantity! {
    /// The speed of the wind.
    Speed: mph as_mph, kph as_kph, units::mph_to_kph, units::kph_to_mph
}
quantity! {
    /// The pressure of the air.
    Pressure: inhg as_inhg, hpa as_hpa, units::inhg_to_hpa, units::hpa_to_inhg
}
quantity! {
    /// How far away something is.
    Distance: miles as_miles, km as_km, units::mi_to_km, units::km_to_mi
}
quantity! {
    /// The size of a zone.
    Area: square_feet as_square_feet, square_meters as_square_meters,
    units::sqft_to_sqm, units::sqm_to_sqft
}
quantity! {
    /// An amount of water.
    Volume: gallons as_gallons, liters as_liters, units::gal_to_l, units::l_to_gal
}
quantity! {
    /// Water through a meter.
    Flow: gallons_per_minute as_gallons_per_minute, liters_per_minute as_liters_per_minute,
    units::gal_to_l, units::l_to_gal
}

// Units that only a source reports in. Nobody reads them here, so each becomes
// a value of its kind at once.

impl Depth {
    pub fn cm(value: impl Into<Option<f64>>) -> Self {
        Self::mm(value.into().map(|v| v * 10.0))
    }
    pub fn feet(value: impl Into<Option<f64>>) -> Self {
        Self::inches(value.into().map(units::ft_to_in))
    }
}

impl Temp {
    pub fn kelvin(value: impl Into<Option<f64>>) -> Self {
        Self::celsius(value.into().map(units::k_to_c))
    }
}

impl Speed {
    pub fn meters_per_second(value: impl Into<Option<f64>>) -> Self {
        Self::mph(value.into().map(units::ms_to_mph))
    }
    pub fn feet_per_second(value: impl Into<Option<f64>>) -> Self {
        Self::mph(value.into().map(units::fps_to_mph))
    }
    pub fn knots(value: impl Into<Option<f64>>) -> Self {
        Self::mph(value.into().map(units::kn_to_mph))
    }
}

impl Pressure {
    pub fn kpa(value: impl Into<Option<f64>>) -> Self {
        Self::hpa(value.into().map(|v| v * 10.0))
    }
    pub fn pa(value: impl Into<Option<f64>>) -> Self {
        Self::hpa(value.into().map(|v| v / 100.0))
    }
    pub fn bar(value: impl Into<Option<f64>>) -> Self {
        Self::hpa(value.into().map(|v| v * 1000.0))
    }
    pub fn mmhg(value: impl Into<Option<f64>>) -> Self {
        Self::inhg(value.into().map(units::mmhg_to_inhg))
    }
    pub fn psi(value: impl Into<Option<f64>>) -> Self {
        Self::inhg(value.into().map(units::psi_to_inhg))
    }
}

impl Distance {
    pub fn meters(value: impl Into<Option<f64>>) -> Self {
        Self::km(value.into().map(|v| v / 1000.0))
    }
    pub fn feet(value: impl Into<Option<f64>>) -> Self {
        Self::miles(value.into().map(units::ft_to_mi))
    }
}

// How each kind is said. The digits belong to the unit in the name; the other
// system gets the digits of `Said::in_other_system`.

impl Depth {
    /// `0.25"`
    pub fn hundredths(self) -> Said {
        Said::new(Sign::InchMark, 2, self.as_inches())
    }
    /// `1.5"`
    pub fn tenths(self) -> Said {
        Said::new(Sign::InchMark, 1, self.as_inches())
    }
    /// `5.1 mm`
    pub fn tenths_mm(self) -> Said {
        Said::new(Sign::Mm, 1, self.as_mm())
    }
    /// `300 mm`
    pub fn whole_mm(self) -> Said {
        Said::new(Sign::Mm, 0, self.as_mm())
    }
}

impl RainRate {
    /// `0.05 in/hr`
    pub fn hundredths(self) -> Said {
        Said::new(Sign::InHr, 2, self.as_inches_per_hour())
    }
    /// `12.7 mm/hr`
    pub fn tenths_mm(self) -> Said {
        Said::new(Sign::MmHr, 1, self.as_mm_per_hour())
    }
    /// `13 mm/hr`
    pub fn whole_mm(self) -> Said {
        Said::new(Sign::MmHr, 0, self.as_mm_per_hour())
    }
}

impl Temp {
    /// `33°F`
    pub fn whole(self) -> Said {
        Said::new(Sign::DegF, 0, self.as_f())
    }
    /// `29.5°F`
    pub fn tenths(self) -> Said {
        Said::new(Sign::DegF, 1, self.as_f())
    }
}

impl TempStep {
    /// `9°F`
    pub fn whole(self) -> Said {
        Said::new(Sign::StepF, 0, self.as_f())
    }
}

impl Speed {
    /// `10 mph`
    pub fn whole(self) -> Said {
        Said::new(Sign::Mph, 0, self.as_mph())
    }
    /// `20.0 mph`
    pub fn tenths(self) -> Said {
        Said::new(Sign::Mph, 1, self.as_mph())
    }
}

impl Pressure {
    /// `29.92 inHg`
    pub fn hundredths(self) -> Said {
        Said::new(Sign::InHg, 2, self.as_inhg())
    }
}

impl Distance {
    /// `10 mi`
    pub fn whole(self) -> Said {
        Said::new(Sign::Mile, 0, self.as_miles())
    }
    /// `5.0 mi`
    pub fn tenths(self) -> Said {
        Said::new(Sign::Mile, 1, self.as_miles())
    }
}

impl Area {
    /// `500 sq ft`
    pub fn whole(self) -> Said {
        Said::new(Sign::SqFt, 0, self.as_square_feet())
    }
}

impl Volume {
    /// `120 gal`
    pub fn whole(self) -> Said {
        Said::new(Sign::Gal, 0, self.as_gallons())
    }
    /// `1.5 gal`
    pub fn tenths(self) -> Said {
        Said::new(Sign::Gal, 1, self.as_gallons())
    }
}

impl Flow {
    /// `3.5 gpm`
    pub fn tenths(self) -> Said {
        Said::new(Sign::Gpm, 1, self.as_gallons_per_minute())
    }
}

/// The unit a value is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    InchMark,
    Inch,
    Mm,
    InHr,
    MmHr,
    DegF,
    DegC,
    StepF,
    StepC,
    Mph,
    Kph,
    InHg,
    HPa,
    Mile,
    Miles,
    Km,
    SqFt,
    SqM,
    Gal,
    Liter,
    Gpm,
    GalMin,
    Lpm,
}

impl Sign {
    const ALL: [Sign; 23] = [
        Sign::InchMark,
        Sign::Inch,
        Sign::Mm,
        Sign::InHr,
        Sign::MmHr,
        Sign::DegF,
        Sign::DegC,
        Sign::StepF,
        Sign::StepC,
        Sign::Mph,
        Sign::Kph,
        Sign::InHg,
        Sign::HPa,
        Sign::Mile,
        Sign::Miles,
        Sign::Km,
        Sign::SqFt,
        Sign::SqM,
        Sign::Gal,
        Sign::Liter,
        Sign::Gpm,
        Sign::GalMin,
        Sign::Lpm,
    ];

    /// The unit inside a mark. Stored with the records, so never renamed.
    fn code(self) -> &'static str {
        match self {
            Sign::InchMark => "q",
            Sign::Inch => "in",
            Sign::Mm => "mm",
            Sign::InHr => "inhr",
            Sign::MmHr => "mmhr",
            Sign::DegF => "f",
            Sign::DegC => "c",
            Sign::StepF => "df",
            Sign::StepC => "dc",
            Sign::Mph => "mph",
            Sign::Kph => "kph",
            Sign::InHg => "inhg",
            Sign::HPa => "hpa",
            Sign::Mile => "mi",
            Sign::Miles => "miles",
            Sign::Km => "km",
            Sign::SqFt => "sqft",
            Sign::SqM => "sqm",
            Sign::Gal => "gal",
            Sign::Liter => "l",
            Sign::Gpm => "gpm",
            Sign::GalMin => "galmin",
            Sign::Lpm => "lpm",
        }
    }

    /// What stands behind the number.
    fn written(self) -> &'static str {
        match self {
            Sign::InchMark => "\"",
            Sign::Inch => " in",
            Sign::Mm => " mm",
            Sign::InHr => " in/hr",
            Sign::MmHr => " mm/hr",
            Sign::DegF | Sign::StepF => "°F",
            Sign::DegC | Sign::StepC => "°C",
            Sign::Mph => " mph",
            Sign::Kph => " km/h",
            Sign::InHg => " inHg",
            Sign::HPa => " hPa",
            Sign::Mile => " mi",
            Sign::Miles => " miles",
            Sign::Km => " km",
            Sign::SqFt => " sq ft",
            Sign::SqM => " m²",
            Sign::Gal => " gal",
            Sign::Liter => " L",
            Sign::Gpm => " gpm",
            Sign::GalMin => " gal/min",
            Sign::Lpm => " L/min",
        }
    }

    /// The reader has another system than this unit.
    fn is_foreign_to(self, p: UnitPrefs) -> bool {
        match self {
            Sign::InchMark | Sign::Inch | Sign::InHr => p.rain_mm,
            Sign::Mm | Sign::MmHr => !p.rain_mm,
            Sign::DegF | Sign::StepF => p.temp_c,
            Sign::DegC | Sign::StepC => !p.temp_c,
            Sign::Mph => p.wind_metric,
            Sign::Kph => !p.wind_metric,
            Sign::InHg => p.pressure_metric,
            Sign::HPa => !p.pressure_metric,
            Sign::Mile | Sign::Miles => p.distance_metric,
            Sign::Km => !p.distance_metric,
            Sign::SqFt => p.area_metric,
            Sign::SqM => !p.area_metric,
            // Settings has one choice for water, and rain names it.
            Sign::Gal | Sign::Gpm | Sign::GalMin => p.rain_mm,
            Sign::Liter | Sign::Lpm => !p.rain_mm,
        }
    }
}

/// A measurement as one sentence says it: how many digits, in which unit.
/// It has no `Display` either; a [`Text`] shows it.
#[derive(Clone, Copy, Debug)]
pub struct Said {
    sign: Sign,
    digits: u8,
    bare: bool,
    value: f64,
}

impl Said {
    fn new(sign: Sign, digits: u8, value: f64) -> Self {
        Self {
            sign,
            digits,
            bare: false,
            value,
        }
    }

    /// The number alone, for a second value beside one that names the unit:
    /// "peak 30 mph > 10 + 5".
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// The unit in words where a sentence reads better so: `0.80 in` per week,
    /// `10 miles` away, `2.0 gal/min`. The others are said one way only.
    pub fn spelled(mut self) -> Self {
        self.sign = match self.sign {
            Sign::InchMark => Sign::Inch,
            Sign::Mile => Sign::Miles,
            Sign::Gpm => Sign::GalMin,
            sign => sign,
        };
        self
    }

    /// The same measurement in the other system, with as many digits as the
    /// value really has: 0.20" is 5.1 mm and 10 mph is 16 km/h.
    fn in_other_system(self) -> Self {
        let (v, n) = (self.value, self.digits);
        let (sign, digits, value) = match self.sign {
            Sign::InchMark | Sign::Inch => (Sign::Mm, n.saturating_sub(1), units::in_to_mm(v)),
            Sign::Mm => (Sign::InchMark, n + 1, units::mm_to_in(v)),
            Sign::InHr => (Sign::MmHr, n.saturating_sub(1), units::in_to_mm(v)),
            Sign::MmHr => (Sign::InHr, n + 1, units::mm_to_in(v)),
            Sign::DegF => (Sign::DegC, n, units::f_to_c(v)),
            Sign::DegC => (Sign::DegF, n, units::c_to_f(v)),
            Sign::StepF => (Sign::StepC, n, units::f_step_to_c(v)),
            Sign::StepC => (Sign::StepF, n, units::c_step_to_f(v)),
            Sign::Mph => (Sign::Kph, n, units::mph_to_kph(v)),
            Sign::Kph => (Sign::Mph, n, units::kph_to_mph(v)),
            Sign::InHg => (Sign::HPa, 0, units::inhg_to_hpa(v)),
            Sign::HPa => (Sign::InHg, 2, units::hpa_to_inhg(v)),
            Sign::Mile | Sign::Miles => (Sign::Km, n, units::mi_to_km(v)),
            // A mile is more than a kilometer, so 1 km is 0.6 miles, not 1.
            Sign::Km => (Sign::Mile, n.max(u8::from(v < 10.0)), units::km_to_mi(v)),
            Sign::SqFt => (Sign::SqM, n, units::sqft_to_sqm(v)),
            Sign::SqM => (Sign::SqFt, n, units::sqm_to_sqft(v)),
            Sign::Gal => (Sign::Liter, n, units::gal_to_l(v)),
            Sign::Liter => (Sign::Gal, n, units::l_to_gal(v)),
            Sign::Gpm | Sign::GalMin => (Sign::Lpm, n, units::gal_to_l(v)),
            Sign::Lpm => (Sign::Gpm, n, units::l_to_gal(v)),
        };
        let mut other = Self {
            sign,
            digits,
            bare: self.bare,
            value,
        };
        // 31.9°F is 0°C, not -0°C.
        if other
            .number()
            .bytes()
            .all(|b| matches!(b, b'-' | b'0' | b'.'))
        {
            other.value = 0.0;
        }
        other
    }

    fn for_reader(self, p: UnitPrefs) -> Self {
        if self.sign.is_foreign_to(p) {
            self.in_other_system()
        } else {
            self
        }
    }

    fn number(self) -> String {
        if self.value.is_finite() {
            format!("{:.*}", usize::from(self.digits), self.value)
        } else {
            UNKNOWN.into()
        }
    }

    fn write_to(self, out: &mut String) {
        out.push_str(&self.number());
        if !self.bare {
            out.push_str(self.sign.written());
        }
    }

    /// The inside of a mark: `q2:0.25`, or `mph0b:5` without its unit.
    fn mark(self) -> String {
        let bare = if self.bare { "b" } else { "" };
        let value = if self.value.is_finite() {
            self.value.to_string()
        } else {
            UNKNOWN.into()
        };
        format!("{}{}{bare}:{value}", self.sign.code(), self.digits)
    }

    fn from_mark(mark: &str) -> Option<Self> {
        let (kind, value) = mark.split_once(':')?;
        let (kind, bare) = match kind.strip_suffix('b') {
            Some(kind) => (kind, true),
            None => (kind, false),
        };
        let digits = kind.chars().next_back()?.to_digit(10)?;
        let code = &kind[..kind.len() - 1];
        Some(Self {
            sign: Sign::ALL.into_iter().find(|sign| sign.code() == code)?,
            digits: u8::try_from(digits).ok()?,
            bare,
            value: if value == UNKNOWN {
                f64::NAN
            } else {
                value.parse().ok()?
            },
        })
    }
}

/// What a sentence calls a value nobody reported.
const UNKNOWN: &str = "unknown";

/// What may stand in a sentence: a measurement as a value, everything that
/// prints as words.
pub trait Say {
    fn say(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result;
}

impl<T: fmt::Display + ?Sized> Say for T {
    fn say(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words = match (f.width(), f.precision()) {
            (Some(w), _) if f.sign_aware_zero_pad() => format!("{self:0w$}"),
            (Some(w), Some(p)) => format!("{self:w$.p$}"),
            (Some(w), None) => format!("{self:w$}"),
            (None, Some(p)) => format!("{self:.p$}"),
            (None, None) => format!("{self}"),
        };
        f.write_str(&without_marks(&words))
    }
}

impl Say for Said {
    fn say(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{OPEN}{}{SHUT}", self.mark())
    }
}

impl Say for Text {
    fn say(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lets `format!` place what [`Say`] writes. Only [`say!`](crate::say) uses it.
#[doc(hidden)]
pub struct Place<'a, T: ?Sized>(pub &'a T);

impl<T: Say + ?Sized> fmt::Display for Place<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.say(f)
    }
}

/// Every place of a sentence is `{}` or `{:...}`, so every value goes through
/// [`Say`]. A name inside the sentence would go around it.
#[doc(hidden)]
pub const fn check_places(sentence: &str) {
    let bytes = sentence.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            assert!(
                i + 1 < bytes.len() && matches!(bytes[i + 1], b'}' | b':' | b'{'),
                "say! takes its values after the sentence, not by name inside it"
            );
            if bytes[i + 1] == b'{' {
                i += 1;
            }
        }
        i += 1;
    }
}

/// A sentence without values has no place for one.
#[doc(hidden)]
pub const fn check_words(sentence: &str) {
    let bytes = sentence.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] != b'{', "say! got no value for this place");
        i += 1;
    }
}

/// A sentence that carries its values: `say!("low {}", low.whole())`. Written
/// like `format!`, except that a value never stands by name inside the
/// sentence. The result is a [`Text`](crate::measure::Text).
#[macro_export]
macro_rules! say {
    ($sentence:literal $(,)?) => {{
        const _: () = $crate::measure::check_words($sentence);
        $crate::measure::Text::from($sentence)
    }};
    ($sentence:literal, $($value:expr),+ $(,)?) => {{
        const _: () = $crate::measure::check_places($sentence);
        $crate::measure::Text::said(format!(
            $sentence,
            $($crate::measure::Place(&$value)),+
        ))
    }};
}

/// A sentence with its values. It has no `Display`: [`Text::show`] takes the
/// reader's units, [`Text::canonical`] writes the records' wording.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Text(String);

/// Words, exactly as they are.
impl From<&str> for Text {
    fn from(words: &str) -> Self {
        Self(without_marks(words))
    }
}

/// Words, exactly as they are.
impl From<String> for Text {
    fn from(words: String) -> Self {
        Self::from(words.as_str())
    }
}

impl Text {
    #[doc(hidden)]
    pub fn said(marked: String) -> Self {
        let text = Self(marked);
        #[cfg(test)]
        reads_in_both_systems(&text);
        text
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds words or another sentence at the end.
    pub fn push(&mut self, more: impl Into<Text>) {
        self.0.push_str(&more.into().0);
    }

    /// The sentence as this reader sees it.
    pub fn show(&self, p: UnitPrefs) -> String {
        self.write(|said| said.for_reader(p))
    }

    /// The sentence as the records keep it: the same for every reader.
    pub fn canonical(&self) -> String {
        self.write(|said| said)
    }

    /// The sentence for everyone in the house, where no page can ask who
    /// reads: the API, MQTT and notifications.
    pub fn for_household(&self, units: Units) -> String {
        match units {
            Units::Imperial => self.canonical(),
            Units::Metric => self.show(units::METRIC),
        }
    }

    fn write(&self, as_read: impl Fn(Said) -> Said) -> String {
        let mut out = String::with_capacity(self.0.len());
        let mut rest = self.0.as_str();
        while let Some((words, marked)) = rest.split_once(OPEN) {
            out.push_str(words);
            let (mark, after) = marked.split_once(SHUT).unwrap_or((marked, ""));
            if let Some(said) = Said::from_mark(mark) {
                as_read(said).write_to(&mut out);
            }
            rest = after;
        }
        out.push_str(rest);
        out
    }

    fn has_values(&self) -> bool {
        self.0.contains(OPEN)
    }

    /// What travels beside the plain sentence: nothing when the plain words
    /// alone already say it.
    pub fn beside(self) -> Self {
        if self.has_values() || Self::from_record(&self.0).has_values() {
            self
        } else {
            Self::default()
        }
    }

    /// The two fields a sentence travels in: the plain words, and the `Text`
    /// beside them.
    pub fn fields(self) -> (String, Text) {
        (self.canonical(), self.beside())
    }

    /// The two fields of a sentence that may be missing.
    pub fn optional(sentence: Option<Text>) -> (Option<String>, Text) {
        sentence.map_or_else(Default::default, |text| {
            let (plain, beside) = text.fields();
            (Some(plain), beside)
        })
    }

    /// Adds words to a sentence that stands in its two fields.
    pub fn add(plain: &mut String, beside: &mut Text, more: &str) {
        plain.push_str(more);
        if !beside.is_empty() {
            beside.push(more);
        }
    }

    /// The two fields a list of sentences travels in. The second has a `Text`
    /// for every line, empty where the plain words say it all, or no lines.
    pub fn list(lines: Vec<Text>) -> (Vec<String>, Vec<Text>) {
        let (plain, mut beside): (Vec<_>, Vec<_>) = lines.into_iter().map(Text::fields).unzip();
        if beside.iter().all(Text::is_empty) {
            beside.clear();
        }
        (plain, beside)
    }

    /// The sentences of a list that travels in two fields.
    pub fn of_list(plain: &[String], beside: &[Text]) -> Vec<Self> {
        let none = Self::default();
        let beside = beside.iter().chain(std::iter::repeat(&none));
        plain
            .iter()
            .zip(beside)
            .map(|(plain, beside)| Self::of(plain, beside))
            .collect()
    }

    /// The sentence of a field that travels as plain words and, where they
    /// say less, a `Text` beside them.
    pub fn of(plain: &str, beside: &Text) -> Self {
        if beside.is_empty() {
            Self::from_record(plain)
        } else {
            beside.clone()
        }
    }

    /// Reads one of our own sentences back, as written before sentences
    /// carried their values. A number followed by one of our unit signs, with
    /// the digits we write it with, becomes a value. Everything else stays as
    /// it is.
    pub fn from_record(record: &str) -> Self {
        // A manual schedule held by frost leaves out the sign of the degree. The
        // sentence stands alone, or behind the owner's word to water anyway.
        const FROST: &str = "Freezing now (";
        let frost = record.rfind(FROST).and_then(|at| {
            let (now, floor) = record[at + FROST.len()..]
                .strip_suffix("F floor)")?
                .split_once("F, below the ")?;
            Some((&record[..at], now, floor))
        });
        if let Some((before, now, floor)) = frost {
            let signed = format!("{before}{FROST}{now}°F, below the {floor}°F floor)");
            return Self::from_pieces(pieces(&signed, OUR_SIGNS));
        }
        Self::from_pieces(pieces(record, OUR_SIGNS))
    }

    /// Reads a sentence that is part of the program, where a distance is one
    /// too: "an airport 5 to 30 miles away". A record may hold a person's
    /// words, so there a distance stays as it was typed.
    pub fn from_ours(words: &'static str) -> Self {
        Self::from_pieces(pieces(words, &[OUR_SIGNS, OUR_DISTANCES].concat()))
    }

    fn from_pieces(mut pieces: Vec<Piece<'_>>) -> Self {
        name_bare_numbers(&mut pieces);
        let mut marked = String::new();
        for piece in pieces {
            match piece {
                Piece::Words(words) => marked.push_str(&without_marks(words)),
                Piece::Number { said: Some(s), .. } => {
                    marked.push(OPEN);
                    marked.push_str(&s.mark());
                    marked.push(SHUT);
                }
                Piece::Number { token, .. } => marked.push_str(token),
            }
        }
        Self(marked)
    }
}

/// Something that carries sentences, each as plain words with a [`Text`] beside
/// them.
pub trait Sentences {
    /// Visits every sentence: the plain words and the `Text`.
    fn each_sentence(&mut self, visit: &mut dyn FnMut(&mut String, &mut Text));

    /// The plain words in the household's units, for a reader that no page
    /// serves: the API, MQTT and notifications. Inside the server they stay as
    /// the records keep them, so this is the last step before a sentence
    /// leaves. For an imperial household nothing changes.
    fn for_household(mut self, units: Units) -> Self
    where
        Self: Sized,
    {
        if units == Units::Metric {
            self.each_sentence(&mut |plain, beside| {
                let text = Text::of(plain, beside);
                *plain = text.for_household(units);
                *beside = text.beside();
            });
        }
        self
    }
}

/// The lines of a list that travels in two fields, for [`Sentences`].
pub(crate) fn each_line(
    plain: &mut [String],
    beside: &mut Vec<Text>,
    visit: &mut dyn FnMut(&mut String, &mut Text),
) {
    beside.resize(plain.len(), Text::default());
    for (plain, beside) in plain.iter_mut().zip(beside.iter_mut()) {
        visit(plain, beside);
    }
    if beside.iter().all(Text::is_empty) {
        beside.clear();
    }
}

impl<T: Sentences> Sentences for Vec<T> {
    fn each_sentence(&mut self, visit: &mut dyn FnMut(&mut String, &mut Text)) {
        for item in self {
            item.each_sentence(visit);
        }
    }
}

impl<T: Sentences> Sentences for Option<T> {
    fn each_sentence(&mut self, visit: &mut dyn FnMut(&mut String, &mut Text)) {
        if let Some(item) = self {
            item.each_sentence(visit);
        }
    }
}

/// Every sentence a test of this crate makes goes through here, so the cases
/// the engine is tested with are the sentences checked.
#[cfg(test)]
fn reads_in_both_systems(text: &Text) {
    for (units, reader) in [
        (Units::Imperial, units::IMPERIAL),
        (Units::Metric, units::METRIC),
    ] {
        let shown = text.show(reader);
        assert_eq!(foreign_unit(&shown, units), None, "{units:?}: {shown}");
    }
}

/// A unit in `shown` that this reader did not choose. For tests.
#[cfg(any(test, feature = "test-support"))]
pub fn foreign_unit(shown: &str, reader: Units) -> Option<&'static str> {
    let foreign: &[&'static str] = match reader {
        Units::Imperial => &[" mm", " cm", "°C", " km", " hPa", " m²", " L"],
        Units::Metric => &[
            "\"", " in", "°F", " mph", " inHg", " mi", " miles", " sq ft", " gal", " gpm",
        ],
    };
    foreign.iter().copied().find(|unit| {
        shown.match_indices(unit).any(|(at, _)| {
            let (before, after) = (&shown[..at], &shown[at + unit.len()..]);
            let a_value =
                before.ends_with(UNKNOWN) || before.ends_with(|c: char| c.is_ascii_digit());
            let more_letters = after.starts_with(char::is_alphanumeric);
            // "3 in the last week" counts something.
            let a_count = *unit == " in"
                && [" the ", " this ", " a ", " one "]
                    .iter()
                    .any(|word| after.starts_with(word));
            a_value && !more_letters && !a_count
        })
    })
}

fn without_marks(words: &str) -> String {
    words.replace([OPEN, SHUT], "")
}

/// A record, cut at its numbers.
enum Piece<'a> {
    Words(&'a str),
    Number {
        token: &'a str,
        value: f64,
        digits: u8,
        /// The value it stands for, its unit sign included.
        said: Option<Said>,
    },
}

fn pieces<'a>(record: &'a str, signs: &[Written]) -> Vec<Piece<'a>> {
    let mut pieces = Vec::new();
    let (mut words_from, mut i) = (0, 0);
    while i < record.len() {
        let Some(len) = number_at(record, i) else {
            i += record[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let token = &record[i..i + len];
        let value = token.parse().unwrap_or(f64::NAN);
        let digits = token.split_once('.').map_or(0, |(_, d)| d.len());
        let digits = u8::try_from(digits).unwrap_or(u8::MAX);
        let after = &record[i + len..];
        let said = sign_after(after, signs, token == UNKNOWN, digits)
            .map(|(sign, digits)| Said::new(sign, digits, value));
        if words_from < i {
            pieces.push(Piece::Words(&record[words_from..i]));
        }
        pieces.push(Piece::Number {
            token,
            value,
            digits,
            said,
        });
        i += len + said.map_or(0, |said| said.sign.written().len());
        words_from = i;
    }
    if words_from < record.len() {
        pieces.push(Piece::Words(&record[words_from..]));
    }
    pieces
}

/// The length of the number that starts at `i`, if one does: a whole number
/// or decimals, standing by itself, or the word for a missing one.
fn number_at(record: &str, i: usize) -> Option<usize> {
    let before = record[..i].chars().next_back();
    if before.is_some_and(|c| c.is_alphanumeric() || ".,:/_-#".contains(c)) {
        return None;
    }
    let rest = &record[i..];
    let len = if rest.starts_with(UNKNOWN) {
        UNKNOWN.len()
    } else {
        let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let minus = usize::from(rest.starts_with('-'));
        let whole = digits(&rest[minus..]);
        if whole == 0 || (whole > 1 && rest[minus..].starts_with('0')) {
            return None;
        }
        let point = minus + whole;
        match rest[point..].strip_prefix('.').map(digits) {
            Some(decimals) if decimals > 0 => point + 1 + decimals,
            _ => point,
        }
    };
    let mut after = rest[len..].chars();
    match (after.next(), after.next()) {
        (Some(c), _) if c.is_alphanumeric() || c == '_' => None,
        (Some('.' | ',' | ':' | '/' | '-'), Some(c)) if c.is_ascii_digit() => None,
        _ => Some(len),
    }
}

/// A sign, and the fewest and the most digits we write it with.
type Written = (Sign, u8, u8);

/// The units our records name. The longer sign first: " in/hr" starts like
/// " in".
const OUR_SIGNS: &[Written] = &[
    (Sign::InchMark, 2, 2),
    (Sign::InHr, 1, 2),
    (Sign::MmHr, 0, 1),
    (Sign::Inch, 1, 2),
    (Sign::Mm, 0, 1),
    (Sign::DegF, 0, 1),
    (Sign::Mph, 0, 1),
];
const OUR_DISTANCES: &[Written] = &[(Sign::Miles, 0, 1), (Sign::Km, 0, 1)];

/// The unit sign that `after` starts with, and the digits the value is said
/// with. Only the digits we write a unit with count, so a person's `Zone 4"`
/// or `1 in` stays theirs.
fn sign_after(after: &str, signs: &[Written], unknown: bool, digits: u8) -> Option<(Sign, u8)> {
    let (sign, fewest, most) = signs.iter().copied().find(|(sign, ..)| {
        after.strip_prefix(sign.written()).is_some_and(|rest| {
            !rest.starts_with(|c: char| c.is_alphanumeric() || "-_/\"".contains(c))
        })
    })?;
    let rest = &after[sign.written().len()..];
    if sign == Sign::Inch {
        // "in" the word: "0.25 in the last 3 days".
        let next = rest.trim_start().split(' ').next().unwrap_or("");
        if unknown || matches!(next, "the" | "a" | "an" | "this" | "that" | "each" | "your") {
            return None;
        }
    }
    // The margin of a check is a distance on the scale, not a place on it.
    let sign = match sign {
        Sign::DegF if rest.starts_with(" past the ") || rest.starts_with(" of headroom ") => {
            Sign::StepF
        }
        sign => sign,
    };
    if unknown {
        return Some((sign, fewest));
    }
    (fewest..=most).contains(&digits).then_some((sign, digits))
}

/// Our sentences name a unit once and leave a second number bare: "peak 30
/// mph > 10 + 5", "0.05 in/hr vs 0.01 threshold", "5.0 of 12.0 mm".
fn name_bare_numbers(pieces: &mut [Piece<'_>]) {
    for i in 0..pieces.len() {
        let Piece::Number {
            said: Some(named),
            digits,
            ..
        } = pieces[i]
        else {
            continue;
        };
        match named.sign {
            Sign::Mm | Sign::Inch if i >= 2 && digits > 0 => {
                if matches!(pieces[i - 1], Piece::Words(" of " | " to ")) {
                    name_bare(&mut pieces[i - 2], named.sign, digits);
                }
            }
            Sign::Miles | Sign::Km if i >= 2 => {
                if let (Piece::Number { digits, .. }, Piece::Words(" to ")) =
                    (&pieces[i - 2], &pieces[i - 1])
                {
                    let digits = *digits;
                    name_bare(&mut pieces[i - 2], named.sign, digits);
                }
            }
            Sign::Mph => {
                let mut at = i;
                for between in [
                    &[
                        " > ",
                        " in the run window > ",
                        " today vs ",
                        " in the run window vs ",
                    ][..],
                    &[" + ", "+"],
                    &[" (day peak "],
                ] {
                    let known =
                        matches!(pieces.get(at + 1), Some(Piece::Words(w)) if between.contains(w));
                    if !known || at + 2 >= pieces.len() {
                        break;
                    }
                    name_bare(&mut pieces[at + 2], Sign::Mph, 0);
                    at += 2;
                }
            }
            Sign::InHr => {
                let threshold = matches!(pieces.get(i + 1), Some(Piece::Words(" vs ")))
                    && matches!(pieces.get(i + 3), Some(Piece::Words(w)) if w.starts_with(" threshold"));
                if threshold {
                    name_bare(&mut pieces[i + 2], Sign::InHr, 2);
                }
            }
            _ => {}
        }
    }
}

fn name_bare(piece: &mut Piece<'_>, sign: Sign, as_digits: u8) {
    if let Piece::Number {
        value,
        digits,
        said: said @ None,
        ..
    } = piece
    {
        if *digits == as_digits {
            *said = Some(Said::new(sign, as_digits, *value).bare());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::{IMPERIAL, METRIC};

    /// Both readers and the record.
    fn read(text: &Text) -> [String; 3] {
        [text.canonical(), text.show(IMPERIAL), text.show(METRIC)]
    }

    /// One value alone.
    fn one(said: Said) -> [String; 3] {
        read(&say!("{}", said))
    }

    #[test]
    fn a_quantity_reads_in_both_systems() {
        assert!((Depth::inches(1.0).as_mm() - 25.4).abs() < 1e-9);
        assert!((Depth::mm(25.4).as_inches() - 1.0).abs() < 1e-9);
        assert!((RainRate::mm_per_hour(50.8).as_inches_per_hour() - 2.0).abs() < 1e-9);
        assert!((Temp::celsius(100.0).as_f() - 212.0).abs() < 1e-9);
        assert!(Temp::fahrenheit(32.0).as_c().abs() < 1e-9);
        assert!((Speed::mph(10.0).as_kph() - 16.09344).abs() < 1e-9);
        assert!((Pressure::hpa(1013.25).as_inhg() - 29.92).abs() < 0.005);
        assert!((Distance::miles(5.0).as_km() - 8.04672).abs() < 1e-9);
        assert!((Area::square_feet(500.0).as_square_meters() - 46.45152).abs() < 1e-9);
        assert!((Volume::gallons(1.0).as_liters() - 3.785_411_784).abs() < 1e-9);
        assert!(
            (Flow::liters_per_minute(3.785_411_784).as_gallons_per_minute() - 1.0).abs() < 1e-9
        );
        // The unit a figure was given in keeps it to the last bit.
        for mm in [0.25, 0.75, 5.1, 12.45, 1.0 / 3.0] {
            assert_eq!(Depth::mm(mm).as_mm(), mm);
        }
    }

    #[test]
    fn a_difference_has_no_offset() {
        assert!((TempStep::fahrenheit(9.0).as_c() - 5.0).abs() < 1e-9);
        assert!((TempStep::celsius(5.0).as_f() - 9.0).abs() < 1e-9);
        assert_eq!(one(TempStep::fahrenheit(9.0).whole())[2], "5°C");
        assert_eq!(one(Temp::fahrenheit(9.0).whole())[2], "-13°C");
        assert_eq!(one(TempStep::fahrenheit(0.0).whole())[2], "0°C");
    }

    #[test]
    fn a_foreign_unit_is_found() {
        for (shown, imperial, metric) in [
            ("Rain (0.25\" >= 6.4 mm)", Some(" mm"), Some("\"")),
            ("1.0 in per week", None, Some(" in")),
            ("0.05 in/hr, 3 mi away", None, Some(" in")),
            ("30°F and 16 km/h", Some(" km"), Some("°F")),
            ("unknown mph", None, Some(" mph")),
            ("5 L of water", Some(" L"), None),
            ("5 in the last week, 3 minutes, 2 Lawns", None, None),
        ] {
            assert_eq!(foreign_unit(shown, Units::Imperial), imperial, "{shown}");
            assert_eq!(foreign_unit(shown, Units::Metric), metric, "{shown}");
        }
    }

    /// Every way to say a value, and the digits it keeps in the other system.
    #[test]
    fn the_digits_follow_the_value() {
        for (said, imperial, metric) in [
            (Depth::inches(0.2).hundredths(), "0.20\"", "5.1 mm"),
            (Depth::inches(1.5).tenths(), "1.5\"", "38 mm"),
            (
                Depth::inches(0.8).hundredths().spelled(),
                "0.80 in",
                "20.3 mm",
            ),
            (Depth::inches(1.0).tenths().spelled(), "1.0 in", "25 mm"),
            (Depth::mm(5.1).tenths_mm(), "0.20\"", "5.1 mm"),
            (Depth::mm(300.0).whole_mm(), "11.8\"", "300 mm"),
            (Depth::inches(0.2).hundredths().bare(), "0.20", "5.1"),
            (
                RainRate::inches_per_hour(0.05).hundredths(),
                "0.05 in/hr",
                "1.3 mm/hr",
            ),
            (
                RainRate::mm_per_hour(12.7).tenths_mm(),
                "0.50 in/hr",
                "12.7 mm/hr",
            ),
            (
                RainRate::mm_per_hour(12.7).whole_mm(),
                "0.5 in/hr",
                "13 mm/hr",
            ),
            (Temp::fahrenheit(30.0).whole(), "30°F", "-1°C"),
            (Temp::fahrenheit(33.0).tenths(), "33.0°F", "0.6°C"),
            (Temp::celsius(-10.0).whole(), "14°F", "-10°C"),
            (Speed::mph(10.0).whole(), "10 mph", "16 km/h"),
            (Speed::mph(20.0).tenths(), "20.0 mph", "32.2 km/h"),
            (Pressure::inhg(29.92).hundredths(), "29.92 inHg", "1013 hPa"),
            (Distance::miles(10.0).whole(), "10 mi", "16 km"),
            (Distance::miles(5.0).tenths(), "5.0 mi", "8.0 km"),
            (Area::square_feet(500.0).whole(), "500 sq ft", "46 m²"),
            (Volume::gallons(120.0).whole(), "120 gal", "454 L"),
            (Volume::gallons(1.5).tenths(), "1.5 gal", "5.7 L"),
            (
                Flow::gallons_per_minute(3.5).tenths(),
                "3.5 gpm",
                "13.2 L/min",
            ),
        ] {
            let [_, for_imperial, for_metric] = one(said);
            assert_eq!(for_imperial, imperial);
            assert_eq!(for_metric, metric);
        }
    }

    #[test]
    fn a_unit_goes_there_and_back() {
        for sign in Sign::ALL {
            let said = Said::new(sign, 1, 12.3);
            let back = said.in_other_system().in_other_system();
            assert!((back.value - 12.3).abs() < 1e-9, "{sign:?}");
            assert_ne!(
                sign.is_foreign_to(IMPERIAL),
                sign.is_foreign_to(METRIC),
                "{sign:?}"
            );
            let marked = Said::from_mark(&said.bare().mark()).expect("its own mark");
            assert_eq!((marked.sign, marked.digits, marked.bare), (sign, 1, true));
            assert_eq!(marked.value, 12.3);
        }
    }

    #[test]
    fn zero_and_below_are_values_and_a_missing_one_is_unknown() {
        assert_eq!(
            one(Depth::inches(0.0).hundredths()),
            ["0.00\"", "0.00\"", "0.0 mm"]
        );
        assert_eq!(one(Temp::fahrenheit(0.0).whole()), ["0°F", "0°F", "-18°C"]);
        assert_eq!(one(Temp::fahrenheit(-4.0).whole())[2], "-20°C");
        // Rounded to nothing, a value has no sign.
        assert_eq!(one(Temp::fahrenheit(31.9).whole())[2], "0°C");
        assert_eq!(one(Temp::fahrenheit(31.99).tenths())[2], "0.0°C");
        for missing in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(
                one(RainRate::inches_per_hour(missing).hundredths()),
                ["unknown in/hr", "unknown in/hr", "unknown mm/hr"]
            );
        }
    }

    #[test]
    fn a_sentence_carries_values_words_and_sentences() {
        let low = Temp::fahrenheit(30.0);
        let reason = say!(
            "Freeze risk now ({} < {})",
            low.whole(),
            Temp::fahrenheit(36.0).whole()
        );
        let whole = say!(
            "{:.1}% in {}: {}",
            12.34,
            "Front \u{F8F0}q2:9\u{F8F1} yard",
            reason
        );
        assert_eq!(
            read(&whole),
            [
                "12.3% in Front q2:9 yard: Freeze risk now (30°F < 36°F)",
                "12.3% in Front q2:9 yard: Freeze risk now (30°F < 36°F)",
                "12.3% in Front q2:9 yard: Freeze risk now (-1°C < 2°C)",
            ]
        );
        let mut more = say!("Paused");
        more.push("; ");
        more.push(reason);
        assert_eq!(more.show(METRIC), "Paused; Freeze risk now (-1°C < 2°C)");
        assert_eq!(say!("{{{:02}}}", 7).canonical(), "{07}");
        assert_eq!(more.for_household(Units::Imperial), more.canonical());
        assert_eq!(more.for_household(Units::Metric), more.show(METRIC));
    }

    #[test]
    fn a_reader_may_mix_the_systems() {
        let both = say!(
            "{} at {}",
            Depth::inches(0.2).hundredths(),
            Temp::fahrenheit(50.0).whole()
        );
        let mixed = UnitPrefs {
            temp_c: true,
            ..IMPERIAL
        };
        assert_eq!(both.show(mixed), "0.20\" at 10°C");
    }

    #[test]
    fn it_travels_as_one_string() {
        let text = say!("low {}", Temp::fahrenheit(29.53).tenths());
        let wire = serde_json::to_string(&text).unwrap();
        assert_eq!(serde_json::from_str::<Text>(&wire).unwrap(), text);
        // A mark from a newer build, or one cut short, leaves the words.
        assert_eq!(
            Text::said("a \u{F8F0}zz1:2\u{F8F1}b".into()).show(METRIC),
            "a b"
        );
        assert_eq!(
            Text::said("a \u{F8F0}q2:0.2".into()).show(IMPERIAL),
            "a 0.20\""
        );
    }

    /// Sentences of earlier versions, as the records hold them.
    #[test]
    fn a_record_reads_in_the_readers_units() {
        for (record, metric) in [
            (
                "Freeze risk now (30°F < 36°F)",
                "Freeze risk now (-1°C < 2°C)",
            ),
            (
                "Soil frost (33.0°F < 35°F threshold)",
                "Soil frost (0.6°C < 2°C threshold)",
            ),
            (
                "Wind too high now (20.0 mph > 10 mph)",
                "Wind too high now (32.2 km/h > 16 km/h)",
            ),
            (
                "Windy day forecast (peak 30 mph > 10 + 5)",
                "Windy day forecast (peak 48 km/h > 16 + 8)",
            ),
            (
                "Windy while the yard waters (peak 30 mph in the run window > 10 + 5)",
                "Windy while the yard waters (peak 48 km/h in the run window > 16 + 8)",
            ),
            (
                "peak 12 mph today vs 10+5 (day peak 20)",
                "peak 19 km/h today vs 16+8 (day peak 32)",
            ),
            (
                "peak 12 mph in the run window vs 10+5 (day peak 20)",
                "peak 19 km/h in the run window vs 16+8 (day peak 32)",
            ),
            ("0.05 in/hr vs 0.01 threshold", "1.3 mm/hr vs 0.3 threshold"),
            (
                "unknown in/hr vs 0.01 threshold",
                "unknown mm/hr vs 0.3 threshold",
            ),
            (
                "Already wet (0.30\" rain in the last 3 days)",
                "Already wet (7.6 mm rain in the last 3 days)",
            ),
            (
                "0.40\" \u{d7} 85% = 0.34\" vs 0.25\"",
                "10.2 mm \u{d7} 85% = 8.6 mm vs 6.3 mm",
            ),
            (
                "held to the weekly ceiling: 0.80 in of the 1.00 in target delivered",
                "held to the weekly ceiling: 20.3 mm of the 25.4 mm target delivered",
            ),
            (
                "Demand is 1.2 in per week gross",
                "Demand is 30 mm per week gross",
            ),
            ("skipped, 9°F past the line", "skipped, 5°C past the line"),
            (
                "3°F of headroom before this skips",
                "2°C of headroom before this skips",
            ),
            (
                "Freeze risk during the run (31°F < 36°F)",
                "Freeze risk during the run (-1°C < 2°C)",
            ),
        ] {
            let text = Text::from_record(record);
            assert_eq!(text.show(METRIC), metric);
            assert_eq!(text.show(IMPERIAL), record);
            assert_eq!(text.canonical(), record);
        }
        for (record, imperial) in [
            (
                "covered by rain (5.0 of 12.0 mm expected)",
                "covered by rain (0.20 of 0.47\" expected)",
            ),
            ("Depletion is 5.0 to 12.0 mm", "Depletion is 0.20 to 0.47\""),
            ("roots reach 300 mm", "roots reach 11.8\""),
        ] {
            let text = Text::from_record(record);
            assert_eq!(text.show(IMPERIAL), imperial);
            assert_eq!(text.show(METRIC), record);
            assert_eq!(text.canonical(), record);
        }
    }

    /// Names, dates, counts and a person's own words are not measurements.
    #[test]
    fn words_with_numbers_stay_words() {
        for words in [
            "",
            "Paused until 2026-10-12 06:00",
            "Zone 4\" pop-ups",
            "Bed 1 in front",
            "2 of 3 sessions in July",
            "0.25 in the last 3 days",
            "Tighten to 0.5 in-line drip",
            "v1.2.3 in place",
            "Humidity 61% for 3 days",
            "Station WX-30 mph sensor",
            "Bay 07 mm fittings",
            "5 > 3 + 2",
            "unknown in the shed",
            "12.345 mm bore",
            "Grüße aus Köln, 5 Grad",
        ] {
            let text = Text::from_record(words);
            assert!(!text.has_values(), "{words}");
            assert_eq!(text.show(METRIC), words);
            assert!(Text::from(words).beside().is_empty(), "{words}");
        }
    }

    /// The records of a manual schedule say "30F".
    #[test]
    fn a_frost_hold_without_the_degree_sign_is_read_too() {
        let [record, imperial, metric] = read(&Text::from_record(
            "Freezing now (30F, below the 32F floor)",
        ));
        assert_eq!(record, "Freezing now (30°F, below the 32°F floor)");
        assert_eq!(imperial, record);
        assert_eq!(metric, "Freezing now (-1°C, below the 0°C floor)");
        // The owner may have it water all the same.
        let waived = "Weather safety waived (freeze_now): watering anyway. Freezing now (30F, \
                      below the 32F floor)";
        assert_eq!(
            Text::from_record(waived).show(METRIC),
            "Weather safety waived (freeze_now): watering anyway. Freezing now (-1°C, below the \
             0°C floor)"
        );
    }

    #[test]
    fn a_distance_is_read_only_in_the_programs_own_words() {
        let shown = |words: &'static str| read(&Text::from_ours(words));
        assert_eq!(
            shown("Often an airport 5 to 30 miles away."),
            [
                "Often an airport 5 to 30 miles away.",
                "Often an airport 5 to 30 miles away.",
                "Often an airport 8 to 48 km away."
            ]
        );
        assert_eq!(
            shown("A cell of 0.5 to 2 km, or 1 km, or 13 km."),
            [
                "A cell of 0.5 to 2 km, or 1 km, or 13 km.",
                "A cell of 0.3 to 1.2 mi, or 0.6 mi, or 8 mi.",
                "A cell of 0.5 to 2 km, or 1 km, or 13 km."
            ]
        );
        let theirs = "Skip when the parade is 5 miles away";
        assert_eq!(read(&Text::from_record(theirs)), [theirs; 3]);
    }

    /// A person's sentence that looks like ours travels as a `Text` of words,
    /// so nothing in it changes.
    #[test]
    fn a_persons_words_are_not_converted() {
        let theirs = Text::from("Too hot for the roses, 95°F");
        let beside = theirs.clone().beside();
        assert_eq!(beside, theirs);
        let read = Text::of("Too hot for the roses, 95°F", &beside);
        assert_eq!(read.show(METRIC), "Too hot for the roses, 95°F");
        let record = Text::of("Freeze risk now (30°F < 36°F)", &Text::default());
        assert_eq!(record.show(METRIC), "Freeze risk now (-1°C < 2°C)");
    }

    #[test]
    fn a_sentence_travels_in_two_fields() {
        struct Two(String, Text);
        impl Sentences for Two {
            fn each_sentence(&mut self, visit: &mut dyn FnMut(&mut String, &mut Text)) {
                visit(&mut self.0, &mut self.1);
            }
        }
        let low = say!("low {}", Temp::fahrenheit(29.53).whole());
        let (mut plain, mut beside) = low.clone().fields();
        Text::add(&mut plain, &mut beside, "; and dry");
        assert_eq!(plain, "low 30°F; and dry");
        assert_eq!(beside.canonical(), plain);

        let home = Two(plain.clone(), beside.clone()).for_household(Units::Imperial);
        assert_eq!((&home.0, &home.1), (&plain, &beside));
        let home = Some(vec![Two(plain.clone(), beside)]).for_household(Units::Metric);
        let home = home.unwrap().remove(0);
        assert_eq!(home.0, "low -1°C; and dry");
        assert_eq!(home.1.show(IMPERIAL), plain);
        // An old record has no `Text` and gets one, so a device with its own
        // units still reads it.
        let old = Two("low 30°F".into(), Text::default()).for_household(Units::Metric);
        assert_eq!(
            (old.0.as_str(), old.1.canonical()),
            ("low -1°C", "low 30°F".into())
        );
        // A list keeps one `Text` for each line, or none at all.
        let (plain, beside) = Text::list(vec!["Dry".into(), low.clone()]);
        assert_eq!(plain, ["Dry", "low 30°F"]);
        assert_eq!(beside, [Text::default(), low.clone()]);
        assert_eq!(Text::of_list(&plain, &beside), ["Dry".into(), low]);
        assert_eq!(Text::list(vec!["Dry".into()]).1, []);
        assert_eq!(Text::optional(None), (None, Text::default()));
        assert_eq!(
            Text::optional(Some(beside[1].clone())),
            (Some(plain[1].clone()), beside[1].clone())
        );
        // Words without a value stay one field.
        let (plain, mut beside) = say!("Paused").fields();
        assert!(beside.is_empty());
        Text::add(&mut String::new(), &mut beside, "; later");
        assert!(beside.is_empty(), "{plain}");
    }

    /// `T` does not have the trait: the second line only finds one candidate
    /// then, and does not compile once there are two.
    macro_rules! assert_not_impl {
        ($t:ty: $($bound:tt)+) => {{
            trait Candidate<A> {
                fn found() {}
            }
            impl<T: ?Sized> Candidate<()> for T {}
            impl<T: ?Sized + $($bound)+> Candidate<u8> for T {}
            <$t as Candidate<_>>::found();
        }};
    }

    /// The same as the `compile_fail` examples above, for a run without doc
    /// tests. This function compiling is the test.
    #[test]
    fn no_value_prints_or_changes_kind_by_itself() {
        macro_rules! each {
            ($($t:ident),+) => {$(
                assert_not_impl!($t: std::fmt::Display);
                assert_not_impl!($t: std::ops::Deref);
                assert_not_impl!($t: From<f64>);
                assert_not_impl!(f64: From<$t>);
            )+};
        }
        each!(Depth, RainRate, Temp, TempStep, Speed, Pressure, Distance, Area, Volume, Flow);
        assert_not_impl!(Said: std::fmt::Display);
        assert_not_impl!(Text: std::fmt::Display);
        assert_not_impl!(Temp: From<Depth>);
        assert_not_impl!(Temp: From<TempStep>);
        assert_not_impl!(TempStep: From<Temp>);
    }

    #[test]
    #[should_panic(expected = "after the sentence")]
    fn a_name_inside_a_sentence_is_refused() {
        check_places("Freeze risk now ({low})");
    }
}
