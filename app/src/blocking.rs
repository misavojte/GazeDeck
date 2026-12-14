//! Work that blocks, run off the caller's thread: [`run`].
//! Scoring and recording file I/O take ms to seconds (OneDrive downloads a cloud-only file on read). A sync Tauri command freezes the window's main thread, and inline in an `async` method it holds a runtime worker the device pipelines share. Every such `GazeDeck` method awaits [`run`].

/// Runs `work` on the blocking pool without blocking the caller. `what` names the work in the error: a panic is an `Err` ("<what> panicked"), never a crashed client.
///
/// # Errors
///
/// When `work` panics, or the runtime shuts down before it finished.
pub(crate) async fn run<T, F>(what: &str, work: F) -> Result<T, String>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(test)]
    let work = test_hooks::wrap(work);
    tokio::task::spawn_blocking(work).await.map_err(|e| {
        if e.is_panic() {
            format!("{what} panicked")
        } else {
            format!("{what} did not finish: {e}")
        }
    })
}

/// Test seams on [`run`], per calling thread so parallel tests do not see each other: offload count, a hold that parks the next offloaded work (at its start or at a named [`test_hooks::pause`] point), and a panic in the next one.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::{Cell, RefCell};
    use std::sync::{mpsc, Arc};

    thread_local! {
        static OFFLOADS: Cell<usize> = const { Cell::new(0) };
        static HOLD: RefCell<Option<Hold>> = const { RefCell::new(None) };
        static PANIC_NEXT: Cell<bool> = const { Cell::new(false) };
        static FAIL_AT: Cell<Option<&'static str>> = const { Cell::new(None) };
        static FAIL_HERE: Cell<Option<&'static str>> = const { Cell::new(None) };
        static PAUSE: RefCell<Option<Hold>> = const { RefCell::new(None) };
    }

    pub(crate) fn offloads() -> usize {
        OFFLOADS.with(Cell::get)
    }

    pub(crate) fn panic_next() {
        PANIC_NEXT.with(|p| p.set(true));
    }

    /// Every work offloaded from this thread from now on panics at [`fail_point`]`(point)` until `fail_at(None)`; unlike [`panic_next`] it passes over offloads that never reach the point.
    pub(crate) fn fail_at(point: Option<&'static str>) {
        FAIL_AT.with(|f| f.set(point));
    }

    pub(crate) fn fail_point(point: &'static str) {
        assert!(FAIL_HERE.with(Cell::get) != Some(point), "test hook: a panic at {point}");
    }

    /// The next work offloaded from this thread parks before it starts, until [`Held::release`].
    pub(crate) fn hold_next() -> Held {
        let (held, hold) = hold(None);
        hold.arm();
        held
    }

    /// The next work offloaded from this thread parks at [`pause`]`(point)` until [`Held::release`]; runs on unparked when it never reaches that point.
    pub(crate) fn hold_next_at(point: &'static str) -> Held {
        let (held, hold) = hold(Some(point));
        hold.arm();
        held
    }

    /// A hold not armed yet, and its handle: the test keeps the [`Held`], the thread that calls [`super::run`] arms the [`Hold`].
    pub(crate) fn hold(point: Option<&'static str>) -> (Held, Hold) {
        let entered = Arc::new(tokio::sync::Notify::new());
        let (release, wait) = mpsc::channel();
        (Held { entered: entered.clone(), release }, Hold { point, entered, wait })
    }

    /// Clears this thread's hold if no [`super::run`] took it; whether one was left. A call that returned before offloading would otherwise park the next work.
    pub(crate) fn disarm() -> bool {
        HOLD.with(|h| h.borrow_mut().take()).is_some()
    }

    /// Parks here if this thread's work was armed with a hold at `point`; once per hold.
    pub(crate) fn pause(point: &'static str) {
        let hold = PAUSE.with(|p| {
            let mut p = p.borrow_mut();
            if p.as_ref().is_some_and(|h| h.point == Some(point)) {
                p.take()
            } else {
                None
            }
        });
        if let Some(hold) = hold {
            hold.park();
        }
    }

    pub(crate) struct Hold {
        point: Option<&'static str>,
        entered: Arc<tokio::sync::Notify>,
        wait: mpsc::Receiver<()>,
    }

    impl Hold {
        pub(crate) fn arm(self) {
            HOLD.with(|h| *h.borrow_mut() = Some(self));
        }

        fn park(self) {
            // `notify_one` keeps a permit, so a test awaiting `entered` later still wakes.
            self.entered.notify_one();
            // Returns on a release, and with an error once the `Held` is dropped: a failing test frees what it parked.
            let _ = self.wait.recv();
        }
    }

    /// A parked offload. Dropping it releases the work.
    pub(crate) struct Held {
        entered: Arc<tokio::sync::Notify>,
        release: mpsc::Sender<()>,
    }

    impl Held {
        /// Resolves once the held work is parked (for a hold at a point: once it reached it).
        pub(crate) async fn entered(&self) {
            self.entered.notified().await;
        }

        pub(crate) fn release(self) {
            let _ = self.release.send(());
        }
    }

    /// Clears the thread's named hold when its work ends, also by panic.
    struct ClearPause;

    impl Drop for ClearPause {
        fn drop(&mut self) {
            let _ = PAUSE.try_with(|p| p.borrow_mut().take());
            let _ = FAIL_HERE.try_with(|f| f.set(None));
        }
    }

    pub(super) fn wrap<T, F>(work: F) -> impl FnOnce() -> T + Send + 'static
    where
        F: FnOnce() -> T + Send + 'static,
    {
        OFFLOADS.with(|c| c.set(c.get() + 1));
        let hold = HOLD.with(|h| h.borrow_mut().take());
        let panic = PANIC_NEXT.with(|p| p.replace(false));
        let fail = FAIL_AT.with(Cell::get);
        move || {
            let _clear = ClearPause;
            FAIL_HERE.with(|f| f.set(fail));
            match hold {
                // Signalled only when the work reaches its point: a test bounded on `entered` must fail when the point is gone.
                Some(hold) if hold.point.is_some() => PAUSE.with(|p| *p.borrow_mut() = Some(hold)),
                Some(hold) => hold.park(),
                None => {}
            }
            assert!(!panic, "test hook: a panic in blocking work");
            work()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::test_hooks::{hold_next, hold_next_at, panic_next, pause};

    const P: &str = "the test point";
    const HANG: Duration = Duration::from_secs(10);

    /// One blocking thread, so every run inherits whatever the one before left behind.
    fn one_blocking_thread() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .expect("a runtime")
    }

    #[tokio::test]
    async fn a_panic_in_blocking_work_is_an_error() {
        let err = super::run("the test work", || -> u32 { panic!("boom") }).await.unwrap_err();
        assert!(err.contains("the test work panicked"), "{err}");
        assert_eq!(super::run("the test work", || 7).await, Ok(7), "the next run is unaffected");
    }

    /// A test that fails while work is parked drops its `Held`: the work runs on, so the runtime can shut down.
    #[tokio::test]
    async fn a_dropped_hold_releases_the_work() {
        let held = hold_next();
        let work = tokio::spawn(super::run("the test work", || 7));
        tokio::time::timeout(HANG, held.entered()).await.expect("the work parks");
        drop(held);
        let done = tokio::time::timeout(HANG, work).await.expect("hang guard: a dropped hold freed nothing");
        assert_eq!(done.expect("joins"), Ok(7));
    }

    /// A hold at a point parks only the work armed with it, only at that point, only once (never at the start, not at another point, not the next work reaching the same point).
    #[test]
    fn a_named_hold_parks_only_its_own_work() {
        one_blocking_thread().block_on(async {
            let held = hold_next_at(P);
            let work = super::run("the test work", || {
                pause("another point");
                7
            });
            assert_eq!(tokio::time::timeout(HANG, work).await.expect("hang guard"), Ok(7));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), held.entered()).await.is_err(),
                "a hold at a point signalled before the work reached it"
            );
            // Not armed, reaches P on the same thread while that hold is alive: does not park.
            let work = super::run("the test work", || {
                pause(P);
                8
            });
            assert_eq!(tokio::time::timeout(HANG, work).await.expect("the unarmed run parked at P"), Ok(8));
            drop(held);

            let held = hold_next_at(P);
            let work = tokio::spawn(super::run("the test work", || {
                pause(P);
                pause(P);
                9
            }));
            tokio::time::timeout(HANG, held.entered()).await.expect("the armed run parks at P");
            assert!(!work.is_finished(), "the armed run went past P");
            held.release();
            let done = tokio::time::timeout(HANG, work).await.expect("the run parked twice at P");
            assert_eq!(done.expect("joins"), Ok(9));
        });
    }

    /// Work that panics before its point leaves no hold behind.
    #[test]
    fn a_panic_in_held_work_clears_its_pause() {
        one_blocking_thread().block_on(async {
            panic_next();
            let held = hold_next_at(P);
            let err = super::run("the test work", || {
                pause(P);
                7
            })
            .await
            .expect_err("the hook panics");
            assert!(err.contains("panicked"), "{err}");
            let work = super::run("the test work", || {
                pause(P);
                8
            });
            assert_eq!(tokio::time::timeout(HANG, work).await.expect("the next run inherited the hold"), Ok(8));
            drop(held);
        });
    }
}
