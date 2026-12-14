//! Builds the ordered stimulus list an offline run classifies fixations over, from the session journal.
//!
//! `Session` first (every gaze row of the device), then `Validation 1`, `Validation 2`, ... numbered by order of completion, per device (an episode belongs to the device its `ValidationStart` names). A start then `Cancel`, or a start with no terminal row, is void: no stimulus, no number consumed. The episode's verdict is its result's `verdict` (from the artefact). A `ValidationRejected` row (operator rejection; no client emits it) keeps the number and suffixes the name. A `Validation n` window is `[start, end)` on device time: the journal's host stamps carried over by the device's `WallToDevice` (probe, else gaze arrival), never compared with gaze arrival times. Operator segments go in the report but are not stimuli.

use std::cmp::Ordering;
use std::collections::HashMap;

use gazedeck_core::recording_format::JournalEvent;

use crate::recorded_session::JournalRow;
use crate::validation_episode::ValidationEpisode;
use crate::wall_to_device::{WallClockSource, WallToDevice};

/// Name of the [`StimulusKind::Session`] stimulus: the one string a written result is recognised by ([`super::StimulusResult::is_whole_session`]).
pub const SESSION_STIMULUS: &str = "Session";

#[derive(Clone, Debug, PartialEq)]
pub enum StimulusKind {
    Session,
    Validation {
        episode_id: String,
        /// Completion order on this device, 1-based; a rejected episode keeps its number.
        number: u32,
        rejected: bool,
    },
}

/// Which gaze rows a stimulus takes, by their `device_ts`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Window {
    /// `Session`: every gaze row of the device.
    All,
    /// `[start, end)` device seconds, both bounds placed by `clock`.
    Device { start: f64, end: f64, clock: WallClockSource },
    /// A bound could not be carried onto device time: no sample, and no clock claimed.
    Unplaced,
}

#[derive(Clone, Debug)]
pub struct Stimulus {
    name: String,
    kind: StimulusKind,
    wall_start: f64,
    wall_end: f64,
    window: Window,
}

impl Stimulus {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> &StimulusKind {
        &self.kind
    }

    pub fn wall_start(&self) -> f64 {
        self.wall_start
    }

    pub fn wall_end(&self) -> f64 {
        self.wall_end
    }

    pub fn window(&self) -> Window {
        self.window
    }

    /// Whether the gaze row stamped `device_ts` belongs to this stimulus.
    pub fn contains_device(&self, device_ts: f64) -> bool {
        match self.window {
            Window::All => true,
            Window::Device { start, end, .. } => device_ts >= start && device_ts < end,
            Window::Unplaced => false,
        }
    }

    /// The clock that placed this window's device bounds; `None` on `Session` and on an unplaced window.
    pub fn window_clock(&self) -> Option<WallClockSource> {
        match self.window {
            Window::Device { clock, .. } => Some(clock),
            Window::All | Window::Unplaced => None,
        }
    }

    /// The `Validation n` number, `None` for `Session`; carried on the result so no reader parses [`Self::name`].
    pub fn validation_number(&self) -> Option<u32> {
        match self.kind {
            StimulusKind::Validation { number, .. } => Some(number),
            StimulusKind::Session => None,
        }
    }

    /// Name of validation `number`: `Validation n`, or `Validation n (rejected)`. The one place that format is written.
    fn validation_name(number: u32, rejected: bool) -> String {
        if rejected {
            format!("Validation {number} (rejected)")
        } else {
            format!("Validation {number}")
        }
    }
}

/// An operator-marked session segment (`free_use`, `calibration`, ...); in the report, not a stimulus.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct OperatorSegment {
    pub kind: String,
    pub wall_start: f64,
    pub wall_end: f64,
}

/// Operator segments paired by kind, latest start first (as `app/src/session/segments.rs` pairs live); one still open at the journal's end ends at `unclosed_end`. Sorted by start, journal order on a tie, so equal stamps read the same every run.
pub fn operator_segments(journal: &[JournalRow], unclosed_end: f64) -> Vec<OperatorSegment> {
    // `(wall_ts, seq)` per start: seq breaks start ties.
    let mut open: HashMap<&str, Vec<(f64, u64)>> = HashMap::new();
    let mut paired: Vec<(u64, OperatorSegment)> = Vec::new();
    for row in journal {
        match &row.row {
            JournalEvent::SegmentStart { kind } => open.entry(kind.as_str()).or_default().push((row.wall_ts, row.seq)),
            JournalEvent::SegmentEnd { kind } => {
                if let Some((wall_start, seq)) = open.get_mut(kind.as_str()).and_then(Vec::pop) {
                    paired.push((seq, OperatorSegment { kind: kind.clone(), wall_start, wall_end: row.wall_ts }));
                }
            }
            _ => {}
        }
    }
    for (kind, starts) in open {
        for (wall_start, seq) in starts {
            paired.push((seq, OperatorSegment { kind: kind.to_string(), wall_start, wall_end: unclosed_end }));
        }
    }
    paired.sort_by(|a, b| a.1.wall_start.partial_cmp(&b.1.wall_start).unwrap_or(Ordering::Equal).then(a.0.cmp(&b.0)));
    paired.into_iter().map(|(_, s)| s).collect()
}

pub struct Stimuli {
    stimuli: Vec<Stimulus>,
}

impl Stimuli {
    /// Stimulus list for `device_id` over its `device_wall_span` (first, last gaze-row wall timestamps). Episodes are paired by [`ValidationEpisode::completed`] and their journal stamps carried onto device time by `clock`, the device's own.
    pub fn build(journal: &[JournalRow], device_id: u32, device_wall_span: (f64, f64), clock: &WallToDevice) -> Self {
        // Journal order, never re-sorted by `wall_end`: the live Complete answer numbers the same way.
        let completed = ValidationEpisode::completed(journal, device_id);

        let mut stimuli = vec![Stimulus {
            name: SESSION_STIMULUS.to_string(),
            kind: StimulusKind::Session,
            wall_start: device_wall_span.0,
            wall_end: device_wall_span.1,
            window: Window::All,
        }];

        for ep in completed {
            let number = ep.number;
            let window = clock
                .span(ep.wall_start, ep.wall_end)
                .map_or(Window::Unplaced, |(start, end, clock)| Window::Device { start, end, clock });
            stimuli.push(Stimulus {
                name: Stimulus::validation_name(number, ep.rejected),
                kind: StimulusKind::Validation {
                    episode_id: ep.episode_id,
                    number,
                    rejected: ep.rejected,
                },
                wall_start: ep.wall_start,
                wall_end: ep.wall_end,
                window,
            });
        }

        Self { stimuli }
    }

    pub fn stimuli(&self) -> &[Stimulus] {
        &self.stimuli
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_clock() -> WallToDevice {
        WallToDevice::new(&[], &[])
    }

    /// Probe offset steps -235 ms at wall 100 (an NTP step): an episode at 101 would be smeared across the 10 s windows, so gaze arrival places it; one at 300 keeps the probe.
    #[test]
    fn clock_step_at_bound_falls_back_to_gaze_arrival() {
        use crate::recorded_session::RecordedDevice;
        use crate::tests::{gaze_row, probe_row};
        let offset = |host: f64| if host < 100.0 { 0.0 } else { -0.235 };
        let probe: Vec<_> = (0..800).map(|k| f64::from(k) * 0.5 + 0.25).map(|h| probe_row(h, offset(h))).collect();
        // 10 Hz gaze, true offset as the probe's, arriving 80 ms after capture.
        // None within 0.3 s of the step, so the host time of each is known from its device time.
        let gazes: Vec<_> =
            (0..4000).map(|k| f64::from(k) * 0.1).filter(|h| (h - 100.0).abs() > 0.3).map(|h| gaze_row(h + offset(h), 0.0, 0.0)).collect();
        let device = RecordedDevice::synthetic("Neon", gazes, Vec::new())
            .with_device_id(1)
            .with_gaze_wall(|d| (if d < 99.9 { d } else { d + 0.235 }) + 0.08)
            .with_clock_probe(probe);
        let mut journal = vec![
            row(0, 101.0, JournalEvent::ValidationStart { episode_id: "near".into(), device_id: 1 }),
            row(1, 103.0, JournalEvent::ValidationComplete { episode_id: "near".into() }),
            row(2, 300.0, JournalEvent::ValidationStart { episode_id: "far".into(), device_id: 1 }),
            row(3, 302.0, JournalEvent::ValidationComplete { episode_id: "far".into() }),
        ];
        journal.sort_by(|a, b| a.wall_ts.total_cmp(&b.wall_ts));
        let clock = device.wall_to_device();
        let stimuli = Stimuli::build(&journal, 1, (0.0, 400.0), &clock);
        let arrival = WallToDevice::new(&[], device.gazes());
        let near = stimuli.stimuli()[1].window();
        assert_eq!(
            near,
            Window::Device {
                start: arrival.device_at(101.0).unwrap(),
                end: arrival.device_at(103.0).unwrap(),
                clock: WallClockSource::GazeArrival
            }
        );
        let Window::Device { start, end, clock: far_clock } = stimuli.stimuli()[2].window() else { panic!("far placed") };
        assert_eq!(far_clock, WallClockSource::TwoWayProbe);
        assert!((start - (300.0 - 0.235)).abs() < 1e-9 && (end - (302.0 - 0.235)).abs() < 1e-9, "{start} {end}");
    }

    /// No probe and no gaze rows: the episode keeps its number but takes no sample and claims no clock.
    #[test]
    fn unmappable_window_is_empty_and_claims_no_clock() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 12.0, JournalEvent::ValidationComplete { episode_id: "a".into() }),
        ];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        let v = &stimuli.stimuli()[1];
        assert_eq!(v.name(), "Validation 1");
        assert_eq!(v.window(), Window::Unplaced);
        assert_eq!(v.window_clock(), None);
        assert!(!v.contains_device(11.0));
        let session = &stimuli.stimuli()[0];
        assert_eq!(session.window_clock(), None);
        assert!(session.contains_device(1.0e9), "Session takes every row");
    }

    fn row(seq: u64, wall_ts: f64, event: JournalEvent) -> JournalRow {
        JournalRow { seq, wall_ts, row: event }
    }

    #[test]
    fn session_is_always_first_and_spans_device_wall() {
        let journal: Vec<JournalRow> = vec![];
        let stimuli = Stimuli::build(&journal, 1, (100.0, 200.0), &no_clock());
        assert_eq!(stimuli.stimuli().len(), 1);
        assert_eq!(stimuli.stimuli()[0].name(), "Session");
        assert_eq!(stimuli.stimuli()[0].kind(), &StimulusKind::Session);
        assert_eq!(stimuli.stimuli()[0].wall_start(), 100.0);
        assert_eq!(stimuli.stimuli()[0].wall_end(), 200.0);
    }

    #[test]
    fn chronological_numbering_by_completion_order() {
        // Started out of numbering order, completed in reverse: numbering follows completion.
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 20.0, JournalEvent::ValidationStart { episode_id: "b".into(), device_id: 1 }),
            row(2, 30.0, JournalEvent::ValidationComplete { episode_id: "b".into() }),
            row(3, 40.0, JournalEvent::ValidationComplete { episode_id: "a".into() }),
        ];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        let names: Vec<&str> = stimuli.stimuli().iter().map(Stimulus::name).collect();
        assert_eq!(names, vec!["Session", "Validation 1", "Validation 2"]);
        // Validation 1 = episode "b" (completed first at t=30).
        match stimuli.stimuli()[1].kind() {
            StimulusKind::Validation { episode_id, .. } => assert_eq!(episode_id, "b"),
            StimulusKind::Session => panic!("expected Validation"),
        }
        match stimuli.stimuli()[2].kind() {
            StimulusKind::Validation { episode_id, .. } => assert_eq!(episode_id, "a"),
            StimulusKind::Session => panic!("expected Validation"),
        }
    }

    #[test]
    fn cancelled_episode_is_void_and_unnumbered() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 20.0, JournalEvent::ValidationCancel { episode_id: "a".into(), reason: "wearer slipped".into() }),
            row(2, 30.0, JournalEvent::ValidationStart { episode_id: "b".into(), device_id: 1 }),
            row(3, 40.0, JournalEvent::ValidationComplete { episode_id: "b".into() }),
        ];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        let names: Vec<&str> = stimuli.stimuli().iter().map(Stimulus::name).collect();
        assert_eq!(names, vec!["Session", "Validation 1"]);
    }

    #[test]
    fn rejected_episode_is_numbered_and_suffixed() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 20.0, JournalEvent::ValidationComplete { episode_id: "a".into() }),
            row(2, 25.0, JournalEvent::ValidationRejected { episode_id: "a".into() }),
        ];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        assert_eq!(stimuli.stimuli()[1].name(), "Validation 1 (rejected)");
        match stimuli.stimuli()[1].kind() {
            StimulusKind::Validation { rejected, .. } => assert!(*rejected),
            StimulusKind::Session => panic!("expected Validation"),
        }
    }

    /// The nodding mark is a step inside the episode: `Validation 1` still runs Start to Complete.
    #[test]
    fn the_nodding_mark_keeps_the_whole_episode() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 16.0, JournalEvent::ValidationNodStart { episode_id: "a".into() }),
            row(2, 28.0, JournalEvent::ValidationComplete { episode_id: "a".into() }),
        ];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        assert_eq!(stimuli.stimuli().len(), 2);
        assert_eq!((stimuli.stimuli()[1].wall_start(), stimuli.stimuli()[1].wall_end()), (10.0, 28.0));
    }

    #[test]
    fn unterminated_start_is_void() {
        let journal = vec![row(
            0,
            10.0,
            JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 },
        )];
        let stimuli = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        assert_eq!(stimuli.stimuli().len(), 1, "no Start without a terminal row may become a stimulus");
    }

    /// Two wearers validated interleaved: each device numbers only its own completed episodes.
    #[test]
    fn episodes_number_per_device() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a1".into(), device_id: 1 }),
            row(1, 12.0, JournalEvent::ValidationStart { episode_id: "b1".into(), device_id: 2 }),
            row(2, 20.0, JournalEvent::ValidationComplete { episode_id: "b1".into() }),
            row(3, 25.0, JournalEvent::ValidationComplete { episode_id: "a1".into() }),
            row(4, 30.0, JournalEvent::ValidationStart { episode_id: "b2".into(), device_id: 2 }),
            row(5, 40.0, JournalEvent::ValidationComplete { episode_id: "b2".into() }),
        ];
        let d1 = Stimuli::build(&journal, 1, (0.0, 100.0), &no_clock());
        let ids1: Vec<&str> = d1.stimuli().iter().skip(1).map(|s| match s.kind() {
            StimulusKind::Validation { episode_id, .. } => episode_id.as_str(),
            StimulusKind::Session => unreachable!(),
        }).collect();
        assert_eq!(ids1, vec!["a1"]);
        assert_eq!(d1.stimuli()[1].name(), "Validation 1");

        let d2 = Stimuli::build(&journal, 2, (0.0, 100.0), &no_clock());
        let ids2: Vec<&str> = d2.stimuli().iter().skip(1).map(|s| match s.kind() {
            StimulusKind::Validation { episode_id, .. } => episode_id.as_str(),
            StimulusKind::Session => unreachable!(),
        }).collect();
        assert_eq!(ids2, vec!["b1", "b2"]);
        assert_eq!(d2.stimuli()[2].name(), "Validation 2");

        let d3 = Stimuli::build(&journal, 3, (0.0, 100.0), &no_clock());
        assert_eq!(d3.stimuli().len(), 1);
    }

    /// Two devices with interleaved completes, a cancel and a reject: each device's number is its own completion order.
    #[test]
    fn validation_numbers_follow_completion_order_per_device() {
        let journal = vec![
            row(0, 10.0, JournalEvent::ValidationStart { episode_id: "a1".into(), device_id: 1 }),
            row(1, 11.0, JournalEvent::ValidationStart { episode_id: "b1".into(), device_id: 2 }),
            row(2, 15.0, JournalEvent::ValidationComplete { episode_id: "b1".into() }),
            row(3, 16.0, JournalEvent::ValidationCancel { episode_id: "a1".into(), reason: "slipped".into() }),
            row(4, 20.0, JournalEvent::ValidationStart { episode_id: "a2".into(), device_id: 1 }),
            row(5, 21.0, JournalEvent::ValidationStart { episode_id: "b2".into(), device_id: 2 }),
            row(6, 30.0, JournalEvent::ValidationComplete { episode_id: "b2".into() }),
            row(7, 31.0, JournalEvent::ValidationComplete { episode_id: "a2".into() }),
            row(8, 32.0, JournalEvent::ValidationRejected { episode_id: "b1".into() }),
            row(9, 40.0, JournalEvent::ValidationStart { episode_id: "a3".into(), device_id: 1 }),
            row(10, 50.0, JournalEvent::ValidationComplete { episode_id: "a3".into() }),
        ];
        let seen = |device: u32| -> Vec<(String, Option<u32>, Option<String>)> {
            Stimuli::build(&journal, device, (0.0, 100.0), &no_clock())
                .stimuli()
                .iter()
                .map(|s| {
                    let episode = match s.kind() {
                        StimulusKind::Validation { episode_id, .. } => Some(episode_id.clone()),
                        StimulusKind::Session => None,
                    };
                    (s.name().to_string(), s.validation_number(), episode)
                })
                .collect()
        };
        let v = |name: &str, n: u32, ep: &str| (name.to_string(), Some(n), Some(ep.to_string()));
        let session = ("Session".to_string(), None, None);
        // Device 1: a1 cancelled (no number), a2 then a3.
        assert_eq!(seen(1), vec![session.clone(), v("Validation 1", 1, "a2"), v("Validation 2", 2, "a3")]);
        // Device 2: b1 rejected keeps number 1, b2 is 2.
        assert_eq!(seen(2), vec![session, v("Validation 1 (rejected)", 1, "b1"), v("Validation 2", 2, "b2")]);
        // One number: the stimulus carries the pairing's number, episode by episode.
        for device in [1, 2] {
            let paired: Vec<(Option<u32>, Option<String>)> = ValidationEpisode::completed(&journal, device)
                .into_iter()
                .map(|e| (Some(e.number), Some(e.episode_id)))
                .collect();
            let named: Vec<(Option<u32>, Option<String>)> = seen(device).into_iter().skip(1).map(|(_, n, e)| (n, e)).collect();
            assert_eq!(named, paired, "device {device}");
        }

        // Host clock stepped back between two completes: journal order still numbers them.
        let stepped = vec![
            row(0, 1000.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 1 }),
            row(1, 1000.5, JournalEvent::ValidationComplete { episode_id: "a".into() }),
            row(2, 998.0, JournalEvent::ValidationStart { episode_id: "b".into(), device_id: 1 }),
            row(3, 999.5, JournalEvent::ValidationComplete { episode_id: "b".into() }),
        ];
        let got: Vec<(String, Option<u32>, Option<String>)> = Stimuli::build(&stepped, 1, (0.0, 2000.0), &no_clock())
            .stimuli()
            .iter()
            .skip(1)
            .map(|s| {
                let episode = match s.kind() {
                    StimulusKind::Validation { episode_id, .. } => Some(episode_id.clone()),
                    StimulusKind::Session => None,
                };
                (s.name().to_string(), s.validation_number(), episode)
            })
            .collect();
        assert_eq!(got, vec![v("Validation 1", 1, "a"), v("Validation 2", 2, "b")], "journal order, not wall_end");
    }

    #[test]
    fn unmatched_segment_start_closes_at_span_end() {
        let journal = vec![row(0, 10.0, JournalEvent::SegmentStart { kind: "free_use".into() })];
        let segs = operator_segments(&journal, 100.0);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].kind, "free_use");
        assert_eq!(segs[0].wall_start, 10.0);
        assert_eq!(segs[0].wall_end, 100.0);
    }

    #[test]
    fn matched_segment_uses_its_own_end() {
        let journal = vec![
            row(0, 10.0, JournalEvent::SegmentStart { kind: "free_use".into() }),
            row(1, 40.0, JournalEvent::SegmentEnd { kind: "free_use".into() }),
        ];
        let segs = operator_segments(&journal, 100.0);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].wall_start, 10.0);
        assert_eq!(segs[0].wall_end, 40.0);
    }
}
