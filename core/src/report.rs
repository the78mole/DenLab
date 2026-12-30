//! Reports about a test: JUnit XML for programs, HTML for people.
//!
//! @relation(TST-021, scope=file)

use std::fmt::Write;
use std::time::Duration;

use serde::Deserialize;

use crate::player::{Check, Progress, TestRun, VariantResult, Verdict};
use crate::sync::Synced;
use crate::units::Second;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Junit,
    Html,
}

impl Format {
    /// Of a test that is over.
    pub fn report(self, run: &TestRun) -> String {
        match self {
            Self::Junit => junit(run),
            Self::Html => html(run),
        }
    }
}

/// For text and for attributes, in XML and HTML.
fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for char in text.chars() {
        match char {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\n' | '\t' | '\r' => escaped.push(' '),
            // XML does not allow these, not even as a number.
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => escaped.push('\u{fffd}'),
            _ => escaped.push(char),
        }
    }
    escaped
}

fn duration(run: &TestRun) -> Duration {
    let time = |text: &str| humantime::parse_rfc3339(text).ok();
    let ended = run.ended.as_deref().and_then(time);
    let duration = ended.zip(time(&run.started));
    let duration = duration.and_then(|(ended, started)| ended.duration_since(started).ok());
    duration.unwrap_or_default()
}

/// What went wrong apart from the measured values.
fn problems(run: &TestRun) -> Vec<String> {
    let aborted = run.progress != Progress::Completed;
    let reason = run.error.as_deref().unwrap_or("the test has not ended");
    let mut problems = Vec::new();
    if aborted {
        problems.push(format!("Aborted in step \"{}\": {reason}", run.step_name));
    }
    if run.outputs_off == Some(false) {
        problems.push("Outputs may still be on".into());
    }
    problems
}

/// One case says whether the test has run to its end, and there is one for each
/// check. So an aborted test is never green, although all checks until then have
/// passed.
fn junit(run: &TestRun) -> String {
    let verdicts = run.waits.iter().map(|wait| wait.verdict);
    let verdicts = verdicts.chain(run.checks.iter().map(|check| check.verdict));
    let verdicts = verdicts.chain(run.variants.iter().map(|variant| variant.verdict));
    let count = |verdict| verdicts.clone().filter(|v| *v == verdict).count();
    let problems = problems(run);
    let counts = format!(
        "tests=\"{}\" failures=\"{}\" errors=\"{}\" skipped=\"{}\" time=\"{:.3}\"",
        verdicts.clone().count() + 1,
        count(Verdict::Failed),
        usize::from(!problems.is_empty()),
        count(Verdict::NotEvaluated),
        duration(run).as_secs_f64(),
    );
    let name = escaped(&run.name);
    // An older service does not say it.
    let timestamp = match run.started.as_str() {
        "" => String::new(),
        started => format!(" timestamp=\"{}\"", escaped(started)),
    };
    let triggers = run.synced.iter().map(|synced| {
        let text = escaped(&trigger(synced));
        format!("      <property name=\"trigger\" value=\"{text}\"/>\n")
    });
    let triggers = String::from_iter(triggers);
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"DenLab\" {counts}>\n  \
         <testsuite name=\"{name}\"{timestamp} {counts}>\n    \
         <properties>\n      <property name=\"denlab\" value=\"{}\"/>\n{triggers}    </properties>\n    \
         <testcase classname=\"{name}\" name=\"The test runs to its end\"",
        crate::VERSION,
    );
    match problems.is_empty() {
        true => xml.push_str("/>\n"),
        false => {
            let message = escaped(&problems.join(". "));
            let _ = writeln!(xml, "><error message=\"{message}\"/></testcase>");
        }
    }
    for wait in &run.waits {
        let result = match wait.verdict {
            Verdict::Passed => String::new(),
            Verdict::Failed => format!("<failure message=\"{}\"/>", escaped(&wait.result())),
            Verdict::NotEvaluated => format!("<skipped message=\"{}\"/>", wait.result()),
        };
        let _ = writeln!(
            xml,
            "    <testcase classname=\"{name}.{}\" name=\"{}\">{result}<system-out>{}</system-out></testcase>",
            escaped(&step(wait.step, &wait.step_name)),
            escaped(&format!("wait at {} for {}", Second(wait.at), wait.condition())),
            escaped(&format!(
                "{}, at most {} with {} ({})",
                wait.result(),
                Second(wait.timeout),
                wait.instrument,
                wait.mode
            )),
        );
    }
    for check in &run.checks {
        let result = match check.verdict {
            Verdict::Passed => String::new(),
            Verdict::Failed => format!(
                "<failure message=\"measured {}, expected {}\"/>",
                escaped(&check.measured()),
                check.expected()
            ),
            Verdict::NotEvaluated => format!("<skipped message=\"{}\"/>", check.mode),
        };
        let _ = writeln!(
            xml,
            "    <testcase classname=\"{name}.{}\" name=\"{}\">{result}<system-out>{}</system-out></testcase>",
            escaped(&step(check.step, &check.step_name)),
            escaped(&format!("{} of {} {}", check.quantity, check.place(), time(check))),
            escaped(&format!(
                "Expected {}, measured {} in {} measurements with {} ({})",
                check.expected(),
                check.measured(),
                check.measurements,
                check.instrument,
                check.mode
            )),
        );
    }
    for variant in &run.variants {
        let result = match variant.verdict {
            Verdict::Passed => String::new(),
            Verdict::Failed => format!("<failure message=\"{}\"/>", variant.result()),
            Verdict::NotEvaluated => "<skipped/>".into(),
        };
        let _ = writeln!(
            xml,
            "    <testcase classname=\"{name}.{}\" name=\"{}\">{result}<system-out>{}</system-out></testcase>",
            escaped(&step(variant.step, &variant.step_name)),
            escaped(&format!("must {} with the model {}", variant.must, variant.name)),
            escaped(&measured(variant)),
        );
    }
    xml + "  </testsuite>\n</testsuites>\n"
}

fn step(number: usize, name: &str) -> String {
    format!("{number} {name}")
}

/// What starts together with a signal, and the path of the trigger.
///
/// @relation(SYN-007, scope=function)
fn trigger(synced: &Synced) -> String {
    let step = step(synced.step, &synced.step_name);
    format!("Step {step}, {synced}: {}", synced.path())
}

/// All wait points and checks with one of the other models, in one line.
fn measured(variant: &VariantResult) -> String {
    let waits = variant.waits.iter().map(|wait| {
        let (at, condition) = (Second(wait.at), wait.condition());
        format!("wait at {at} for {condition}: {}", wait.result())
    });
    let checks = variant.checks.iter().map(|check| {
        format!(
            "{} of {} {}: expected {}, measured {}",
            check.quantity,
            check.place(),
            time(check),
            check.expected(),
            check.measured()
        )
    });
    waits.chain(checks).collect::<Vec<_>>().join("; ")
}

fn time(check: &Check) -> String {
    if check.capture.is_some() {
        return format!("at {}", Second(check.from));
    }
    format!("from {} to {}", Second(check.from), Second(check.to))
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:70rem;margin:2rem auto;\
padding:0 1rem;color:#1c2430;background:#fff}table{border-collapse:collapse;width:100%}\
th,td{text-align:left;vertical-align:top;padding:.4rem 1rem .4rem 0;border-bottom:1px solid #d5dae1}\
dt{color:#566273}dl{display:grid;grid-template-columns:max-content 1fr;gap:.2rem 1.5rem}dd{margin:0}\
.passed{color:#1f7a4d}.failed{color:#a32116}";

/// One file without anything from elsewhere, so that it can be archived.
fn html(run: &TestRun) -> String {
    let (colour, result) = match run.outcome() {
        text if run.progress != Progress::Completed => ("failed", text),
        text => (class(run.verdict), text),
    };
    let name = escaped(&run.name);
    let mut html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n\
         <title>{name}: {result}</title>\n<style>{STYLE}</style>\n\
         <h1>{name}</h1>\n<p class=\"{colour}\"><strong>{result}</strong></p>\n"
    );
    for problem in problems(run) {
        let _ = writeln!(html, "<p class=\"failed\">{}</p>", escaped(&problem));
    }
    let _ = writeln!(
        html,
        "<dl><dt>Started</dt><dd>{} UTC</dd><dt>Duration</dt><dd>{:.1} s</dd>\
         <dt>Steps</dt><dd>{}</dd><dt>Longest delay of a change</dt><dd>{:.0} ms</dd>\
         <dt>DenLab</dt><dd>{}</dd></dl>",
        // Without the parts of a second.
        escaped(
            &run.started
                .replace('T', " ")
                .chars()
                .take(19)
                .collect::<String>()
        ),
        duration(run).as_secs_f64(),
        run.steps,
        run.delay * 1e3,
        crate::VERSION,
    );
    if !run.synced.is_empty() {
        html.push_str("<h2>Triggers</h2>\n<ul>\n");
        for synced in &run.synced {
            let text = trigger(synced);
            let _ = writeln!(html, "<li>{}</li>", escaped(&text));
        }
        html.push_str("</ul>\n");
    }
    if !run.waits.is_empty() {
        html.push_str(
            "<h2>Wait points</h2>\n<table>\n<thead><tr><th>Step<th>Time<th>Waiting for\
             <th>At most<th>Instrument<th>Result</thead>\n<tbody>\n",
        );
    }
    for wait in &run.waits {
        let _ = writeln!(
            html,
            "<tr><td>{}<td>{}<td>{}<td>{}<td>{} ({})<td class=\"{}\"><strong>{}</strong>: {}",
            escaped(&step(wait.step, &wait.step_name)),
            Second(wait.at),
            escaped(&wait.condition()),
            Second(wait.timeout),
            escaped(&wait.instrument),
            wait.mode,
            class(wait.verdict),
            wait.verdict,
            wait.result(),
        );
    }
    if !run.waits.is_empty() {
        html.push_str("</tbody>\n</table>\n");
    }
    if !run.waits.is_empty() || !run.synced.is_empty() {
        html.push_str("<h2>Expected values</h2>\n");
    }
    match run.checks.is_empty() {
        true => html.push_str("<p>No expected value was evaluated.</p>\n"),
        false => checks(run, &mut html),
    }
    if !run.variants.is_empty() {
        variants(run, &mut html);
    }
    html
}

fn checks(run: &TestRun, html: &mut String) {
    html.push_str(
        "<table>\n<thead><tr><th>Step<th>Signal<th>Time<th>Expected<th>Measured\
         <th>Measurements<th>Instrument<th>Result</thead>\n<tbody>\n",
    );
    for check in &run.checks {
        let _ = writeln!(
            html,
            "<tr><td>{}<td>{}, {}<td>{}<td>{}<td>{}<td>{}<td>{} ({})<td class=\"{}\"><strong>{}</strong>",
            escaped(&step(check.step, &check.step_name)),
            escaped(&check.place()),
            check.quantity,
            time(check),
            check.expected(),
            escaped(&check.measured()),
            check.measurements,
            escaped(&check.instrument),
            check.mode,
            class(check.verdict),
            check.verdict,
        );
    }
    html.push_str("</tbody>\n</table>\n");
}

fn variants(run: &TestRun, html: &mut String) {
    html.push_str(
        "<h2>Other models of the device under test</h2>\n<table>\n\
         <thead><tr><th>Step<th>Model<th>Measured<th>Result</thead>\n<tbody>\n",
    );
    for variant in &run.variants {
        let _ = writeln!(
            html,
            "<tr><td>{}<td>{}<td>{}<td class=\"{}\"><strong>{}</strong>: {}",
            escaped(&step(variant.step, &variant.step_name)),
            escaped(&variant.name),
            escaped(&measured(variant)),
            class(variant.verdict),
            variant.verdict,
            variant.result(),
        );
    }
    html.push_str("</tbody>\n</table>\n");
}

fn class(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Passed => "passed",
        Verdict::Failed => "failed",
        Verdict::NotEvaluated => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Mode, Quantity, WaitResult};
    use crate::sync::Synced;
    use crate::sync::{Path, Started};
    use crate::test_file::Must;

    fn run(verdict: Verdict) -> TestRun {
        TestRun {
            id: 1,
            name: "R&D <board>".into(),
            progress: Progress::Completed,
            step: 2,
            steps: 2,
            step_name: "Off".into(),
            variant: None,
            waiting: None,
            delay: 0.002,
            error: None,
            outputs_off: Some(true),
            verdict,
            started: "2026-12-27T04:00:00.000Z".into(),
            ended: Some("2026-12-27T04:00:01.500Z".into()),
            checks: vec![Check {
                step: 1,
                step_name: "\"On\"".into(),
                mode: Mode::Simulation,
                signal: "vin".into(),
                instrument: "supply".into(),
                quantity: Quantity::Voltage,
                from: 0.5,
                to: 1.0,
                min: Some(4.9),
                max: None,
                lowest: Some(4.5),
                highest: Some(5.0),
                measurements: 5,
                problem: None,
                capture: None,
                verdict,
            }],
            waits: vec![],
            variants: vec![],
            synced: vec![],
        }
    }

    /// @relation(SYN-007, scope=function)
    #[test]
    fn report_names_the_trigger_path() {
        let mut run = run(Verdict::Passed);
        let synced = Synced {
            step: 1,
            step_name: "On".into(),
            started: Started::Capture,
            name: "<edge>".into(),
            signal: "vin".into(),
            from: "supply".into(),
            to: "scope".into(),
            delay: 2e-6,
            path: Some(Path::Internal),
            problem: None,
            time_error: Some(5e-9),
        };
        let missing = Synced {
            path: None,
            problem: Some("no cable".into()),
            ..synced.clone()
        };
        run.synced = vec![synced, missing];
        let html = Format::Html.report(&run);
        let what = "Step 1 On, capture &quot;&lt;edge&gt;&quot; starts 2 us after &quot;vin&quot;:";
        for part in [
            "trigger inside of the instrument, time error at most 5 ns",
            "no trigger path: no cable",
        ] {
            let part = format!("{what} {part}");
            assert!(html.contains(&part), "{part} is missing in {html}");
            let xml = Format::Junit.report(&run);
            let property = format!("<property name=\"trigger\" value=\"{part}\"/>");
            assert!(xml.contains(&property), "{property} is missing in {xml}");
        }
    }

    /// @relation(TST-013, scope=function)
    #[test]
    fn a_fault_that_is_not_found_is_a_failure() {
        let mut run = run(Verdict::Passed);
        run.variants = vec![VariantResult {
            step: 1,
            step_name: "On".into(),
            name: "<open>".into(),
            must: Must::Fail,
            verdict: Verdict::Failed,
            checks: run.checks.clone(),
            waits: vec![],
        }];
        let xml = Format::Junit.report(&run);
        for part in [
            "tests=\"3\" failures=\"1\"",
            "name=\"must fail with the model &lt;open&gt;\"",
            "<failure message=\"it passes, but it must fail\"/>",
        ] {
            assert!(xml.contains(part), "{part} is missing in {xml}");
        }
        let html = Format::Html.report(&run);
        assert!(html.contains("&lt;open&gt;"), "{html}");
        assert!(html.contains("it passes, but it must fail"), "{html}");
    }

    #[test]
    fn junit_contains_limits_values_and_result() {
        let xml = Format::Junit.report(&run(Verdict::Failed));
        for part in [
            "tests=\"2\" failures=\"1\" errors=\"0\" skipped=\"0\" time=\"1.500\"",
            "timestamp=\"2026-12-27T04:00:00.000Z\"",
            "name=\"The test runs to its end\"/>",
            "classname=\"R&amp;D &lt;board&gt;.1 &quot;On&quot;\" name=\"voltage of vin from 0.5 s to 1 s\"",
            "<failure message=\"measured 4.5 V to 5 V, expected at least 4.9 V\"/>",
        ] {
            assert!(xml.contains(part), "{part} is missing in {xml}");
        }
        let xml = Format::Junit.report(&run(Verdict::Passed));
        assert!(
            !xml.contains("<failure") && !xml.contains("<error"),
            "{xml}"
        );
        let xml = Format::Junit.report(&run(Verdict::NotEvaluated));
        assert!(xml.contains("<skipped"), "{xml}");
    }

    /// @relation(TST-039, scope=function)
    #[test]
    fn waiting_time_is_in_the_reports() {
        let wait = |verdict, waited| WaitResult {
            step: 1,
            step_name: "On".into(),
            mode: Mode::Simulation,
            signal: "<vin>".into(),
            instrument: "supply".into(),
            quantity: Quantity::Voltage,
            min: Some(4.5),
            max: None,
            at: 0.5,
            hold: Some(0.2),
            timeout: 10.0,
            waited,
            last: Some(3.0),
            verdict,
        };
        let mut run = run(Verdict::Passed);
        run.waits = vec![
            wait(Verdict::Passed, Some(1.25)),
            wait(Verdict::Failed, Some(10.0)),
            wait(Verdict::NotEvaluated, None),
        ];
        run.checks.clear();
        let xml = Format::Junit.report(&run);
        for part in [
            "tests=\"4\" failures=\"1\" errors=\"0\" skipped=\"1\"",
            "name=\"wait at 0.5 s for voltage of &lt;vin&gt; at least 4.5 V for 0.2 s\"",
            "met after 1.2 s, at most 10 s with supply",
            "<failure message=\"not met within 10.0 s, last measured 3 V\"/>",
        ] {
            assert!(xml.contains(part), "{part} is missing in {xml}");
        }
        let html = Format::Html.report(&run);
        for part in [
            "&lt;vin&gt;",
            "met after 1.2 s",
            "skipped, ",
            "No expected value",
        ] {
            assert!(html.contains(part), "{part} is missing in {html}");
        }
        run.variants = vec![VariantResult {
            step: 1,
            step_name: "On".into(),
            name: "open".into(),
            must: Must::Fail,
            verdict: Verdict::Passed,
            checks: vec![],
            waits: vec![wait(Verdict::Failed, Some(10.0))],
        }];
        let html = Format::Html.report(&run);
        assert!(html.contains("for 0.2 s: not met within 10.0 s"), "{html}");
    }

    #[test]
    fn aborted_test_is_an_error_although_all_checks_have_passed() {
        let run = TestRun {
            progress: Progress::Aborted,
            error: Some("supply: lost\u{1}".into()),
            outputs_off: Some(false),
            ..run(Verdict::Passed)
        };
        let message =
            "Aborted in step &quot;Off&quot;: supply: lost\u{fffd}. Outputs may still be on";
        let xml = Format::Junit.report(&run);
        assert!(xml.contains("errors=\"1\""), "{xml}");
        assert!(
            xml.contains(&format!("<error message=\"{message}\"/>")),
            "{xml}"
        );
        let html = Format::Html.report(&run);
        assert!(
            html.contains("<title>R&amp;D &lt;board&gt;: Aborted</title>"),
            "{html}"
        );
        assert!(html.contains("Outputs may still be on"), "{html}");
    }

    #[test]
    fn html_contains_limits_values_and_result() {
        let html = Format::Html.report(&run(Verdict::Failed));
        for part in [
            "R&amp;D &lt;board&gt;",
            "at least 4.9 V",
            "4.5 V to 5 V",
            ">Failed<",
            "1.5 s",
            "2026-12-27 04:00:00 UTC",
        ] {
            assert!(html.contains(part), "{part} is missing in {html}");
        }
        assert!(!html.contains("<board>"));
    }
}
