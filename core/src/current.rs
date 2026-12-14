//! `Current<T>`: the replaceable holder a per-event reader consults.
//!
//! Pipelines spawn at activation; recording and broadcaster start later, so a
//! value snapshotted at spawn is `None` in every legal ordering. Readers read a
//! `Current<T>` per event (uncontended `parking_lot::RwLock` read: tens of ns).

use std::sync::Arc;

use parking_lot::RwLock;

/// Shared, swappable, read per event. Clone is a refcount bump.
pub type Current<T> = Arc<RwLock<Option<T>>>;

/// Build a [`Current`], optionally pre-filled (tests).
#[must_use]
pub fn current<T>(initial: Option<T>) -> Current<T> {
    Arc::new(RwLock::new(initial))
}
