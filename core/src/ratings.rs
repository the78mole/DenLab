//! What an instrument can do, as its driver states it.
//!
//! @relation(INS-018, INS-019, scope=file)

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::setup::Limits;
use crate::signal::SignalRatings;
use crate::units::{Ampere, Volt, Watt};

/// Ratings of an output. `None` means unknown, so nothing is rejected for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ratings {
    pub min_volt: Option<f64>,
    pub max_volt: Option<f64>,
    pub max_ampere: Option<f64>,
    pub max_watt: Option<f64>,
    /// Of a source measure unit: the highest current into `+`, and the highest
    /// power that the output can absorb.
    ///
    /// @relation(INS-022, scope=line)
    #[serde(default)]
    pub max_ampere_in: Option<f64>,
    #[serde(default)]
    pub max_watt_in: Option<f64>,
    /// The instrument itself keeps the power below `max_watt`.
    pub limits_power: bool,
    /// The only voltages that the output can have, the lowest one first. Empty:
    /// every one between `min_volt` and `max_volt`.
    #[serde(default)]
    pub volts: Vec<f64>,
    /// DenLab cannot set the voltage.
    #[serde(default)]
    pub fixed_volt: bool,
    /// DenLab cannot set the current, which is limited to `max_ampere`.
    #[serde(default)]
    pub fixed_ampere: bool,
    /// The instrument does not measure the voltage.
    #[serde(default)]
    pub unmeasured_volt: bool,
    #[serde(default)]
    pub unmeasured_ampere: bool,
    /// The instrument switches off above a current that DenLab can set.
    #[serde(default)]
    pub has_ocp: bool,
    #[serde(default)]
    pub has_opp: bool,
    /// DenLab cannot switch the output, so it may always be on.
    ///
    /// @relation(SAF-018, scope=line)
    #[serde(default)]
    pub unswitchable: bool,
    /// Names of the other outputs that only switch together with this one, in
    /// alphabetical order.
    ///
    /// @relation(SAF-017, scope=line)
    #[serde(default)]
    pub switched_with: Vec<String>,
    /// What a function generator can generate. Its other values are not used.
    ///
    /// @relation(INS-031, scope=line)
    #[serde(default)]
    pub signals: Option<SignalRatings>,
    /// What the output does while it is switched off.
    ///
    /// @relation(SAF-026, scope=line)
    #[serde(default)]
    pub when_off: WhenOff,
    /// It must not be switched on while a voltage from outside is applied to it.
    #[serde(default)]
    pub no_external_voltage: bool,
    /// While it is switched off, the voltage at the terminals is not measured.
    #[serde(default)]
    pub unmeasured_when_off: bool,
    /// While the output absorbs power, the instrument switches it off below a
    /// voltage that DenLab can set.
    ///
    /// @relation(SAF-028, scope=line)
    #[serde(default)]
    pub has_uvp: bool,
    /// The output can hold a set current, with separate limits for positive and
    /// negative voltages.
    ///
    /// @relation(INS-023, SAF-027, scope=line)
    #[serde(default)]
    pub holds_current: bool,
}

/// What an output does while it is switched off.
// @relation(SAF-026, scope=class)
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhenOff {
    #[default]
    Unknown,
    Disconnected,
    /// It holds 0 V, which short-circuits a connected battery.
    ZeroVolt,
    Other,
}

impl WhenOff {
    /// What the user must know. `None` if the output is disconnected.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Unknown => Some("may not be disconnected while it is off"),
            Self::Disconnected => None,
            Self::ZeroVolt => {
                Some("holds 0 V while it is off, which short-circuits a connected battery")
            }
            Self::Other => Some("is not disconnected while it is off"),
        }
    }
}

impl From<WhenOff> for pb::WhenOff {
    fn from(when_off: WhenOff) -> Self {
        match when_off {
            WhenOff::Unknown => Self::Unspecified,
            WhenOff::Disconnected => Self::Disconnected,
            WhenOff::ZeroVolt => Self::ZeroVolt,
            WhenOff::Other => Self::Other,
        }
    }
}

impl From<pb::WhenOff> for WhenOff {
    fn from(when_off: pb::WhenOff) -> Self {
        match when_off {
            pb::WhenOff::Unspecified => Self::Unknown,
            pb::WhenOff::Disconnected => Self::Disconnected,
            pb::WhenOff::ZeroVolt => Self::ZeroVolt,
            pb::WhenOff::Other => Self::Other,
        }
    }
}

impl TryFrom<pb::Ratings> for Ratings {
    type Error = String;

    /// Refuses values that cannot be true: a comparison with "not a number"
    /// would let every set value pass.
    fn try_from(ratings: pb::Ratings) -> Result<Self, String> {
        // A value that this service does not know is as good as unknown.
        let when_off = ratings.when_off().into();
        let pb::Ratings {
            when_off: _,
            no_external_voltage,
            unmeasured_when_off,
            has_uvp,
            holds_current,
            mut min_volt,
            mut max_volt,
            max_ampere,
            max_watt,
            max_ampere_in,
            max_watt_in,
            limits_power,
            mut volts,
            fixed_volt,
            fixed_ampere,
            unmeasured_volt,
            unmeasured_ampere,
            has_ocp,
            has_opp,
            unswitchable,
            mut switched_with,
            signals,
        } = ratings;
        switched_with.sort();
        switched_with.dedup();
        let single = volts.iter().map(|volt| ("volts", Some(*volt)));
        for (name, value) in single.chain([
            ("max_volt", max_volt),
            ("max_ampere", max_ampere),
            ("max_watt", max_watt),
            ("max_ampere_in", max_ampere_in),
            ("max_watt_in", max_watt_in),
        ]) {
            if let Some(value) = value.filter(|value| !value.is_finite() || *value < 0.0) {
                return Err(format!("the driver states {value} as rating {name}"));
            }
        }
        if let Some(min) = min_volt.filter(|min| !min.is_finite()) {
            return Err(format!("the driver states {min} as rating min_volt"));
        }
        volts.sort_by(f64::total_cmp);
        if let [lowest, ..] = volts[..] {
            (min_volt, max_volt) = (Some(lowest), volts.last().copied());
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
            max_ampere_in,
            max_watt_in,
            limits_power,
            volts,
            fixed_volt,
            fixed_ampere,
            unmeasured_volt,
            unmeasured_ampere,
            has_ocp,
            has_opp,
            unswitchable,
            switched_with,
            signals: signals.map(SignalRatings::try_from).transpose()?,
            when_off,
            no_external_voltage,
            unmeasured_when_off,
            has_uvp,
            holds_current,
        })
    }
}

impl Ratings {
    /// Whether the instrument measures a voltage from outside while the output is
    /// switched off.
    ///
    /// @relation(SAF-026, scope=function)
    pub fn sees_external_voltage(&self) -> bool {
        !self.unmeasured_volt && !self.unmeasured_when_off
    }

    /// Whether DenLab notices such a voltage for certain. An output that holds 0 V
    /// mostly short-circuits its source and then only measures 0 V.
    ///
    /// @relation(SAF-026, scope=function)
    pub fn always_sees_external_voltage(&self) -> bool {
        self.sees_external_voltage() && self.when_off != WhenOff::ZeroVolt
    }

    /// Whether nothing is known that a user could read.
    pub fn is_unknown(&self) -> bool {
        self.signals.is_none() && self.known().is_empty()
    }

    /// What is known, each as a text.
    fn known(&self) -> Vec<String> {
        let voltage = match (self.min_volt, self.max_volt) {
            _ if !self.volts.is_empty() => Some(self.voltages()),
            (Some(min), Some(max)) => Some(format!("{} to {}", Volt(min), Volt(max))),
            (Some(min), None) => Some(format!("from {}", Volt(min))),
            (None, Some(max)) => Some(format!("up to {}", Volt(max))),
            (None, None) => None,
        };
        let or_unknown = |value: Option<String>, what, fixed| match fixed {
            true => Some(format!(
                "{} (fixed)",
                value.unwrap_or(format!("{what} unknown"))
            )),
            false => value,
        };
        let voltage = or_unknown(voltage, "voltage", self.fixed_volt);
        let current = self.max_ampere.map(|max| Ampere(max).to_string());
        let current = or_unknown(current, "current", self.fixed_ampere);
        let power = self.max_watt.map(|max| Watt(max).to_string());
        let absorbed = [
            self.max_ampere_in
                .map(|max| format!("{} into +", Ampere(max))),
            self.max_watt_in.map(|max| format!("absorbs {}", Watt(max))),
        ];
        let known = [voltage, current, power].into_iter().chain(absorbed);
        known.flatten().collect()
    }

    /// Ratings of an instrument that has stated these. What it did not state is
    /// as for its model.
    pub fn or_model(self, model: Option<&Self>) -> Self {
        let Some(model) = model else { return self };
        Self {
            min_volt: self.min_volt.or(model.min_volt),
            max_volt: self.max_volt.or(model.max_volt),
            max_ampere: self.max_ampere.or(model.max_ampere),
            max_watt: self.max_watt.or(model.max_watt),
            max_ampere_in: self.max_ampere_in.or(model.max_ampere_in),
            max_watt_in: self.max_watt_in.or(model.max_watt_in),
            limits_power: self.limits_power,
            volts: match self.volts.is_empty() {
                true => model.volts.clone(),
                false => self.volts,
            },
            fixed_volt: self.fixed_volt || model.fixed_volt,
            fixed_ampere: self.fixed_ampere || model.fixed_ampere,
            unmeasured_volt: self.unmeasured_volt || model.unmeasured_volt,
            unmeasured_ampere: self.unmeasured_ampere || model.unmeasured_ampere,
            has_ocp: self.has_ocp,
            has_opp: self.has_opp,
            has_uvp: self.has_uvp,
            holds_current: self.holds_current,
            unswitchable: self.unswitchable || model.unswitchable,
            switched_with: model.switched_with.clone(),
            signals: match (self.signals, &model.signals) {
                (Some(own), Some(model)) => Some(own.or_model(model)),
                (own, model) => own.or(model.clone()),
            },
            when_off: match self.when_off {
                WhenOff::Unknown => model.when_off,
                own => own,
            },
            no_external_voltage: self.no_external_voltage || model.no_external_voltage,
            unmeasured_when_off: self.unmeasured_when_off || model.unmeasured_when_off,
        }
    }

    /// Checks set values, and the power if both are given.
    pub fn check(&self, volt: Option<f64>, ampere: Option<f64>) -> Result<(), String> {
        if let Some(volt) = volt.filter(|_| !self.volts.is_empty()) {
            if !self.volts.iter().any(|possible| same(*possible, volt)) {
                let possible = self.voltages();
                return Err(format!("{} is not possible, only {possible}", Volt(volt)));
            }
        }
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
        if let Some(ampere) = ampere.filter(|_| self.fixed_ampere) {
            match self.max_ampere {
                Some(fixed) if same(fixed, ampere) => {}
                Some(fixed) => {
                    let (ampere, fixed) = (Ampere(ampere), Ampere(fixed));
                    return Err(format!(
                        "{ampere} is not possible, the current is fixed at {fixed}"
                    ));
                }
                None => return Err("the current of this output cannot be set".into()),
            }
        }
        if let (Some(ampere), Some(max)) = (ampere, self.max_ampere) {
            if above(ampere, max) {
                let (ampere, max) = (Ampere(ampere), Ampere(max));
                return Err(format!("{ampere} is more than the {max} of the instrument"));
            }
        }
        // The set current applies to both directions.
        if let (Some(ampere), Some(max)) = (ampere, self.max_ampere_in) {
            if above(ampere, max) {
                let (ampere, max) = (Ampere(ampere), Ampere(max));
                return Err(format!(
                    "{ampere} is more than the {max} into + of the instrument"
                ));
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
            // Nobody can set such an output to more than it can do.
            _ if self.fixed_volt && self.fixed_ampere => Ok(()),
            Some(max) if !self.limits_power && above(volt.abs() * ampere, max) => Err(format!(
                "{} and {} allow {}, which is more than the {} of the instrument",
                Volt(volt),
                Ampere(ampere),
                Watt(volt.abs() * ampere),
                Watt(max)
            )),
            _ => Ok(()),
        }
    }

    /// Such as "3.3 V or 5 V".
    fn voltages(&self) -> String {
        let voltages = self.volts.iter().map(|volt| Volt(*volt).to_string());
        Vec::from_iter(voltages).join(" or ")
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

/// What applies to all outputs of an instrument together.
///
/// @relation(INS-019, scope=class)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstrumentRatings {
    pub max_watt: Option<f64>,
    /// The instrument itself keeps the power below `max_watt`.
    limits_power: bool,
    /// Terminals such as "ch1.-" that are connected inside the instrument.
    pub connected: Vec<Vec<String>>,
}

impl InstrumentRatings {
    /// Refuses values that cannot be true. `has_terminals` tells whether the
    /// instrument has an output or an oscilloscope with this name.
    pub fn new(
        ratings: pb::InstrumentRatings,
        has_terminals: impl Fn(&str) -> bool,
    ) -> Result<Self, String> {
        if let Some(watt) = ratings.max_watt.filter(|w| !w.is_finite() || *w < 0.0) {
            return Err(format!(
                "the driver states {watt} as power of all outputs together"
            ));
        }
        let mut connected = Vec::new();
        for pb::ConnectedTerminals { terminals } in ratings.connected {
            let is_terminal = |terminal: &&String| {
                let parts = terminal.rsplit_once('.');
                parts.is_some_and(|(output, name)| has_terminals(output) && !name.is_empty())
            };
            if let Some(wrong) = terminals.iter().find(|terminal| !is_terminal(terminal)) {
                return Err(format!(
                    "the driver states the connected terminal \"{wrong}\", but it does not have it"
                ));
            }
            connected.push(terminals);
        }
        Ok(Self {
            max_watt: ratings.max_watt,
            limits_power: ratings.limits_power,
            connected,
        })
    }

    /// See [`Ratings::or_model`].
    pub fn or_model(self, model: Self) -> Self {
        Self {
            max_watt: self.max_watt.or(model.max_watt),
            limits_power: self.limits_power,
            connected: match self.connected.is_empty() {
                true => model.connected,
                false => self.connected,
            },
        }
    }

    /// Checks the highest power of all outputs that are on, by their names.
    /// `None` is a power that nobody knows.
    pub fn check(&self, watts: &[(String, Option<f64>)]) -> Result<(), String> {
        let Some(max) = self.max_watt.filter(|_| !self.limits_power) else {
            return Ok(());
        };
        if let Some((name, _)) = watts.iter().find(|(_, watt)| watt.is_none()) {
            return Err(format!(
                "the power of {name} is unknown, so all outputs together may exceed the {} of \
                 the instrument",
                Watt(max)
            ));
        }
        let sum = watts.iter().filter_map(|(_, watt)| *watt).sum();
        if !above(sum, max) {
            return Ok(());
        }
        let each = watts.iter().filter_map(|(name, watt)| {
            let watt = Watt((*watt)?);
            Some(format!("{name} {watt}"))
        });
        Err(format!(
            "all outputs together can deliver {}, which is more than the {} of the instrument \
             ({})",
            Watt(sum),
            Watt(max),
            Vec::from_iter(each).join(", ")
        ))
    }
}

/// Such as "0 V to 30 V, 5 A, 150 W".
impl fmt::Display for Ratings {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(signals) = &self.signals {
            return signals.fmt(f);
        }
        let known = self.known();
        match known.is_empty() {
            true => f.write_str("unknown"),
            false => f.write_str(&known.join(", ")),
        }
    }
}

/// Instruments often calculate with 32 bit, so 0.1 A can be 0.1000000015 A.
/// The tolerance is relative, because a rating can be some microamperes. A value that is not a number may be anything, so it counts as above.
pub(crate) fn above(value: f64, limit: f64) -> bool {
    value.is_nan() || value > limit + limit.abs() * 1e-6
}

/// Whether two values are the same, apart from the exactness of 32 bit.
pub(crate) fn same(a: f64, b: f64) -> bool {
    !above(a, b) && !above(b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: pb::Ratings = pb::Ratings {
        has_uvp: false,
        holds_current: false,
        min_volt: Some(2.0),
        max_volt: Some(30.0),
        max_ampere: Some(5.0),
        max_watt: Some(100.0),
        max_ampere_in: None,
        max_watt_in: None,
        limits_power: false,
        volts: Vec::new(),
        fixed_volt: false,
        fixed_ampere: false,
        unmeasured_volt: false,
        unmeasured_ampere: false,
        has_ocp: false,
        has_opp: false,
        unswitchable: false,
        switched_with: Vec::new(),
        signals: None,
        when_off: pb::WhenOff::Unspecified as i32,
        no_external_voltage: false,
        unmeasured_when_off: false,
    };

    /// @relation(SAF-026, scope=function)
    #[test]
    fn output_that_holds_0_v_still_checks_the_voltage() {
        let ratings = |when_off, unmeasured_volt| Ratings {
            when_off,
            unmeasured_volt,
            ..Default::default()
        };
        let zero = ratings(WhenOff::ZeroVolt, false);
        assert!(zero.sees_external_voltage() && !zero.always_sees_external_voltage());
        assert!(ratings(WhenOff::Disconnected, false).always_sees_external_voltage());
        assert!(!ratings(WhenOff::Disconnected, true).sees_external_voltage());
    }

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
        let actual = Ratings::try_from(stated).unwrap().or_model(model.as_ref());
        assert_eq!(actual.to_string(), "2 V to 4 V, 5 A, 100 W");
    }

    /// @relation(INS-022, scope=function)
    #[test]
    fn source_measure_unit_has_ratings_for_both_directions() {
        let ratings = Ratings::try_from(pb::Ratings {
            min_volt: Some(-10.0),
            max_ampere_in: Some(2.0),
            max_watt_in: Some(12.0),
            ..KNOWN
        });
        let ratings = ratings.unwrap();
        assert_eq!(
            ratings.to_string(),
            "-10 V to 30 V, 5 A, 100 W, 2 A into +, absorbs 12 W"
        );
        assert_eq!(ratings.check(Some(-10.0), Some(2.0)), Ok(()));
        let error = ratings.check(None, Some(2.1)).unwrap_err();
        assert!(error.contains("2 A into +"), "{error}");
        assert!(ratings.check(Some(-10.1), None).is_err());
        assert!(above(-9.9, -10.0) && !above(-10.0, -10.0) && !above(-10.1, -10.0));
    }

    /// @relation(INS-018, scope=function)
    #[test]
    fn only_the_stated_voltages_are_possible() {
        let volts = vec![5.0, 3.3];
        let ratings = Ratings::try_from(pb::Ratings { volts, ..KNOWN }).unwrap();
        assert_eq!(ratings.to_string(), "3.3 V or 5 V, 5 A, 100 W");
        assert_eq!(ratings.check(Some(f64::from(3.3_f32)), None), Ok(()));
        for volt in [0.0, 3.2, 4.0, 5.1, f64::NAN] {
            assert!(ratings.check(Some(volt), None).is_err(), "{volt}");
        }
        for wrong in [f64::NAN, -5.0] {
            let volts = vec![3.3, wrong];
            assert!(Ratings::try_from(pb::Ratings { volts, ..KNOWN }).is_err());
        }
    }

    /// @relation(INS-018, scope=function)
    #[test]
    fn fixed_current_cannot_be_set() {
        let fixed = |max_ampere| pb::Ratings {
            max_ampere,
            fixed_ampere: true,
            ..KNOWN
        };
        let ratings = Ratings::try_from(fixed(Some(3.0))).unwrap();
        assert_eq!(ratings.to_string(), "2 V to 30 V, 3 A (fixed), 100 W");
        assert_eq!(ratings.check(Some(5.0), Some(3.0)), Ok(()));
        assert!(ratings.check(None, Some(1.0)).is_err());
        let unknown = Ratings::try_from(fixed(None)).unwrap();
        assert!(unknown.check(None, Some(1.0)).is_err());
        assert_eq!(unknown.check(Some(5.0), None), Ok(()));
    }

    /// Forgetting to repeat it must not make a value settable.
    #[test]
    fn what_the_model_cannot_do_stays() {
        let model = Ratings {
            volts: vec![5.0],
            fixed_volt: true,
            unmeasured_ampere: true,
            has_ocp: true,
            ..Default::default()
        };
        let actual = Ratings::default().or_model(Some(&model));
        assert_eq!(
            actual,
            Ratings {
                has_ocp: false,
                ..model
            }
        );
    }

    #[test]
    fn unknown_ratings_reject_nothing() {
        let ratings = Ratings::try_from(pb::Ratings::default()).unwrap();
        assert_eq!(ratings.to_string(), "unknown");
        assert_eq!(ratings.check(Some(1e6), Some(1e6)), Ok(()));
    }

    #[test]
    fn impossible_ratings_are_refused() {
        for wrong in [f64::NAN, f64::INFINITY, 31.0] {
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
