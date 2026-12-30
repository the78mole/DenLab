//! Physical values with a unit, such as `12 V` or `500 mA`.
//!
//! @relation(MOD-005, scope=file)

use std::fmt;
use std::str::FromStr;

/// Splits `text` into number and unit and converts it to the base unit.
fn parse(text: &str, unit: &str, example: &str) -> Result<f64, String> {
    let text = text.trim();
    let hint = format!("expected a value in {unit}, such as \"{example}\"");
    let Some(rest) = text.strip_suffix(unit) else {
        return Err(match text.parse::<f64>() {
            Ok(_) => format!("\"{text}\" has no unit, {hint}"),
            Err(_) => format!("\"{text}\" is not valid, {hint}"),
        });
    };
    let (number, factor): (&str, f64) = match rest.chars().last() {
        Some('µ' | 'μ' | 'u') => (rest, 1e-6),
        Some('m') => (rest, 1e-3),
        Some('k') => (rest, 1e3),
        // Not for the others: "5 MV" is rather a wrong "5 mV".
        Some('M') if unit == "Hz" => (rest, 1e6),
        _ => (rest, 1.0),
    };
    let number = if factor == 1.0 {
        number
    } else {
        &number[..number.len() - number.chars().last().map_or(0, char::len_utf8)]
    };
    let number = number.trim();
    // `parse` would also accept "inf" and "NaN".
    let plain = number
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
    match number.parse::<f64>() {
        Ok(value) if plain && value < 0.0 => Err(format!("\"{text}\" must not be negative")),
        // Dividing is exact where multiplying by 0.001 is not: 100 mA is 0.1 A.
        Ok(value) if plain && value.is_finite() => Ok(if factor < 1.0 {
            value / (1.0 / factor).round()
        } else {
            value * factor
        }),
        _ => Err(format!("\"{text}\" is not valid, {hint}")),
    }
}

/// Rounded to 1e-6, without trailing zeros.
fn show(value: f64, unit: &str) -> String {
    let (factor, prefix) = match value.abs() {
        value if unit == "Hz" && value >= 1e6 => (1e6, "M"),
        value if unit == "Hz" && value >= 1e3 => (1e3, "k"),
        _ => (1.0, ""),
    };
    format!("{} {prefix}{unit}", (value / factor * 1e6).round() / 1e6)
}

/// Like `parse`, for a value that can be negative.
fn parse_signed(text: &str, unit: &str, example: &str) -> Result<f64, String> {
    match text.trim().strip_prefix('-') {
        Some(value) => Ok(-parse(value, unit, example)?),
        None => parse(text, unit, example),
    }
}

/// Like `parse`, also in nanoseconds.
fn parse_short(text: &str, unit: &str, example: &str) -> Result<f64, String> {
    match text.trim().strip_suffix("ns") {
        // Exact, like the other prefixes: 200 ns is 2e-7 s.
        Some(number) => Ok(parse(&format!("{number} s"), unit, example)? / 1e9),
        None => parse(text, unit, example),
    }
}

/// With a prefix, because rounding to 1e-6 s would change a short time.
fn show_short(value: f64, unit: &str) -> String {
    let (factor, prefix) = match value.abs() {
        value if value >= 1.0 || value == 0.0 => (1.0, ""),
        value if value >= 1e-3 => (1e3, "m"),
        value if value >= 1e-6 => (1e6, "u"),
        _ => (1e9, "n"),
    };
    format!("{} {prefix}{unit}", (value * factor * 1e6).round() / 1e6)
}

macro_rules! unit {
    ($(#[$doc:meta])* $name:ident, $unit:literal, $example:literal) => {
        unit!($(#[$doc])* $name, $unit, $example, "µμumk");
    };
    ($(#[$doc:meta])* $name:ident, $unit:literal, $example:literal, $prefixes:literal) => {
        unit!($(#[$doc])* $name, $unit, $example, $prefixes, r"\+?", parse, show);
    };
    (
        $(#[$doc:meta])* $name:ident, $unit:literal, $example:literal, $prefixes:literal,
        $sign:literal, $parse:ident, $show:ident
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
        pub struct $name(pub f64);

        impl FromStr for $name {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                $parse(text, $unit, $example).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(&$show(self.0, $unit))
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Visitor;
                impl serde::de::Visitor<'_> for Visitor {
                    type Value = $name;
                    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                        write!(f, "a value with the unit {}, such as \"{}\"", $unit, $example)
                    }
                    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<$name, E> {
                        text.parse().map_err(E::custom)
                    }
                    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<$name, E> {
                        self.visit_str(&v.to_string())
                    }
                    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<$name, E> {
                        self.visit_str(&v.to_string())
                    }
                    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<$name, E> {
                        self.visit_str(&v.to_string())
                    }
                }
                d.deserialize_any(Visitor)
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({
                    "type": "string",
                    "description": concat!("Value with the unit ", $unit, ", such as \"", $example, "\""),
                    "pattern": concat!(r"^\s*", $sign, r"([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?\s*[", $prefixes, "]?", $unit, r"\s*$"),
                })
            }
        }
    };
}

unit!(Volt, "V", "12 V");
unit!(
    /// A voltage that can be negative.
    SignedVolt,
    "V",
    "-500 mV",
    "µμumk",
    "[+-]?",
    parse_signed,
    show
);
unit!(Ampere, "A", "500 mA");
unit!(Watt, "W", "5 W");
unit!(Ohm, "Ohm", "10 Ohm");
unit!(Hertz, "Hz", "1 kHz", "µμumkM");
unit!(
    #[derive(Default)]
    Second,
    "s",
    "10 s"
);
unit!(
    #[derive(Default)]
    /// A time that can be much less than a millisecond.
    ShortTime,
    "s",
    "200 us",
    "nµμumk",
    r"\+?",
    parse_short,
    show_short
);

impl ShortTime {
    pub(crate) fn is_zero(&self) -> bool {
        self.0 == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @relation(MOD-005, scope=function)
    #[test]
    fn value_needs_its_unit() {
        assert_eq!("12 V".parse(), Ok(Volt(12.0)));
        assert_eq!("12V".parse(), Ok(Volt(12.0)));
        assert_eq!("100 mA".parse(), Ok(Ampere(0.1)));
        assert_eq!("20 µA".parse(), Ok(Ampere(0.00002)));
        assert_eq!("1.5 kOhm".parse(), Ok(Ohm(1500.0)));
        assert_eq!("2.5 MHz".parse(), Ok(Hertz(2.5e6)));
        assert!("5 MV".parse::<Volt>().is_err());
        for wrong in [
            "12", "12 A", "V", "", "-1 V", "NaN V", "inf V", "1e999 V", "1 2 V", "1 mmV",
        ] {
            assert!(wrong.parse::<Volt>().is_err(), "{wrong} was accepted");
        }
        let error = "12".parse::<Volt>().unwrap_err();
        assert!(error.contains("has no unit"), "{error}");
    }

    #[test]
    fn shown_without_rounding_errors() {
        assert_eq!(Volt(0.1 + 0.2).to_string(), "0.3 V");
        assert_eq!(Ampere(5.0).to_string(), "5 A");
        assert_eq!(Hertz(999.5).to_string(), "999.5 Hz");
        assert_eq!(Hertz(25e6).to_string(), "25 MHz");
    }

    #[test]
    fn short_and_signed_values_keep_their_value() {
        for (text, value) in [
            ("200 ns", 2e-7),
            ("1.5 us", 1.5e-6),
            ("20 ms", 0.02),
            ("2 s", 2.0),
        ] {
            let time: ShortTime = text.parse().unwrap();
            assert_eq!((time.0, time.to_string().as_str()), (value, text));
        }
        assert_eq!(ShortTime(0.0).to_string(), "0 s");
        assert!("-1 ns".parse::<ShortTime>().is_err() && "5 n".parse::<ShortTime>().is_err());
        assert_eq!("-500 mV".parse(), Ok(SignedVolt(-0.5)));
        assert_eq!(SignedVolt(-0.5).to_string(), "-0.5 V");
        assert!("--1 V".parse::<SignedVolt>().is_err() && "-5".parse::<SignedVolt>().is_err());
    }
}
