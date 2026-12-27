//! Runs tests in the service. So they see the same instruments as the command
//! line and the web UI, and end safely if a client goes away.
//!
//! @relation(TST-006, scope=file)

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::{sleep_until, timeout};

use crate::service::{not_carried_out, rejected, Connection, Error, OffResult, Service};
use crate::setup::{BuiltIn, Driver};
use crate::test_file::{Settings, Signal, Step, Test};

/// Time between two set values of a ramp and between two looks at the
/// instruments.
const TICK: Duration = Duration::from_millis(100);
/// How long stopping a test waits for its last command and for switching off.
const END_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Running,
    /// All steps have run. This says nothing about measured values.
    Completed,
    Aborted,
}

/// The test that is running, or the last one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestRun {
    /// Counts the tests since the service was started.
    pub id: u64,
    pub name: String,
    pub progress: Progress,
    /// Number of the step, from 1.
    pub step: usize,
    pub steps: usize,
    pub step_name: String,
    /// Longest time in seconds by which a change was started too late.
    pub delay: f64,
    /// Why the test was aborted.
    pub error: Option<String>,
    /// Whether all outputs of the test were switched off at its end. `null`
    /// while it is running.
    pub outputs_off: Option<bool>,
}

/// The place for one test at a time.
#[derive(Default)]
pub struct Player(Mutex<Option<Current>>);

struct Current {
    run: watch::Sender<TestRun>,
    /// Why the test must end.
    abort: watch::Sender<Option<String>>,
    instruments: Vec<String>,
}

impl Player {
    pub fn view(&self) -> Option<TestRun> {
        let current = self.0.lock().unwrap();
        current.as_ref().map(|current| current.run.borrow().clone())
    }

    /// Whether a test is running that uses this instrument.
    pub fn uses(&self, instrument: &str) -> bool {
        self.0.lock().unwrap().as_ref().is_some_and(|current| {
            current.run.borrow().progress == Progress::Running
                && current.instruments.iter().any(|name| name == instrument)
        })
    }

    /// Waits until no test is running.
    pub async fn ended(&self) {
        let run = self.0.lock().unwrap().as_ref().map(|c| c.run.subscribe());
        if let Some(mut run) = run {
            let _ = run.wait_for(|run| run.progress != Progress::Running).await;
        }
    }

    /// Aborts the running test. The first reason stays.
    pub fn abort(&self, reason: &str) {
        if let Some(current) = &*self.0.lock().unwrap() {
            current.abort(reason);
        }
    }

    /// Nothing can abort the test between looking for that and its end.
    fn finish(
        &self,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
        mut errors: Vec<String>,
        off: bool,
    ) {
        let _current = self.0.lock().unwrap();
        if let (true, Err(reason)) = (errors.is_empty(), aborted(abort)) {
            errors.push(reason);
        }
        run.send_modify(|run| {
            run.progress = match errors.is_empty() {
                true => Progress::Completed,
                false => Progress::Aborted,
            };
            run.error = (!errors.is_empty()).then(|| errors.join("; "));
            run.outputs_off = Some(off);
        });
    }
}

impl Current {
    fn abort(&self, reason: &str) {
        self.abort.send_if_modified(|old| {
            let first = old.is_none();
            old.get_or_insert_with(|| reason.into());
            first
        });
    }
}

type Abort = watch::Receiver<Option<String>>;

fn aborted(abort: &Abort) -> Result<(), String> {
    abort.borrow().clone().map_or(Ok(()), Err)
}

impl Service {
    /// Starts a test and returns while it is running.
    ///
    /// @relation(TST-003, TST-006, SAF-001, scope=function)
    pub async fn start_test(self: &Arc<Self>, test: Test) -> Result<TestRun, Error> {
        let setup = &self.setup.setup;
        test.check(setup).map_err(rejected)?;
        let mut instruments: Vec<String> = Vec::new();
        for signal in test.steps.iter().flat_map(|step| step.signals.values()) {
            let name = signal.instrument(setup).map_err(rejected)?;
            if !instruments.iter().any(|known| known == name) {
                instruments.push(name.into());
            }
        }
        for name in &instruments {
            if !matches!(
                setup.instruments[name].driver,
                Driver::BuiltIn(BuiltIn::Simulated)
            ) {
                return Err(rejected(format!(
                    "tests run only with simulated instruments so far, and {name} is not one"
                )));
            }
        }
        let (run, abort) = {
            let mut current = self.player.0.lock().unwrap();
            // Stopping the service aborts a test that is here before.
            if self.is_stopping() {
                return Err(rejected("the service is stopping"));
            }
            let last = current.as_ref().map(|current| current.run.borrow().clone());
            if let Some(last) = last.as_ref().filter(|l| l.progress == Progress::Running) {
                let message = format!("the test \"{}\" is already running", last.name);
                return Err(rejected(message));
            }
            let run = watch::Sender::new(TestRun {
                id: last.map_or(1, |last| last.id + 1),
                name: test.name.clone(),
                progress: Progress::Running,
                step: 1,
                steps: test.steps.len(),
                step_name: test.steps[0].name.clone(),
                delay: 0.0,
                error: None,
                outputs_off: None,
            });
            let abort = watch::Sender::new(None);
            let receiver = abort.subscribe();
            *current = Some(Current {
                run: run.clone(),
                abort,
                instruments: instruments.clone(),
            });
            (run, receiver)
        };
        // From here on, nobody else can set these instruments or switch them on.
        for name in &instruments {
            if let Err(error) = self.free(name).await {
                // The test has switched nothing.
                let errors = vec![error.message.clone()];
                self.player.finish(&run, &abort, errors, false);
                return Err(error);
            }
        }
        let view = run.borrow().clone();
        let service = self.clone();
        tokio::spawn(async move {
            let (player, state, stop) = (service.clone(), run.clone(), abort.clone());
            let work = async move { player.play(&test, &state, &stop).await };
            let result = tokio::spawn(work)
                .await
                .unwrap_or_else(|e| Err(format!("error in DenLab: {e}")));
            let off = service.outputs_off(&instruments).await;
            let is_off = off.is_ok();
            let errors = [result, off].into_iter().filter_map(Result::err);
            service
                .player
                .finish(&run, &abort, errors.collect(), is_off);
        });
        Ok(view)
    }

    /// Ends the running test, switches off its outputs and waits for that.
    ///
    /// @relation(TST-008, scope=function)
    pub async fn stop_test(&self) -> Result<TestRun, Error> {
        let (mut run, instruments) = {
            let current = self.player.0.lock().unwrap();
            let running = current
                .as_ref()
                .filter(|current| current.run.borrow().progress == Progress::Running)
                .ok_or_else(|| rejected("no test is running"))?;
            running.abort("the test was stopped");
            (running.run.subscribe(), running.instruments.clone())
        };
        // At once, not only after the command that is just running. If it
        // fails, the end of the test tries it again and reports it.
        let _ = self.outputs_off(&instruments).await;
        let ended = run.wait_for(|run| run.progress != Progress::Running);
        let ended = timeout(END_TIMEOUT, ended).await;
        let ended = ended.ok().and_then(Result::ok).map(|run| run.clone());
        ended.ok_or_else(|| not_carried_out("the test does not end, an output may still be on"))
    }

    /// An error if the instrument cannot be used by a test now.
    async fn free(&self, name: &str) -> Result<(), Error> {
        let state = self.read_alone(name).await?.state;
        if state.is_none_or(|state| state.output_on) {
            return Err(rejected(format!(
                "a test begins with outputs that are off, but {name} is on"
            )));
        }
        Ok(())
    }

    /// @relation(TST-008, scope=function)
    async fn outputs_off(&self, instruments: &[String]) -> Result<(), String> {
        let results = join_all(instruments.iter().map(|name| self.switch_off_named(name))).await;
        let failed: Vec<String> = results
            .iter()
            .filter(|result| !result.off)
            .map(|OffResult { name, detail, .. }| format!("{name}: {detail}"))
            .collect();
        match failed.is_empty() {
            true => Ok(()),
            false => Err(failed.join("; ")),
        }
    }

    async fn play(
        &self,
        test: &Test,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
    ) -> Result<(), String> {
        for (i, step) in test.steps.iter().enumerate() {
            run.send_modify(|run| {
                run.step = i + 1;
                run.step_name = step.name.clone();
            });
            let result = self.play_step(step, run, abort).await;
            // A command that fails because of the abort is not the reason.
            aborted(abort)?;
            result.map_err(|e| format!("step \"{}\": {e}", step.name))?;
        }
        Ok(())
    }

    async fn play_step(
        &self,
        step: &Step,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
    ) -> Result<(), String> {
        let mut signals = BTreeMap::new();
        for signal in step.signals.values() {
            let nothing = Settings {
                volt: None,
                ampere: None,
                output_on: false,
            };
            signals.insert(signal.instrument(&self.setup.setup)?, (signal, nothing));
        }
        let mut events: Vec<f64> = step
            .signals
            .values()
            .flat_map(|signal| signal.events.iter().map(|event| event.at.0))
            .collect();
        events.sort_by(f64::total_cmp);
        events.dedup();
        let mut events = events.into_iter().peekable();
        let duration = step.duration.0;
        let started = Instant::now();
        let mut look = 0.0;
        loop {
            // Events all take place, in their order and with their values, even
            // if one is late. A look between them is left out then.
            let event = events.next_if(|event| *event <= look);
            let time = event.unwrap_or(look);
            let end = event.is_none() && time >= duration;
            let time = time.min(duration);
            let due = started + Duration::from_secs_f64(time);
            let mut abort_now = abort.clone();
            tokio::select! {
                biased;
                _ = abort_now.wait_for(Option::is_some) => {}
                _ = sleep_until(due.into()) => {}
            }
            aborted(abort)?;
            if end {
                break;
            }
            let delay = due.elapsed().as_secs_f64();
            run.send_if_modified(|run| {
                let longer = delay > run.delay;
                run.delay = run.delay.max(delay);
                longer
            });
            let changes = signals
                .iter_mut()
                .map(|(name, (signal, settings))| self.apply(name, signal, time, settings, abort));
            try_join_all(changes).await?;
            look = started.elapsed().as_secs_f64().max(time) + TICK.as_secs_f64();
        }
        // A protection may have tripped since the last look.
        for (name, (_, settings)) in &signals {
            if settings.output_on {
                self.read_alone(name).await.map_err(|e| e.message)?;
                self.still_on(name)?;
            }
        }
        let instruments: Vec<String> = signals.keys().map(|name| name.to_string()).collect();
        self.outputs_off(&instruments).await
    }

    /// Brings an instrument to what applies at this time.
    async fn apply(
        &self,
        name: &str,
        signal: &Signal,
        time: f64,
        settings: &mut Settings,
        abort: &Abort,
    ) -> Result<(), String> {
        // Read before looking for an abort. So the output cannot be switched on
        // if somebody switches it off from now on.
        let switched_off = self.switched_off(name);
        aborted(abort)?;
        if settings.output_on {
            self.still_on(name)?;
        }
        let new = signal.settings(time);
        if settings.output_on && !new.output_on {
            self.outputs_off(&[name.to_string()]).await?;
        }
        let error = |e: Error| format!("at {time:.3} s: {name}: {}", e.message);
        let changed = |old: Option<f64>, new: Option<f64>| new.filter(|_| old != new);
        let volt = changed(settings.volt, new.volt);
        let ampere = changed(settings.ampere, new.ampere);
        if volt.is_some() || ampere.is_some() {
            let set = self.set_for_test(name, volt, ampere);
            set.await.map_err(error)?;
        }
        if !settings.output_on && new.output_on {
            let on = self.switch_on_for_test(name, switched_off);
            on.await.map_err(error)?;
        }
        *settings = new;
        Ok(())
    }

    /// An error if an output is off that must be on, for example because a
    /// protection has tripped.
    fn still_on(&self, name: &str) -> Result<(), String> {
        let view = self.view_of(name);
        match view.state {
            Some(state) if state.output_on => Ok(()),
            Some(state) => Err(match state.tripped {
                Some(tripped) => format!("{tripped} has switched off the output of {name}"),
                None => format!("the output of {name} is off, but must be on"),
            }),
            None if view.connection == Connection::Connected => Ok(()),
            None => Err(format!("{name} is not connected any more")),
        }
    }
}
