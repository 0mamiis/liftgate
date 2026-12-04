//! One-shot callbacks on an injected monotonic clock.
//!
//! The wheel releases its strong reference when a deadline passes. Holding
//! another strong reference delays the callback. Watching through Weak does
//! not. No executor, retry, recurrence or application state lives here.
//!
//! ```
//! use liftgate_timing_wheel::TimingWheel;
//! let mut wheel = TimingWheel::new(64, 0).unwrap();
//! let watch = wheel.after(5, || println!("expired")).unwrap();
//! wheel.advance_to(3);
//! assert!(wheel.renew(5, &watch)); // same object, new deadline at tick 8
//! wheel.advance_to(5);
//! assert!(watch.upgrade().is_some());
//! wheel.advance_to(8); // last owner releases the callback
//! assert!(watch.upgrade().is_none());
//! ```
#![forbid(unsafe_code)]
mod index;
pub use index::{Address, TimerIndex};

use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicU64, Ordering},
};

type Action = Box<dyn FnOnce() + Send + 'static>;

/// A single callback, optionally shared by several routes. Dropping the last
/// reference after expiration runs it synchronously on the releasing thread.
/// Callbacks should be short and non-panicking. Transfer async work to an executor.
pub struct Timer {
    callback: Mutex<Option<Action>>,
    owner: Weak<()>,
}
impl Timer {
    fn new(owner: Weak<()>, callback: impl FnOnce() + Send + 'static) -> Arc<Self> {
        Arc::new(Self {
            callback: Mutex::new(Some(Box::new(callback))),
            owner,
        })
    }
    fn take(&self) -> Option<Action> {
        self.callback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
    /// Invalidate all routes to this callback, even after the wheel released it.
    pub fn cancel(&self) -> bool {
        self.take().is_some()
    }
    pub fn is_pending(&self) -> bool {
        self.owner.strong_count() != 0
            && self
                .callback
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        if self.owner.strong_count() != 0
            && let Some(action) = self
                .callback
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .take()
        {
            action();
        }
    }
}

/// Identity of a single placement, scoped to its wheel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    wheel: std::num::NonZeroU64,
    serial: u64,
    slot: u32,
}

/// Bucket ownership for arbitrary entries, including trait objects. Moving
/// between levels preserves the reference. Expiration and teardown release it.
/// No callback, cancellation policy or executor is required.
pub struct ReferenceWheel<T: ?Sized, Tag = ()> {
    id: std::num::NonZeroU64,
    serial: u64,
    index: TimerIndex,
    routes: Vec<Option<(Tag, Arc<T>, u64)>>,
    vacant: Vec<u32>,
    elapsed: Vec<u32>,
}
impl<T: ?Sized> ReferenceWheel<T> {
    /// Insert or extend the lifetime of the same object. Zero waits one tick.
    pub fn insert(&mut self, delay: u64, entry: &Arc<T>) -> bool {
        self.cursor()
            .checked_add(delay.max(1))
            .is_some_and(|tick| self.renew_at(tick, (), entry).is_some())
    }
}
impl<T: ?Sized, Tag> ReferenceWheel<T, Tag> {
    pub fn new(slots: u64, cursor: u64) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        Some(Self {
            id: std::num::NonZeroU64::new(id)?,
            serial: 0,
            index: TimerIndex::new(slots, cursor)?,
            routes: vec![],
            vacant: vec![],
            elapsed: vec![],
        })
    }
    pub fn cursor(&self) -> u64 {
        self.index.cursor()
    }
    pub fn levels(&self) -> u8 {
        self.index.levels()
    }

    /// Place a reference at a future absolute tick.
    pub fn schedule_at(&mut self, tick: u64, tag: Tag, timer: Arc<T>) -> Option<(Ticket, Address)> {
        if tick <= self.cursor() {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        let slot = if let Some(slot) = self.vacant.pop() {
            slot
        } else {
            let slot = u32::try_from(self.routes.len()).ok()?;
            self.index.resize(slot.checked_add(1)?);
            self.routes.push(None);
            slot
        };
        let address = self.index.arm_located(slot, tick)?;
        let ticket = Ticket {
            serial: self.serial,
            slot,
            wheel: self.id,
        };
        *self.routes.get_mut(slot as usize)? = Some((tag, timer, self.serial));
        Some((ticket, address))
    }
    /// Renew shared ownership by placing another reference at a future tick.
    /// Earlier placements stay valid. The last release determines lifetime.
    pub fn renew_at(&mut self, tick: u64, tag: Tag, entry: &Arc<T>) -> Option<(Ticket, Address)> {
        self.schedule_at(tick, tag, Arc::clone(entry))
    }
    fn route(&mut self, ticket: &Ticket) -> Option<&mut (Tag, Arc<T>, u64)> {
        let entry = self.routes.get_mut(ticket.slot as usize)?.as_mut()?;
        (self.id == ticket.wheel && entry.2 == ticket.serial).then_some(entry)
    }
    /// Access placement metadata without disturbing shared ownership.
    pub fn tag_mut(&mut self, ticket: &Ticket) -> Option<&mut Tag> {
        self.route(ticket).map(|entry| &mut entry.0)
    }
    /// Transfer both placement metadata and the held reference.
    pub fn remove(&mut self, ticket: &Ticket) -> Option<(Tag, Arc<T>)> {
        self.route(ticket)?;
        self.index.cancel(ticket.slot);
        self.vacant.push(ticket.slot);
        self.routes
            .get_mut(ticket.slot as usize)?
            .take()
            .map(|(tag, t, _)| (tag, t))
    }
    /// Advance and release elapsed references. No knowledge of callback behavior.
    pub fn advance_to(&mut self, tick: u64) {
        let mut released = Vec::new();
        self.collect_elapsed(tick, &mut released, |_, _| {});
    }
    /// For owners with shared state: collect references under the owner's
    /// lock and release them *outside* it. Callbacks can then re-enter safely.
    /// The observer sees the destination bucket, or None on leaving the wheel.
    pub fn collect_elapsed(
        &mut self,
        tick: u64,
        released: &mut Vec<Arc<T>>,
        mut moved: impl FnMut(&Tag, Option<Address>),
    ) {
        self.advance_with(
            tick,
            |tag, _, to| moved(tag, to),
            |_, entry| released.push(entry),
        );
    }
    /// Transfer elapsed placements to a caller-owned batch before releasing them.
    pub fn advance_with(
        &mut self,
        tick: u64,
        mut moved: impl FnMut(&Tag, &T, Option<Address>),
        mut release: impl FnMut(Tag, Arc<T>),
    ) {
        self.index
            .advance_observed(tick, &mut self.elapsed, |slot, address| {
                if let Some(Some((tag, timer, _))) = self.routes.get(slot as usize) {
                    moved(tag, timer, Some(address));
                }
            });
        for slot in self.elapsed.drain(..) {
            if let Some((tag, timer, _)) = self.routes.get_mut(slot as usize).and_then(Option::take)
            {
                self.vacant.push(slot);
                moved(&tag, &timer, None);
                release(tag, timer);
            }
        }
    }
}

/// One-shot callback adapter. Shutdown disarms outstanding callbacks.
pub struct TimingWheel {
    // Fields drop in declaration order. Disarm even externally held timers first.
    owner: Arc<()>,
    entries: ReferenceWheel<Timer>,
}
impl TimingWheel {
    pub fn new(slots: u64, cursor: u64) -> Option<Self> {
        Some(Self {
            owner: Arc::new(()),
            entries: ReferenceWheel::new(slots, cursor)?,
        })
    }
    fn owned(&self, handle: &Weak<Timer>) -> Option<Arc<Timer>> {
        handle
            .upgrade()
            .filter(|t| std::ptr::eq(t.owner.as_ptr(), Arc::as_ptr(&self.owner)))
    }
    /// Extend an existing callback. Shorter renewals do not shorten its lifetime.
    pub fn renew(&mut self, delay: u64, handle: &Weak<Timer>) -> bool {
        self.owned(handle)
            .is_some_and(|timer| timer.is_pending() && self.entries.insert(delay, &timer))
    }
    /// Disarm every placement. Empty references expire at their original ticks.
    pub fn cancel(&self, handle: &Weak<Timer>) -> bool {
        self.owned(handle).is_some_and(|timer| timer.cancel())
    }
    /// Register a one-shot callback. Zero waits until the next tick.
    pub fn after(
        &mut self,
        delay: u64,
        callback: impl FnOnce() + Send + 'static,
    ) -> Option<Weak<Timer>> {
        let tick = self.entries.cursor().checked_add(delay.max(1))?;
        let timer = Timer::new(Arc::downgrade(&self.owner), callback);
        if self.entries.renew_at(tick, (), &timer).is_none() {
            timer.cancel();
            return None;
        }
        Some(Arc::downgrade(&timer))
    }
    pub fn advance_to(&mut self, tick: u64) {
        self.collect_elapsed(tick, &mut Vec::new());
    }
    /// Drop this batch outside any lock the callback may acquire.
    pub fn collect_elapsed(&mut self, tick: u64, released: &mut Vec<Arc<Timer>>) {
        self.entries.collect_elapsed(tick, released, |_, _| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    #[test]
    fn same_entry_in_two_buckets_fires_once_on_last_release() {
        let mut w = TimingWheel::new(64, 0).unwrap();
        let (tx, rx) = mpsc::channel();
        let watch = w.after(1, move || tx.send(1).unwrap()).unwrap();
        assert!(w.renew(4100, &watch));
        w.advance_to(4096);
        assert!(rx.try_recv().is_err());
        let lease = watch.upgrade().unwrap();
        w.advance_to(4100);
        assert!(rx.try_recv().is_err());
        drop(lease);
        assert_eq!(rx.try_recv().unwrap(), 1);
        assert!(watch.upgrade().is_none());
    }
    #[test]
    fn foreign_ticket_cannot_remove_the_same_object() {
        let entry = Arc::new(());
        let mut a = ReferenceWheel::new(64, 0).unwrap();
        let mut b = ReferenceWheel::new(64, 0).unwrap();
        let (ticket, _) = a.renew_at(10, (), &entry).unwrap();
        b.insert(10, &entry);
        assert!(b.remove(&ticket).is_none());
    }
    #[test]
    fn stale_ticket_cannot_detach_reinserted_business_object() {
        let mut w = ReferenceWheel::new(64, 0).unwrap();
        let (first, _) = w.schedule_at(7, (), Arc::new(42)).unwrap();
        let (_, entry) = w.remove(&first).unwrap();
        let weak = Arc::downgrade(&entry);
        w.schedule_at(7, (), entry).unwrap();
        assert!(w.remove(&first).is_none());
        w.advance_to(7);
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn only_original_wheel_controls_callback_and_shutdown_disarms_held_expiry() {
        let mut a = TimingWheel::new(64, 0).unwrap();
        let mut b = TimingWheel::new(64, 0).unwrap();
        let handle = a.after(1, || panic!("wheel closed")).unwrap();
        assert!(!b.cancel(&handle));
        assert!(!b.renew(2, &handle));
        let lease = handle.upgrade().unwrap();
        a.advance_to(1);
        assert!(lease.is_pending());
        drop(a);
        assert!(!lease.is_pending());
        drop(lease);
    }
    #[test]
    fn cancellation_and_shutdown_are_silent() {
        let mut w = TimingWheel::new(64, 0).unwrap();
        let handle = w.after(0, || panic!("cancelled")).unwrap();
        let lease = handle.upgrade().unwrap();
        w.advance_to(1);
        assert!(w.cancel(&handle));
        assert!(!w.renew(2, &handle));
        drop(lease);
        assert!(!w.cancel(&handle));
        let shared = w.after(1, || panic!("shutdown")).unwrap();
        assert!(w.renew(20, &shared));
        w.advance_to(2);
        assert!(w.after(u64::MAX, || panic!("overflow")).is_none());
    }
}
