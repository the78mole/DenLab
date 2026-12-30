//! Keeps a source at an output, such as a battery, from being discharged too far.
//!
//! @relation(SAF-028, scope=file)

use crate::ratings::{above, Ratings, WhenOff};
use crate::service::{State, AROUND_ZERO};
use crate::setup::{Limits, Permission};
use crate::units::Volt;

/// Without a source, a measured current is not exactly 0 A either. Up to this part
/// of the set current, but within these limits in ampere, it does not count.
const INACCURACY: f64 = 0.01;
const INACCURACY_LIMITS: (f64, f64) = (0.0001, 0.01);

/// Whether an output absorbs power, or delivers a current that only a source can
/// cause.
fn absorbs(state: &State, volt: f64, ampere: f64) -> bool {
    let held = state.held.map(|held| held.ampere);
    let set_ampere = held.map(f64::abs).or(state.set_ampere);
    let set_ampere = set_ampere.unwrap_or(f64::INFINITY);
    let (lowest, highest) = INACCURACY_LIMITS;
    if ampere.abs() <= (set_ampere * INACCURACY).clamp(lowest, highest) {
        return false;
    }
    if volt.abs() > AROUND_ZERO {
        return volt * ampere < 0.0;
    }
    // The sign of the measured voltage says nothing here. A set current into "+" may
    // come from an empty source.
    if let Some(held) = held {
        return held < 0.0 && ampere < 0.0;
    }
    // The output drives a
    // current in the direction of its set voltage. With 0 V, it drives none.
    match state.set_volt {
        Some(set) => set == 0.0 || set * ampere < 0.0,
        None => volt * ampere < 0.0,
    }
}

impl Limits {
    fn allows(&self, permission: Permission) -> bool {
        self.allow.contains(&permission)
    }

    /// Whether an output that is on with this state may stay on. Otherwise, why
    /// not.
    pub(crate) fn check_absorbing(&self, state: &State) -> Result<(), String> {
        if !self.absorbs || !state.output_on || self.allows(Permission::AbsorbWithoutLowestVoltage)
        {
            return Ok(());
        }
        let Some((volt, ampere)) = state.volt.zip(state.ampere) else {
            return self.check_unread(state.output_on);
        };
        match self.lowest_voltage {
            _ if !absorbs(state, volt, ampere) => Ok(()),
            None => Err(
                "it absorbs power, but the setup states no \"lowest_voltage\" of the source. \"allow: \
 [absorb_without_lowest_voltage]\" in the limits allows it for one that this cannot \
 damage".into(),
            ),
            Some(lowest) if above(lowest.0, volt.abs()) => Err(format!(
                "it absorbs power at {}, which is below the lowest voltage of {lowest}",
                Volt(volt)
            )),
            Some(_) => Ok(()),
        }
    }

    /// The same if voltage and current are unknown.
    pub(crate) fn check_unread(&self, output_on: bool) -> Result<(), String> {
        let is_safe = !self.absorbs || self.allows(Permission::AbsorbWithoutLowestVoltage);
        match is_safe || !output_on {
            true => Ok(()),
            false => Err(
                "the instrument does not report voltage and current, so a source could be \
                 discharged unnoticed"
                    .into(),
            ),
        }
    }

    /// Whether the output may be on with the set voltage in `state`. `ratings`
    /// must only have the thresholds that DenLab sets.
    pub(crate) fn check_discharge(
        &self,
        state: &State,
        ratings: Option<&Ratings>,
        stays_on: bool,
    ) -> Result<(), String> {
        if !self.absorbs || self.allows(Permission::AbsorbWithoutLowestVoltage) {
            return Ok(());
        }
        if ratings.is_some_and(|r| r.unmeasured_volt || r.unmeasured_ampere) {
            return Err(
                "the instrument does not measure voltage and current, so DenLab would not notice \
                 if it discharges a source too far"
                    .into(),
            );
        }
        let is_negative = state.volt.is_some_and(|volt| volt < -AROUND_ZERO);
        let sign = if is_negative { -1.0 } else { 1.0 };
        // @relation(INS-023, scope=line)
        let held = state.held;
        let discharges = held.is_some_and(|held| held.ampere < 0.0 || held.ampere * sign < 0.0);
        let Some(lowest) = self.lowest_voltage else {
            return match discharges {
                true => Err(
                    "the set current can discharge a source, but the setup states no \
                     \"lowest_voltage\" of it. \"allow: [absorb_without_lowest_voltage]\" in the \
                     limits allows it for one that this cannot damage"
                        .into(),
                ),
                false => Ok(()),
            };
        };
        // A source only becomes empty down to the set voltage, or down to the voltage
        // limit that a set current reaches.
        let end = match held {
            Some(held) if held.ampere * sign < 0.0 => Some(0.0),
            Some(held) if is_negative => Some(held.lowest_volt),
            Some(held) => Some(held.highest_volt),
            None => state.set_volt,
        };
        if end.is_some_and(|end| !above(lowest.0, end * sign)) {
            return Ok(());
        }
        let stops = !stays_on || ratings.is_some_and(|ratings| ratings.has_uvp);
        if stops || self.allows(Permission::DischargeWithoutOwnProtection) {
            return Ok(());
        }
        let refused = match (held, end) {
            (Some(_), Some(end)) => format!(
                "the set current could discharge a source down to {}, which is below the lowest \
                 voltage of {lowest}",
                Volt(end)
            ),
            _ => format!("the set voltage must be at least the lowest voltage of {lowest}"),
        };
        Err(format!(
            "{refused}, because the output stays on if the connection is lost, and the driver \
             does not state that the instrument then stops discharging. \"allow: \
             [discharge_without_own_protection]\" in the limits allows it"
        ))
    }

    /// Whether a battery at the output is safe after switching off.
    pub(crate) fn check_disconnects(&self, ratings: Option<&Ratings>) -> Result<(), String> {
        let when_off = ratings.map_or(WhenOff::Unknown, |ratings| ratings.when_off);
        match when_off.note() {
            Some(note)
                if self.lowest_voltage.is_some()
                    && !self.allows(Permission::NotDisconnectedWhenOff) =>
            {
                Err(format!(
                    "the setup states a lowest voltage, but the output {note}. \"allow: \
                     [not_disconnected_when_off]\" in the limits allows it"
                ))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::held::Held;

    fn limits(lowest: Option<f64>) -> Limits {
        Limits {
            absorbs: true,
            lowest_voltage: lowest.map(Volt),
            ..Default::default()
        }
    }

    fn on(set_volt: f64, volt: f64, ampere: f64) -> State {
        State::on(set_volt, 1.0, volt, ampere)
    }

    #[test]
    fn output_goes_off_before_a_source_is_empty() {
        let (without, with) = (limits(None), limits(Some(10.0)));
        for (state, is_ok, is_ok_with) in [
            (on(12.0, 12.0, 0.5), true, true),
            // Only an inaccuracy.
            (on(12.0, 12.0, -0.009), true, true),
            (on(5.0, 11.0, -1.0), false, true),
            (on(5.0, 9.9, -1.0), false, false),
            (on(-5.0, -9.9, 1.0), false, false),
            // A load with a low resistance, and a short-circuited battery.
            (on(5.0, -0.01, 1.0), true, true),
            (on(0.0, -0.01, -1.0), false, false),
            (on(0.0, 0.01, 1.0), false, false),
            (on(0.05, 0.05, 0.1), true, true),
            (State::on(12.0, 0.0, 12.0, -0.00005), true, true),
            (on(5.0, f64::NAN, -1.0), false, false),
        ] {
            assert_eq!(without.check_absorbing(&state).is_ok(), is_ok, "{state:?}");
            assert_eq!(
                with.check_absorbing(&state).is_ok(),
                is_ok_with,
                "{state:?}"
            );
            let harmless = Limits {
                allow: vec![Permission::AbsorbWithoutLowestVoltage],
                ..limits(None)
            };
            assert!(harmless.check_absorbing(&state).is_ok());
        }
    }

    #[test]
    fn something_must_stop_discharging_without_a_connection() {
        let with = limits(Some(10.0));
        let measured = Ratings::default();
        let check = |limits: &Limits, state: &State, ratings: &Ratings, stays_on| {
            limits
                .check_discharge(state, Some(ratings), stays_on)
                .is_ok()
        };
        let low = on(5.0, 0.0, 0.0);
        assert!(!check(&with, &low, &measured, true));
        assert!(check(&with, &low, &measured, false));
        assert!(check(&with, &on(10.0, 0.0, 0.0), &measured, true));
        // The battery is connected the other way round.
        assert!(!check(&with, &on(11.0, -12.0, 0.0), &measured, true));
        assert!(check(&with, &on(-11.0, -12.0, 0.0), &measured, true));
        assert!(!check(&with, &on(-11.0, 12.0, 0.0), &measured, true));
        let own = Ratings {
            has_uvp: true,
            ..Default::default()
        };
        assert!(check(&with, &low, &own, true));
        let blind = Ratings {
            unmeasured_ampere: true,
            ..own
        };
        assert!(!check(&with, &low, &blind, true));
        assert!(!check(&with, &on(12.0, 0.0, 0.0), &blind, true));
        assert!(!check(&limits(None), &low, &blind, true));
    }

    /// @relation(INS-023, scope=function)
    #[test]
    fn set_current_must_not_discharge_a_source_unnoticed() {
        let holds = |ampere, highest_volt, lowest_volt, volt| State {
            held: Some(Held {
                ampere,
                highest_volt,
                lowest_volt,
            }),
            set_volt: None,
            set_ampere: None,
            ..on(0.0, volt, 0.0)
        };
        for (state, without, with) in [
            // Into "+".
            (holds(-1.0, 15.0, 0.0, 12.0), false, false),
            (holds(-1.0, 15.0, 0.0, 0.0), false, false),
            (holds(1.0, 15.0, 0.0, 12.0), true, true),
            (holds(1.0, 10.0, 0.0, 12.0), true, true),
            // It ends at the highest voltage, which is below that of the source.
            (holds(1.0, 5.0, 0.0, 12.0), true, false),
            (holds(0.0, 5.0, 0.0, 12.0), true, false),
            // The source is connected the other way round.
            (holds(1.0, 15.0, 0.0, -12.0), false, false),
            (holds(-1.0, 15.0, -11.0, -12.0), false, true),
            (holds(-1.0, 15.0, -5.0, -12.0), false, false),
        ] {
            for (limits, is_ok) in [(limits(None), without), (limits(Some(10.0)), with)] {
                let checked = limits.check_discharge(&state, None, true);
                assert_eq!(checked.is_ok(), is_ok, "{state:?} {checked:?}");
            }
            assert!(limits(Some(10.0))
                .check_discharge(&state, None, false)
                .is_ok());
        }
        // An empty source, and a load with a low resistance.
        let near_zero = |ampere, volt| State {
            ampere: Some(ampere),
            ..holds(ampere, 15.0, 0.0, volt)
        };
        assert!(limits(None)
            .check_absorbing(&near_zero(-1.0, 0.01))
            .is_err());
        assert!(limits(None).check_absorbing(&near_zero(1.0, -0.01)).is_ok());
    }
}
