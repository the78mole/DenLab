//! A set current with a limit for the voltage, which only a source measure unit has.
//!
//! @relation(INS-023, SAF-027, scope=file)

use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::ratings::{above, Ratings};
use crate::service::AROUND_ZERO;
use crate::setup::Limits;
use crate::units::{Ampere, Volt, Watt};

/// The current that an output holds, and the voltages that it does not leave for
/// this. It reaches one of them if nothing is connected.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// Positive if it flows out of `+`.
    pub ampere: f64,
    /// Never negative.
    pub highest_volt: f64,
    /// Never positive.
    pub lowest_volt: f64,
}

/// What the user wants to set.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    pub ampere: f64,
    /// It must be stated while the output is off. While it is on, it stays as it is if
    /// not stated.
    #[serde(default)]
    pub highest_volt: Option<f64>,
    /// 0 V if it is not stated while the output is off.
    #[serde(default)]
    pub lowest_volt: Option<f64>,
}

impl From<Held> for pb::HeldCurrent {
    fn from(held: Held) -> Self {
        Self {
            ampere: held.ampere,
            highest_volt: held.highest_volt,
            lowest_volt: held.lowest_volt,
        }
    }
}

impl From<&pb::HeldCurrent> for Held {
    fn from(held: &pb::HeldCurrent) -> Self {
        Self {
            ampere: held.ampere,
            highest_volt: held.highest_volt,
            lowest_volt: held.lowest_volt,
        }
    }
}

impl Hold {
    /// The new set current. `now` is the one that an output holds that is on. What an
    /// output that is off was set to before could be a surprise.
    pub(crate) fn after(self, now: Option<Held>) -> Result<Held, String> {
        let highest = self.highest_volt.or(now.map(|now| now.highest_volt));
        let held = Held {
            ampere: self.ampere,
            highest_volt: highest.ok_or(
                "a set current needs a highest voltage, which it reaches if nothing is connected",
            )?,
            lowest_volt: self
                .lowest_volt
                .or(now.map(|now| now.lowest_volt))
                .unwrap_or(0.0),
        };
        if !held.is_finite() {
            return Err("a set value is not a number".into());
        }
        if held.highest_volt < 0.0 || held.lowest_volt > 0.0 {
            return Err(
                "the highest voltage must not be negative, and the lowest one not positive".into(),
            );
        }
        Ok(held)
    }
}

impl Held {
    pub(crate) fn is_finite(&self) -> bool {
        [self.ampere, self.highest_volt, self.lowest_volt]
            .iter()
            .all(|value| value.is_finite())
    }

    /// The highest voltage that it allows in either polarity.
    pub(crate) fn extreme(&self) -> f64 {
        self.highest_volt.abs().max(self.lowest_volt.abs())
    }
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "holds {} between {} and {}",
            Ampere(self.ampere),
            // Otherwise, -0 V would be shown.
            Volt(self.lowest_volt + 0.0),
            Volt(self.highest_volt)
        )
    }
}

impl Limits {
    /// Checks a set current without its power.
    ///
    /// @relation(SAF-001, SAF-027, scope=function)
    pub(crate) fn check_held(&self, held: &Held) -> Result<(), String> {
        self.check(Some(held.highest_volt), None)?;
        // Without a limit for them, no negative voltage may appear. An instrument may
        // not reach 0 V exactly.
        let is_inaccurate = self.negative_voltage.is_none_or(|limit| limit.0 == 0.0)
            && held.lowest_volt >= -AROUND_ZERO;
        if !is_inaccurate {
            self.check(Some(held.lowest_volt), None)?;
        }
        let (limit, direction) = match held.ampere < 0.0 {
            true => (self.current_in, " into +"),
            false => (self.current, ""),
        };
        match limit {
            Some(limit) if above(held.ampere.abs(), limit.0) => Err(format!(
                "{} is above the limit of {limit}{direction}",
                Ampere(held.ampere.abs())
            )),
            _ => Ok(()),
        }
    }
}

impl Ratings {
    /// @relation(INS-019, SAF-027, scope=function)
    pub(crate) fn check_held(&self, held: &Held) -> Result<(), String> {
        self.check(Some(held.highest_volt), None)?;
        if held.lowest_volt < -AROUND_ZERO {
            self.check(Some(held.lowest_volt), None)?;
        }
        let (max, direction) = match held.ampere < 0.0 {
            true => (self.max_ampere_in.or(self.max_ampere), " into +"),
            false => (self.max_ampere, ""),
        };
        let ampere = held.ampere.abs();
        if let Some(max) = max.filter(|max| above(ampere, *max)) {
            return Err(format!(
                "{} is more than the {}{direction} of the instrument",
                Ampere(ampere),
                Ampere(max)
            ));
        }
        let watt = held.extreme() * ampere;
        match self.max_watt.filter(|_| !self.limits_power) {
            Some(max) if above(watt, max) => Err(format!(
                "{} and {} allow {}, which is more than the {} of the instrument",
                Volt(held.extreme()),
                Ampere(ampere),
                Watt(watt),
                Watt(max)
            )),
            _ => Ok(()),
        }
    }
}

/// Why an output with these ratings cannot hold a current.
///
/// @relation(SAF-027, scope=function)
pub(crate) fn check_possible(ratings: Option<&Ratings>) -> Result<(), String> {
    match ratings.is_some_and(|ratings| ratings.holds_current) {
        true => Ok(()),
        false => Err(
            "the driver does not state that the output can hold a set current with separate \
             limits for positive and negative voltages"
                .into(),
        ),
    }
}

/// Reads a set current, which can be negative.
pub fn parse_current(text: &str) -> Result<f64, String> {
    match text.trim().strip_prefix('-') {
        Some(current) => Ok(-current.parse::<Ampere>()?.0),
        None => Ok(text.parse::<Ampere>()?.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: Held = Held {
        ampere: -1.0,
        highest_volt: 5.0,
        lowest_volt: 0.0,
    };

    fn limits(negative: Option<f64>) -> Limits {
        Limits {
            voltage: Volt(10.0),
            negative_voltage: negative.map(Volt),
            current: Some(Ampere(2.0)),
            current_in: Some(Ampere(1.0)),
            ..Default::default()
        }
    }

    /// @relation(SAF-027, scope=function)
    #[test]
    fn limits_apply_to_both_polarities_and_directions() {
        for (negative, ampere, highest, lowest, reason) in [
            (None, -1.0, 10.0, 0.0, None),
            (None, 2.0, 10.0, -0.05, None),
            (None, 2.1, 10.0, 0.0, Some("above the limit of 2 A")),
            (None, -1.1, 10.0, 0.0, Some("above the limit of 1 A into +")),
            (None, 1.0, 10.1, 0.0, Some("above the limit of 10 V")),
            (None, 1.0, 10.0, -0.2, Some("states no limit")),
            (Some(3.0), 1.0, 10.0, -3.0, None),
            (Some(3.0), 1.0, 10.0, -3.05, Some("below the limit of -3 V")),
            (Some(0.0), 1.0, 10.0, -0.05, None),
            (None, f64::NAN, 10.0, 0.0, Some("above the limit")),
        ] {
            let held = Held {
                ampere,
                highest_volt: highest,
                lowest_volt: lowest,
            };
            let problem = limits(negative).check_held(&held).err();
            match reason {
                None => assert_eq!(problem, None, "{held}"),
                Some(reason) => assert!(
                    problem.as_ref().is_some_and(|p| p.contains(reason)),
                    "{held}: {problem:?}"
                ),
            }
        }
    }

    #[test]
    fn ratings_apply_to_both_polarities_and_directions() {
        let ratings = Ratings {
            min_volt: Some(-3.0),
            max_volt: Some(10.0),
            max_ampere: Some(2.0),
            max_ampere_in: Some(1.0),
            max_watt: Some(8.0),
            ..Default::default()
        };
        let check = |ampere, highest_volt, lowest_volt| {
            let held = Held {
                ampere,
                highest_volt,
                lowest_volt,
            };
            ratings.check_held(&held)
        };
        assert_eq!(check(2.0, 4.0, -3.0), Ok(()));
        assert_eq!(check(-1.0, 8.0, 0.0), Ok(()));
        for (ampere, highest, lowest) in [
            (2.1, 1.0, 0.0),
            (-1.1, 1.0, 0.0),
            (0.1, 10.1, 0.0),
            (0.1, 1.0, -3.1),
            (2.0, 4.1, 0.0),
        ] {
            assert!(
                check(ampere, highest, lowest).is_err(),
                "{ampere} {highest} {lowest}"
            );
        }
    }

    #[test]
    fn voltages_that_are_not_stated_stay() {
        let hold = |highest_volt, lowest_volt| Hold {
            ampere: 1.0,
            highest_volt,
            lowest_volt,
        };
        let error = hold(None, None).after(None).unwrap_err();
        assert!(error.contains("needs a highest voltage"), "{error}");
        let new = hold(Some(3.0), None).after(None).unwrap();
        assert_eq!((new.highest_volt, new.lowest_volt), (3.0, 0.0));
        let negative = Held {
            lowest_volt: -2.0,
            ..HELD
        };
        let new = hold(None, None).after(Some(negative)).unwrap();
        assert_eq!(
            (new.ampere, new.highest_volt, new.lowest_volt),
            (1.0, 5.0, -2.0)
        );
        assert!(hold(Some(-1.0), None).after(None).is_err());
        assert!(hold(Some(1.0), Some(0.5)).after(None).is_err());
        assert!(hold(Some(f64::NAN), None).after(None).is_err());
    }
}
