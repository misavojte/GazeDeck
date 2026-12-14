//! The session's keep-awake request (`keep_awake.rs`): held from a start
//! that passed its refusals until `end_session` returns, released on every end
//! path, never stored for a cancelled start. A counting fake stands in for the
//! OS so the lifecycle is observable and the test machine's power settings are
//! never touched.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::tests::{gazedeck_with_a_device, ready_state};
use super::{AwakeScope, KeepAwake};
use crate::orchestrator::DeviceLiveState;
use crate::{AppEvent, GazeDeck};

/// A keep-awake backend that counts requests and releases, records the
/// scope asked for, may refuse, and may hold the acquisition at a gate.
#[derive(Clone, Default)]
struct Fake {
    acquired: Arc<AtomicUsize>,
    released: Arc<AtomicUsize>,
    scopes: Arc<Mutex<Vec<AwakeScope>>>,
    refuse: bool,
    /// `Some(false)` blocks the acquisition until [`Fake::open`].
    gate: Arc<(Mutex<Option<bool>>, Condvar)>,
    /// A file whose existence each release records in `seen_at_release`.
    probe: Arc<Mutex<Option<std::path::PathBuf>>>,
    seen_at_release: Arc<Mutex<Vec<bool>>>,
}

/// The fake's request: counts its own release and looks at the probe.
struct Release(Fake);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(probe) = self.0.probe.lock().unwrap().as_ref() {
            self.0.seen_at_release.lock().unwrap().push(probe.exists());
        }
        self.0.released.fetch_add(1, Ordering::SeqCst);
    }
}

impl Fake {
    fn refusing() -> Self {
        Self { refuse: true, ..Self::default() }
    }

    fn gated() -> Self {
        let fake = Self::default();
        *fake.gate.0.lock().unwrap() = Some(false);
        fake
    }

    fn open(&self) {
        *self.gate.0.lock().unwrap() = Some(true);
        self.gate.1.notify_all();
    }

    /// Put this fake behind `gazedeck`'s keep-awake, leaving the scope the
    /// constructor chose.
    fn install(&self, gazedeck: &mut GazeDeck) {
        let fake = self.clone();
        gazedeck.awake.backend = Arc::new(move |scope| {
            fake.scopes.lock().unwrap().push(scope);
            let (lock, opened) = &*fake.gate;
            let mut gate = lock.lock().unwrap();
            while *gate == Some(false) {
                gate = opened.wait(gate).unwrap();
            }
            drop(gate);
            if fake.refuse {
                return Err("access denied".into());
            }
            fake.acquired.fetch_add(1, Ordering::SeqCst);
            Ok(KeepAwake::new(Release(fake.clone())))
        });
    }

    fn counts(&self) -> (usize, usize) {
        (self.acquired.load(Ordering::SeqCst), self.released.load(Ordering::SeqCst))
    }

    fn held(&self) -> bool {
        let (acquired, released) = self.counts();
        acquired == released + 1
    }

    /// Wait (real time: the acquisition runs on a blocking thread) until
    /// `ready` holds, at most 5 s.
    async fn until(&self, what: &str, ready: impl Fn(&Self) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ready(self) {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

fn base(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gazedeck-awake-{name}-{}", uuid::Uuid::new_v4()))
}

/// A GazeDeck with device 7 in `live`, the fake installed, events to `events`.
fn with_fake(base: &std::path::Path, live: DeviceLiveState, fake: &Fake, events: crate::EventSink) -> GazeDeck {
    let mut gazedeck = gazedeck_with_a_device(base, 7, live, events);
    fake.install(&mut gazedeck);
    gazedeck
}

fn set_live(gazedeck: &GazeDeck, live: DeviceLiveState) {
    *gazedeck.orchestrator().devices.active.get(&7).expect("device 7").live_state.lock() = live;
}

fn stored(gazedeck: &GazeDeck) -> bool {
    gazedeck.orchestrator().session.keep_awake.is_some()
}

fn done(gazedeck: &GazeDeck, base: &std::path::Path) {
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(base).ok();
}

#[tokio::test]
async fn a_session_keeps_the_host_awake_until_it_ends() {
    let (fake, base) = (Fake::default(), base("session"));
    let gazedeck = Arc::new(with_fake(&base, DeviceLiveState::default(), &fake, crate::event::null_sink()));

    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(30)).await })
    };
    fake.until("the request during warm-up", |f| f.counts().0 == 1).await;
    // The fake counts the request before it returns; the start stores it just after.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !stored(&gazedeck) {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for the stored request");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(fake.held() && stored(&gazedeck), "held while the start waits for readiness");
    assert!(!start.is_finished(), "still warming up");

    set_live(&gazedeck, ready_state());
    start.await.unwrap().expect("the start records");
    assert!(gazedeck.session_dir().is_some(), "recording");
    assert!(fake.held(), "held while recording");

    set_live(&gazedeck, DeviceLiveState { link: gazedeck_core::telemetry::DeviceLink::Connecting, ..ready_state() });
    assert!(fake.held(), "a link drop does not release it");

    let footer = gazedeck.session_dir().expect("recording").join("footer.json");
    *fake.probe.lock().unwrap() = Some(footer);
    gazedeck.end_session().await.expect("the session ends");
    assert_eq!(fake.counts(), (1, 1), "one request, released once");
    assert_eq!(
        *fake.seen_at_release.lock().unwrap(),
        [true],
        "released after the footer is written: a sleep before it cuts the recording"
    );
    assert!(!stored(&gazedeck), "nothing left in the session");
    done(&gazedeck, &base);
}

#[tokio::test]
async fn a_failed_start_lets_the_host_sleep() {
    // Never ready: the start times out.
    let (fake, base_dir) = (Fake::default(), base("timeout"));
    let gazedeck = with_fake(&base_dir, DeviceLiveState::default(), &fake, crate::event::null_sink());
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_millis(200)).await.expect_err("never ready");
    assert_eq!(fake.counts(), (1, 1), "timed out start released its request");
    assert!(!stored(&gazedeck));
    done(&gazedeck, &base_dir);

    // Ready, but the recording cannot be opened: its folder sits under a file.
    let (fake, base_dir) = (Fake::default(), base("no-folder"));
    std::fs::write(&base_dir, b"a file, not a folder").unwrap();
    let gazedeck = with_fake(&base_dir.join("sessions"), ready_state(), &fake, crate::event::null_sink());
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect_err("no recording folder");
    assert_eq!(fake.counts(), (1, 1), "a start whose recording failed released its request");
    assert!(!stored(&gazedeck));
    gazedeck.stop_broadcaster();
    std::fs::remove_file(&base_dir).ok();
}

#[tokio::test]
async fn a_cancelled_start_lets_the_host_sleep() {
    // `cancel_start` alone: the CLI's signal during warm-up.
    // `end_session`: the GUI's Cancel.
    for by_end_session in [false, true] {
        let (fake, base) = (Fake::default(), base("cancel"));
        let gazedeck = Arc::new(with_fake(&base, DeviceLiveState::default(), &fake, crate::event::null_sink()));
        let start = {
            let gazedeck = gazedeck.clone();
            tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(30)).await })
        };
        fake.until("the request", |f| f.counts().0 == 1).await;
        if by_end_session {
            gazedeck.end_session().await.expect("cancel");
        } else {
            gazedeck.cancel_start();
        }
        let err = start.await.unwrap().expect_err("cancelled");
        assert_eq!(err, super::start::START_CANCELLED);
        assert_eq!(fake.counts(), (1, 1), "released (end_session: {by_end_session})");
        assert!(!stored(&gazedeck));
        done(&gazedeck, &base);
    }
}

/// The CLI's signal in the instant the recording opened keeps the recording
/// (`cancel_start_after_the_recording_opened_keeps_it`); its request must
/// stay with it until teardown.
#[tokio::test]
async fn a_cancel_after_the_recording_opened_keeps_the_host_awake_until_shutdown() {
    let (fake, base) = (Fake::default(), base("late-cancel"));
    let gazedeck = with_fake(&base, ready_state(), &fake, crate::event::null_sink());
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the start records");
    gazedeck.cancel_start();
    assert!(gazedeck.session_dir().is_some(), "the recording is kept");
    assert!(fake.held() && stored(&gazedeck), "and so is its request");

    gazedeck.shutdown().await.expect("teardown");
    assert_eq!(fake.counts(), (1, 1));
    assert!(!stored(&gazedeck));
    std::fs::remove_dir_all(&base).ok();
}

/// A request granted after its start was cancelled belongs to nobody: it is
/// released the moment it arrives and never stored.
#[tokio::test]
async fn a_late_acquire_for_a_cancelled_start_is_released() {
    let (fake, base) = (Fake::gated(), base("late-acquire"));
    let gazedeck = Arc::new(with_fake(&base, ready_state(), &fake, crate::event::null_sink()));
    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(30)).await })
    };
    fake.until("the acquisition to reach the OS", |f| !f.scopes.lock().unwrap().is_empty()).await;

    gazedeck.end_session().await.expect("cancel");
    let err = start.await.unwrap().expect_err("cancelled while the OS was asked");
    assert_eq!(err, super::start::START_CANCELLED);
    assert!(gazedeck.session_dir().is_none(), "no recording");
    assert_eq!(fake.counts(), (0, 0), "the OS has not answered yet");

    fake.open();
    fake.until("the late request to be released", |f| f.counts() == (1, 1)).await;
    assert!(!stored(&gazedeck), "never stored");
    done(&gazedeck, &base);
}

/// The window the test above cannot reach: the grant returns to a start whose
/// generation was bumped (the CLI's `cancel_start` on another thread) before
/// the start's select sees it. The generation check drops it.
#[tokio::test]
async fn a_grant_for_a_stale_generation_is_not_stored() {
    let (fake, base) = (Fake::default(), base("stale-grant"));
    let gazedeck = with_fake(&base, ready_state(), &fake, crate::event::null_sink());
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();
    gazedeck.cancel_start();

    gazedeck.hold_awake(generation, &[7]).await;
    assert!(!stored(&gazedeck), "a stale grant is never stored");
    assert_eq!(fake.counts(), (1, 1), "and released at once");

    gazedeck.hold_awake(generation + 1, &[7]).await;
    assert!(stored(&gazedeck) && fake.held(), "the current generation's grant is stored");
    gazedeck.end_session().await.unwrap();
    assert_eq!(fake.counts(), (2, 2));
    done(&gazedeck, &base);
}

#[tokio::test]
async fn shutdown_lets_the_host_sleep() {
    let (fake, base) = (Fake::default(), base("shutdown"));
    let gazedeck = with_fake(&base, ready_state(), &fake, crate::event::null_sink());
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the start records");
    assert!(fake.held());
    gazedeck.shutdown().await.expect("shutdown");
    assert_eq!(fake.counts(), (1, 1));
    assert!(!stored(&gazedeck));
    std::fs::remove_dir_all(&base).ok();
}

#[tokio::test]
async fn a_refused_start_keeps_the_running_sessions_request() {
    // A start in flight: a second start, with or without devices, is refused.
    let (fake, base_dir) = (Fake::default(), base("refused-starting"));
    let gazedeck = Arc::new(with_fake(&base_dir, DeviceLiveState::default(), &fake, crate::event::null_sink()));
    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(30)).await })
    };
    fake.until("the first start's request", |f| f.counts().0 == 1).await;
    for ids in [&[7][..], &[][..]] {
        let err = gazedeck.start_session(ids, Some("P01".into()), Duration::from_secs(1)).await.expect_err("refused");
        assert!(err.contains("already starting"), "{err}");
        assert_eq!(fake.counts(), (1, 0), "the refusal took nothing and released nothing");
    }
    set_live(&gazedeck, ready_state());
    start.await.unwrap().expect("the first start records");

    // A recording open: refused again, the request stays.
    let err = gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(1)).await.expect_err("refused");
    assert!(err.contains("already running"), "{err}");
    assert_eq!(fake.counts(), (1, 0));
    assert!(stored(&gazedeck));
    gazedeck.end_session().await.unwrap();
    done(&gazedeck, &base_dir);

    // No device listed, nothing running: refused before any request.
    let (fake, base_dir) = (Fake::default(), base("refused-empty"));
    let gazedeck = with_fake(&base_dir, ready_state(), &fake, crate::event::null_sink());
    gazedeck.start_session(&[], Some("P01".into()), Duration::from_secs(1)).await.expect_err("no device");
    assert_eq!(fake.counts(), (0, 0));
    assert!(fake.scopes.lock().unwrap().is_empty(), "the OS was never asked");
    done(&gazedeck, &base_dir);
}

#[tokio::test]
async fn a_refused_keep_awake_does_not_block_the_start() {
    let (fake, base) = (Fake::refusing(), base("refused-os"));
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = with_fake(&base, ready_state(), &fake, sink);

    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the session records anyway");
    assert!(gazedeck.session_dir().is_some(), "recording");
    assert!(!stored(&gazedeck), "nothing held");
    let warnings: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AppEvent::DeviceLog { level, message, .. } if level == "WARN" && message.contains("may sleep") => {
                Some(message.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1, "one warning to the operator: {warnings:?}");
    assert!(warnings[0].contains("access denied"), "{}", warnings[0]);

    gazedeck.end_session().await.unwrap();
    done(&gazedeck, &base);
}

/// The GUI keeps the display on (`with_display_awake`), the CLI only the
/// system: `GazeDeck::new`'s default, which the test constructors share.
#[tokio::test]
async fn the_display_scope_is_the_clients_choice() {
    for (display, expected) in [(false, AwakeScope::System), (true, AwakeScope::SystemAndDisplay)] {
        let (fake, base) = (Fake::default(), base("scope"));
        let mut gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), crate::event::null_sink());
        if display {
            gazedeck = gazedeck.with_display_awake();
        }
        fake.install(&mut gazedeck);
        gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the start records");
        assert_eq!(*fake.scopes.lock().unwrap(), [expected]);
        gazedeck.end_session().await.unwrap();
        done(&gazedeck, &base);
    }
}
