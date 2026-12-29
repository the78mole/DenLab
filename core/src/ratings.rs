//! What an instrument can do, as its driver states it.
//!
//! @relation(INS-019, scope=file)

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::setup::Limits;
use crate::units::{Ampere, Volt, Watt};

/// Ratings of an output. `None` means unknown, so nothing is rejected for it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ratings {
    pub min_volt: Option<f64>,
    pub max_volt: Option<f64>,
    pub max_ampere: Option<f64>,
    pub max_watt: Option<f64>,
    /// The instrument itself keeps the power below `max_watt`.
    pub limits_power: bool,
}

impl TryFrom<pb::Ratings> for Ratings {
    type Error = String;

    /// Refuses values that cannot be true: a comparison with "not a number"
    /// would let every set value pass.
    fn try_from(ratings: pb::Ratings) -> Result<Self, String> {
        let pb::Ratings {
            min_volt,
            max_volt,
            max_ampere,
            max_watt,
            limits_power,
        } = ratings;
        for (name, value) in [
            ("min_volt", min_volt),
            ("max_volt", max_volt),
            ("max_ampere", max_ampere),
            ("max_watt", max_watt),
        ] {
            if let Some(value) = value.filter(|value| !value.is_finite() || *value < 0.0) {
                return Err(format!("the driver states {value} as rating {name}"));
            }
        }
        if let (Some(min), Some(max)) = (min_volt, max_volt) {
            if min > max {
                return Err(format!(
                    "the driver states {min} V as lowest and {max} V as highest voltage"
                ));
            }
        }
        Ok(Self {
            min_volt,
            max_volt,
            max_ampere,
            max_watt,
            limits_power,
        })
    }
}

impl Ratings {
    /// Ratings of an instrument that has stated these. What it did not state is
    /// as for its model.
    pub fn or_model(self, model: Option<Self>) -> Self {
        let Some(model) = model else { return self };
        Self {
            min_volt: self.min_volt.or(model.min_volt),
            max_volt: self.max_volt.or(model.max_volt),
            max_ampere: self.max_ampere.or(model.max_ampere),
            max_watt: self.max_watt.or(model.max_watt),
            limits_power: self.limits_power,
        }
    }

    /// Checks set values, and the power if both are given.
    pub fn check(&self, volt: Option<f64>, ampere: Option<f64>) -> Result<(), String> {
        if let (Some(volt), Some(min)) = (volt, self.min_volt) {
            if above(min, volt) {
                let (volt, min) = (Volt(volt), Volt(min));
                return Err(format!("{volt} is less than the {min} of the instrument"));
            }
        }
        if let (Some(volt), Some(max)) = (volt, self.max_volt) {
            if above(volt, max) {
                let (volt, max) = (Volt(volt), Volt(max));
                return Err(format!("{volt} is more than the {max} of the instrument"));
            }
        }
        if let (Some(ampere), Some(max)) = (ampere, self.max_ampere) {
            if above(ampere, max) {
                let (ampere, max) = (Ampere(ampere), Ampere(max));
                return Err(format!("{ampere} is more than the {max} of the instrument"));
            }
        }
        match (volt, ampere) {
            (Some(volt), Some(ampere)) => self.check_power(volt, ampere),
            _ => Ok(()),
        }
    }

    /// Checks the highest power that the set values allow.
    pub fn check_power(&self, volt: f64, ampere: f64) -> Result<(), String> {
        match self.max_watt {
            Some(max) if !self.limits_power && above(volt * ampere, max) => Err(format!(
                "{} and {} allow {}, which is more than the {} of the instrument",
                Volt(volt),
                Ampere(ampere),
                Watt(volt * ampere),
                Watt(max)
            )),
            _ => Ok(()),
        }
    }

    /// Why no set value can be valid with these limits in the setup.
    pub fn contradiction(&self, limits: &Limits) -> Option<String> {
        let min = self.min_volt.filter(|min| above(*min, limits.voltage.0))?;
        Some(format!(
            "The limit of {} in the setup is below the lowest voltage of the instrument, {}",
            limits.voltage,
            Volt(min)
        ))
    }
}

/// Such as "0 V to 30 V, 5 A, 150 W".
impl fmt::Display for Ratings {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let voltage = match (self.min_volt, self.max_volt) {
            (Some(min), Some(max)) => Some(format!("{} to {}", Volt(min), Volt(max))),
            (Some(min), None) => Some(format!("from {}", Volt(min))),
            (None, Some(max)) => Some(format!("up to {}", Volt(max))),
            (None, None) => None,
        };
        let current = self.max_ampere.map(|max| Ampere(max).to_string());
        let power = self.max_watt.map(|max| Watt(max).to_string());
        let known: Vec<_> = [voltage, current, power].into_iter().flatten().collect();
        match known.is_empty() {
            true => f.write_str("unknown"),
            false => f.write_str(&known.join(", ")),
        }
    }
}

/// Instruments often calculate with 32 bit, so 0.1 A can be 0.1000000015 A.
/// The tolerance is relative, because a rating can be some microamperes. A value that is not a number may be anything, so it counts as above.
pub(crate) fn above(value: f64, limit: f64) -> bool {
    value.is_nan() || value > limit * (1.0 + 1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: pb::Ratings = pb::Ratings {
        min_volt: Some(2.0),
        max_volt: Some(30.0),
        max_ampere: Some(5.0),
        max_watt: Some(100.0),
        limits_power: false,
    };

    #[test]
    fn set_values_must_be_within_the_ratings() {
        let ratings = Ratings::try_from(KNOWN).unwrap();
        assert_eq!(ratings.to_string(), "2 V to 30 V, 5 A, 100 W");
        assert_eq!(ratings.check(Some(20.0), Some(5.0)), Ok(()));
        assert_eq!(ratings.check(Some(30.0), None), Ok(()));
        for (volt, ampere, reason) in [
            (Some(1.9), None, "1.9 V is less than the 2 V"),
            (Some(30.1), None, "30.1 V is more than the 30 V"),
            (None, Some(5.1), "5.1 A is more than the 5 A"),
            (
                Some(30.0),
                Some(5.0),
                "allow 150 W, which is more than the 100 W",
            ),
            (Some(f64::NAN), None, "more than"),
        ] {
            let error = ratings.check(volt, ampere).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn instrument_that_limits_its_power_accepts_more() {
        let limits_power = true;
        let ratings = Ratings::try_from(pb::Ratings {
            limits_power,
            ..KNOWN
        });
        assert_eq!(ratings.unwrap().check(Some(30.0), Some(5.0)), Ok(()));
    }

    #[test]
    fn small_ratings_are_exact_too() {
        let max_ampere = Some(1e-6);
        let ratings = Ratings::try_from(pb::Ratings {
            max_ampere,
            ..KNOWN
        })
        .unwrap();
        assert!(ratings.check(None, Some(1e-6)).is_ok());
        assert!(ratings.check(None, Some(1.1e-6)).is_err());
    }

    #[test]
    fn ratings_that_are_not_stated_are_those_of_the_model() {
        let model = Ratings::try_from(KNOWN).ok();
        let stated = pb::Ratings {
            max_volt: Some(4.0),
            ..Default::default()
        };
        let actual = Ratings::try_from(stated).unwrap().or_model(model);
        assert_eq!(actual.to_string(), "2 V to 4 V, 5 A, 100 W");
    }

    #[test]
    fn unknown_ratings_reject_nothing() {
        let ratings = Ratings::try_from(pb::Ratings::default()).unwrap();
        assert_eq!(ratings.to_string(), "unknown");
        assert_eq!(ratings.check(Some(1e6), Some(1e6)), Ok(()));
    }

    #[test]
    fn impossible_ratings_are_refused() {
        for wrong in [f64::NAN, f64::INFINITY, -1.0, 31.0] {
            let min_volt = Some(wrong);
            assert!(Ratings::try_from(pb::Ratings { min_volt, ..KNOWN }).is_err());
        }
    }

    #[test]
    fn limit_below_the_lowest_voltage_is_reported() {
        let ratings = Ratings::try_from(KNOWN).unwrap();
        let limits = |volt| Limits {
            voltage: Volt(volt),
            ..Limits::default()
        };
        assert!(ratings.contradiction(&limits(1.0)).is_some());
        assert!(ratings.contradiction(&limits(2.0)).is_none());
    }
}
