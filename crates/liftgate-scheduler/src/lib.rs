//! Recurring scheduler over a hierarchical timing wheel. Only expiration arms a timer's Drop action.
//! Executors own the work and report completion using the returned run token.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{BuildHasher, RandomState},
    num::NonZeroU64,
    sync::{Arc, Mutex, OnceLock, Weak},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub enabled: bool,
    pub period_secs: u32,
    pub jitter_secs: u32,
}
impl Policy {
    pub const fn every(period_secs: u32, jitter_secs: u32) -> Self {
        Self {
            enabled: true,
            period_secs,
            jitter_secs,
        }
    }
    fn valid(self) -> bool {
        (15..=86400).contains(&self.period_secs) && self.jitter_secs <= self.period_secs.min(3600)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub tick_ms: u64,
    pub slots: u64,
    pub concurrency: usize,
    pub defaults: BTreeMap<String, Policy>,
    pub overrides: BTreeMap<String, Policy>,
}
impl Config {
    pub fn new(defaults: BTreeMap<String, Policy>) -> Self {
        Self {
            tick_ms: 1000,
            slots: 64,
            concurrency: 3,
            defaults,
            overrides: BTreeMap::new(),
        }
    }
    pub fn valid(&self) -> bool {
        (250..=5000).contains(&self.tick_ms)
            && matches!(self.slots, 32 | 64 | 128 | 256)
            && (1..=8).contains(&self.concurrency)
            && self.overrides.len() <= 1024
            && self
                .defaults
                .iter()
                .chain(&self.overrides)
                .all(|(id, p)| id.len() <= 256 && p.valid())
    }
    pub fn policy(&self, id: &str, group: &str) -> Option<Policy> {
        self.overrides
            .get(id)
            .or_else(|| self.defaults.get(group))
            .copied()
    }
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Wheel {
        tick_ms: u64,
        slots: u64,
        concurrency: usize,
    },
    Group {
        id: String,
        policy: Policy,
    },
    Task {
        id: String,
        policy: Policy,
    },
    Reset {
        id: String,
    },
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Spec {
    pub group: String,
    pub revision: String,
    pub initial_secs: Option<u32>,
}
#[derive(Serialize)]
pub struct Job {
    #[serde(skip)]
    ticket: Option<Ticket>,
    #[serde(skip)]
    callback: Arc<Recurring>,
    #[serde(skip)]
    observed: Option<Weak<Occurrence>>,
    #[serde(skip)]
    occurrence: u64,
    #[serde(skip)]
    revision: Arc<str>,
    #[serde(skip)]
    initial_secs: Option<u32>,
    group: Arc<str>,
    policy: Policy,
    #[serde(skip)]
    epoch: u64,
    delay_secs: u32,
    retry: bool,
    initial: bool,
    deadline: Option<u64>,
    due: Option<NonZeroU64>,
    jitter: u32,
    #[serde(skip)]
    released_from: Option<Address>,
    bucket: Option<Address>,
    queued: bool,
    running: Option<NonZeroU64>,
    last: Option<&'static str>,
    completed: u64,
    details: Option<Arc<Details>>,
}
#[derive(Serialize)]
struct Event {
    initial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<Address>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<Address>,
    seq: u64,
    details: Option<Arc<Details>>,
    at: u64,
    id: Arc<str>,
    kind: &'static str,
    due: Option<NonZeroU64>,
    jitter: u32,
}
use liftgate_timing_wheel::{Address, ReferenceWheel, Ticket};

/// One stable callback per registration. Each placement clones its Arc.
struct Recurring {
    name: Arc<str>,
    owner: Weak<Mutex<Agenda>>,
}

/// A placement owns its release action from insertion onward. Only a
/// deadline transfers the bucket's reference here. Removal leaves it empty.
#[derive(Default)]
struct Occurrence {
    token: u64,
    due: OnceLock<Arc<Recurring>>,
}
impl Drop for Occurrence {
    fn drop(&mut self) {
        if let Some(callback) = self.due.take()
            && let Some(owner) = callback.owner.upgrade()
        {
            owner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .on_period(&callback.name, self.token);
        }
    }
}
/// No separate allocation unless someone requests a per-occurrence lease.
enum Placement {
    Inline(Occurrence),
    Shared(Arc<Occurrence>),
}
impl Placement {
    fn observe(&mut self) -> Weak<Occurrence> {
        match self {
            Self::Shared(p) => Arc::downgrade(p),
            Self::Inline(p) => {
                let shared = Arc::new(std::mem::take(p));
                let weak = Arc::downgrade(&shared);
                *self = Self::Shared(shared);
                weak
            }
        }
    }
    fn expire(&self, callback: Arc<Recurring>) {
        let occurrence = match self {
            Self::Inline(p) => p,
            Self::Shared(p) => p.as_ref(),
        };
        let _ = occurrence.due.set(callback);
    }
}
type Clock = ReferenceWheel<Recurring, Placement>;

fn levels<S: serde::Serializer>(wheel: &Clock, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u8(wheel.levels())
}

#[derive(Clone, Serialize, Default)]
pub struct Details {
    pub targets: Vec<(&'static str, &'static str)>,
    pub reason: Option<String>,
}
pub struct Completion {
    pub status: &'static str,
    pub details: Option<Details>,
    pub retry_secs: Option<u32>,
}
impl From<&'static str> for Completion {
    fn from(status: &'static str) -> Self {
        Self {
            status,
            details: None,
            retry_secs: None,
        }
    }
}
pub struct Run {
    pub group: Arc<str>,
    pub id: Arc<str>,
    pub revision: Arc<str>,
    epoch: u64,
    token: u64,
}

#[derive(Default, Serialize)]
struct History {
    events: VecDeque<Event>,
    seq: u64,
}
impl History {
    fn record(&mut self, job: Option<&Job>, kind: &'static str, at: u64) -> &mut Event {
        self.seq += 1;
        if self.events.len() == 128 {
            self.events.pop_front();
        }
        let bucket = job.and_then(|j| j.bucket);
        self.events.push_back_mut(Event {
            initial: matches!(kind, "scheduled" | "queued") && job.is_some_and(|j| j.initial),
            seq: self.seq,
            from: matches!(kind, "queued" | "skipped" | "removed" | "paused")
                .then_some(bucket)
                .flatten(),
            to: matches!(kind, "scheduled" | "cascade")
                .then_some(bucket)
                .flatten(),
            details: None,
            at,
            id: job.map_or_else(|| Arc::from(""), |j| Arc::clone(&j.callback.name)),
            kind: if kind == "scheduled" && job.is_some_and(|j| j.retry) {
                "retry"
            } else {
                kind
            },
            due: job.and_then(|j| j.due),
            jitter: job.map_or(0, |j| j.jitter),
        })
    }
}
type Jobs = indexmap::IndexMap<Arc<str>, Job>;
struct Active {
    token: u64,
    name: Arc<str>,
}
#[derive(Serialize)]
struct Agenda {
    #[serde(skip)]
    owner: Weak<Mutex<Agenda>>,
    #[serde(skip)]
    now: u64,
    config: Arc<Config>,
    cursor: u64,
    jobs: Jobs,
    #[serde(flatten)]
    history: History,
    geometry_seq: u64,
    #[serde(rename = "levels", serialize_with = "levels")]
    timers: Clock,
    #[serde(skip)]
    queue: VecDeque<Arc<Recurring>>,
    #[serde(skip)]
    active: Vec<Active>,
    #[serde(skip)]
    random: RandomState,
}
enum Delay {
    Initial(u32),
    Retry(u32),
}
/// Recurring job policy and worker dispatch over a one-shot clock.
/// Callbacks only keep a weak link back to the agenda.
pub struct Scheduler {
    config: Arc<Config>,
    agenda: Arc<Mutex<Agenda>>,
    elapsed: Vec<Placement>,
}
/// Compatibility name for the dashboard scheduler.
pub type Wheel = Scheduler;
impl Serialize for Scheduler {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.state().serialize(s)
    }
}
impl Scheduler {
    pub fn new(config: Config) -> Option<Self> {
        if !config.valid() {
            return None;
        }
        let timers = Clock::new(config.slots, 0)?;
        let config = Arc::new(config);
        let agenda = Arc::new_cyclic(|owner| {
            Mutex::new(Agenda {
                owner: owner.clone(),
                now: 0,
                config: Arc::clone(&config),
                timers,
                cursor: 0,
                geometry_seq: 0,
                jobs: Jobs::default(),
                history: History::default(),
                queue: VecDeque::new(),
                active: Vec::new(),
                random: RandomState::new(),
            })
        });
        Some(Self {
            agenda,
            config,
            elapsed: Vec::new(),
        })
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Agenda> {
        self.agenda.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Observe the registered callback across renewals. No allocation.
    pub fn watch_task(&self, name: &str) -> Option<Weak<impl Send + Sync + use<>>> {
        let state = self.state();
        Some(Arc::downgrade(&state.jobs.get(name)?.callback))
    }
    /// Observe a single occurrence. The first observer allocates its shared
    /// lease. Holding it past expiry defers both delivery and renewal.
    pub fn watch(&self, name: &str) -> Option<Weak<impl Send + Sync + use<>>> {
        let mut state = self.state();
        let Agenda { jobs, timers, .. } = &mut *state;
        let job = jobs.get_mut(name)?;
        if let Some(weak) = &job.observed {
            return Some(weak.clone());
        }
        let weak = timers.tag_mut(job.ticket.as_ref()?)?.observe();
        job.observed = Some(weak.clone());
        Some(weak)
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
    pub fn candidate(&self, edit: Edit) -> Option<Config> {
        self.state().candidate(edit)
    }
    pub fn configure(&mut self, config: Config, now: u64) {
        self.config = {
            let mut state = self.state();
            state.configure(config, now);
            state.config.clone()
        };
    }
    pub fn reconcile(&mut self, specs: BTreeMap<String, Spec>, now: u64) {
        if specs.len() < self.elapsed.capacity() / 4 {
            self.elapsed.shrink_to(specs.len());
        }
        self.state().reconcile(specs, now);
    }
    /// Advance the clock and release due references outside the agenda lock.
    /// The clock does not dispatch work or choose recurrence.
    pub fn tick(&mut self, now: u64) {
        self.agenda
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(now, &mut self.elapsed);
        self.elapsed.clear();
    }
    pub fn dispatch_into(&mut self, now: u64, runs: &mut Vec<Run>) {
        self.state().dispatch(now, runs);
    }
    pub fn advance_into(&mut self, now: u64, runs: &mut Vec<Run>) {
        self.tick(now);
        self.dispatch_into(now, runs);
    }
    pub fn advance(&mut self, now: u64) -> Vec<Run> {
        let mut runs = Vec::new();
        self.advance_into(now, &mut runs);
        runs
    }
    pub fn finish(&mut self, run: Run, result: impl Into<Completion>, now: u64) {
        let result = result.into();
        self.state().finish(run, result, now);
    }
}

impl Agenda {
    pub fn candidate(&self, edit: Edit) -> Option<Config> {
        let mut c = (*self.config).clone();
        match edit {
            Edit::Wheel {
                tick_ms,
                slots,
                concurrency,
            } => {
                c.tick_ms = tick_ms;
                c.slots = slots;
                c.concurrency = concurrency;
            }
            Edit::Group { id, policy } => *c.defaults.get_mut(&id)? = policy,
            Edit::Task { id, policy } => {
                self.jobs.get(id.as_str())?;
                c.overrides.insert(id, policy);
            }
            Edit::Reset { id } => {
                c.overrides.remove(&id)?;
            }
        }
        c.valid().then_some(c)
    }
    fn place(&mut self, id: usize, deadline: u64, now: u64, placement: Placement) {
        let tick = deadline.div_ceil(self.config.tick_ms).max(self.cursor + 1);
        let Some((_, j)) = self.jobs.get_index_mut(id) else {
            return;
        };
        if let Some((ticket, bucket)) = self.timers.renew_at(tick, placement, &j.callback) {
            j.ticket = Some(ticket);
            j.bucket = Some(bucket);
            j.deadline = Some(deadline);
            j.due = NonZeroU64::new(tick.saturating_mul(self.config.tick_ms));
            self.history.record(Some(j), "scheduled", now);
        }
    }
    /// The recurring policy is the only callback that schedules a successor.
    fn on_period(&mut self, name: &str, occurrence: u64) {
        let Some((id, _, j)) = self.jobs.get_full_mut(name) else {
            return;
        };
        if j.occurrence != occurrence {
            return;
        }
        j.ticket = None;
        j.bucket = j.released_from.take();
        if j.running.is_none() && !j.queued {
            j.queued = true;
            self.queue.push_back(j.callback.clone());
            self.history.record(Some(j), "queued", self.now);
        } else {
            self.history.record(Some(j), "skipped", self.now);
        }
        self.renew(id, self.now, None);
    }
    fn renew(&mut self, id: usize, now: u64, delay_override: Option<Delay>) {
        let Some((_, j)) = self.jobs.get_index_mut(id) else {
            return;
        };
        if let Some(ticket) = j.ticket.take() {
            self.timers.remove(&ticket);
        }
        j.observed = None;
        j.released_from = None;
        j.occurrence = self.history.seq + 1;
        j.retry = j.policy.enabled && matches!(delay_override, Some(Delay::Retry(_)));
        j.initial = j.policy.enabled && matches!(delay_override, Some(Delay::Initial(_)));
        if !j.policy.enabled {
            j.deadline = None;
            j.due = None;
            j.jitter = 0;
            self.history.record(Some(j), "paused", now);
            j.bucket = None;
            return;
        }
        let secs = match delay_override {
            None => j.policy.period_secs,
            Some(Delay::Retry(t) | Delay::Initial(t)) => t,
        };
        j.delay_secs = secs;
        let max = j.policy.jitter_secs.min(secs);
        j.jitter = if max == 0 {
            0
        } else {
            (self.random.hash_one((id, self.history.seq)) % u64::from(max + 1)) as u32
        };
        let delay = 1000 * (u64::from(secs) + u64::from(j.jitter));
        let placement = Placement::Inline(Occurrence {
            token: j.occurrence,
            due: OnceLock::new(),
        });
        self.place(id, now.saturating_add(delay), now, placement);
    }
    /// Rebucket absolute deadlines without firing superseded timers.
    pub fn configure(&mut self, config: Config, now: u64) {
        if !config.valid() || !config.defaults.keys().eq(self.config.defaults.keys()) {
            return;
        }
        let resize = config.slots != self.config.slots || config.tick_ms != self.config.tick_ms;
        let mut previous = None;
        if resize {
            self.cursor = now / config.tick_ms;
            let Some(timers) = Clock::new(config.slots, self.cursor) else {
                return;
            };

            previous = Some(std::mem::replace(&mut self.timers, timers));
            self.geometry_seq = self.history.seq + 1;
            for j in self.jobs.values_mut() {
                j.bucket = None;
                j.released_from = None;
            }
        }
        self.config = Arc::new(config);
        self.history.record(None, "configured", now);
        for id in 0..self.jobs.len() {
            let Some((_, j)) = self.jobs.get_index_mut(id) else {
                continue;
            };
            let Some(policy) = self.config.policy(&j.callback.name, &j.group) else {
                continue;
            };
            if policy != j.policy {
                let first = if j.policy.enabled {
                    None
                } else {
                    j.initial_secs
                };
                j.epoch += 1;
                j.policy = policy;
                j.queued = false;
                self.renew(id, now, first.map(Delay::Initial));
            } else if let Some(old) = previous.as_mut()
                && let Some(d) = j.deadline
                && let Some((placement, _)) = j.ticket.take().and_then(|t| old.remove(&t))
            {
                self.place(id, d, now, placement);
            }
        }
        self.queue
            .retain(|id| self.jobs.get(&id.name).is_some_and(|j| j.queued));
    }

    fn reconcile(&mut self, specs: BTreeMap<String, Spec>, now: u64) {
        let previous = self.jobs.len();
        self.jobs.retain(|name, j| {
            if specs.get(name.as_ref()).is_some_and(|s| {
                s.group == j.group.as_ref()
                    && s.revision == j.revision.as_ref()
                    && s.initial_secs == j.initial_secs
            }) {
                return true;
            }
            if let Some(ticket) = j.ticket.take() {
                self.timers.remove(&ticket);
            }
            self.history.record(Some(j), "removed", now);
            false
        });
        if previous != self.jobs.len() {
            self.queue
                .retain(|entry| self.jobs.contains_key(&entry.name));
            if self.jobs.is_empty()
                && let Some(empty) = Clock::new(self.config.slots, self.cursor)
            {
                self.timers = empty;
            }
        }
        if self.jobs.is_empty() {
            self.jobs.reserve_exact(specs.len());
        }
        for (name, spec) in specs {
            if self.jobs.contains_key(name.as_str()) {
                continue;
            }
            let Some(policy) = self.config.policy(&name, &spec.group) else {
                continue;
            };
            let id = self.jobs.len();
            let name: Arc<str> = name.into();
            let job = Job {
                ticket: None,
                callback: Arc::new(Recurring {
                    name,
                    owner: self.owner.clone(),
                }),
                observed: None,
                occurrence: 0,
                revision: spec.revision.into(),
                initial_secs: spec.initial_secs,
                group: spec.group.into(),
                policy,
                released_from: None,
                bucket: None,
                queued: false,
                running: None,
                last: None,
                completed: 0,
                details: None,
                epoch: 0,
                delay_secs: 0,
                retry: false,
                initial: false,
                deadline: None,
                due: None,
                jitter: 0,
            };
            self.history.record(Some(&job), "added", now);
            self.jobs.insert(job.callback.name.clone(), job);
            self.renew(id, now, spec.initial_secs.map(Delay::Initial));
        }
        let len = self.jobs.len();
        if len < self.jobs.capacity() / 4 {
            self.jobs.shrink_to_fit();
            self.queue.shrink_to(len);
        }
    }

    fn tick(&mut self, now: u64, elapsed: &mut Vec<Placement>) {
        self.now = self.now.max(now);
        self.timers.advance_with(
            now / self.config.tick_ms,
            |_, callback, address| {
                if let Some(j) = self.jobs.get_mut(&callback.name) {
                    let Some(address) = address else {
                        j.released_from = j.bucket.take();
                        j.due = None;
                        j.deadline = None;
                        return;
                    };
                    let from = j.bucket.replace(address);
                    self.history.record(Some(j), "cascade", now).from = from;
                }
            },
            |placement, callback| {
                placement.expire(callback);
                elapsed.push(placement);
            },
        );
        self.cursor = self.timers.cursor();
    }
    fn dispatch(&mut self, now: u64, runs: &mut Vec<Run>) {
        let available = self.config.concurrency.saturating_sub(self.active.len());
        runs.reserve(available.min(self.queue.len()));
        for _ in 0..self.queue.len() {
            if self.active.len() >= self.config.concurrency {
                break;
            }
            let Some(entry) = self.queue.pop_front() else {
                break;
            };
            if self.active.iter().any(|a| a.name == entry.name) {
                self.queue.push_back(entry);
                continue;
            }
            if let Some(j) = self.jobs.get_mut(&entry.name) {
                self.history.record(Some(j), "running", now);
                j.queued = false;
                j.running = NonZeroU64::new(self.history.seq);
                self.active.push(Active {
                    token: self.history.seq,
                    name: Arc::clone(&j.callback.name),
                });
                runs.push(Run {
                    group: j.group.clone(),
                    id: Arc::clone(&j.callback.name),
                    token: self.history.seq,
                    epoch: j.epoch,
                    revision: Arc::clone(&j.revision),
                });
            }
        }
    }
    fn finish(&mut self, run: Run, result: Completion, now: u64) {
        let Some(pos) = self
            .active
            .iter()
            .position(|a| a.token == run.token && Arc::ptr_eq(&a.name, &run.id))
        else {
            return;
        };
        self.active.swap_remove(pos);
        if let Some((id, _, j)) = self.jobs.get_full_mut(&run.id)
            && j.running == NonZeroU64::new(run.token)
        {
            j.running = None;
            j.last = Some(result.status);
            let details = result.details.map(Arc::new);
            j.details = details.clone();
            let retry = result
                .retry_secs
                .filter(|_| j.policy.enabled && j.epoch == run.epoch);
            // A deferred attempt remains incomplete even if a concurrent edit
            // suppresses the retry timer.
            if result.retry_secs.is_none() {
                j.completed += 1;
            }
            self.history.record(Some(j), result.status, now).details = details;
            if let Some(delay) = retry {
                self.renew(id, now, Some(Delay::Retry(delay)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(rev: &str) -> Spec {
        Spec {
            group: "g".into(),
            revision: rev.into(),
            initial_secs: Some(0),
        }
    }
    fn wheel() -> Wheel {
        let mut c = Config::new(BTreeMap::from([("g".into(), Policy::every(300, 30))]));
        c.concurrency = 1;
        let mut w = Wheel::new(c).unwrap();
        w.reconcile(BTreeMap::from([("a".into(), spec("1"))]), 0);
        w
    }
    #[test]
    fn documented_route_1392() {
        let config = Config::new(BTreeMap::from([("g".into(), Policy::every(1392, 0))]));
        let mut w = Scheduler::new(config).unwrap();
        let mut task = spec("1");
        task.initial_secs = None;
        w.reconcile(BTreeMap::from([("a".into(), task)]), 0);
        assert_eq!(w.state().jobs[0].bucket, Some([2, 21]));
        assert!(w.advance(1_344_000).is_empty());
        assert_eq!(w.state().jobs[0].bucket, Some([1, 48]));
        let run = w.advance(1_392_000).pop().unwrap();
        assert_eq!(w.state().jobs[0].due.unwrap().get(), 2_784_000);
        w.finish(run, "ok", 1_392_000);
        let state = w.state();
        let events: Vec<_> = state.history.events.iter().map(|e| e.kind).collect();
        assert_eq!(
            events,
            [
                "added",
                "scheduled",
                "cascade",
                "queued",
                "scheduled",
                "running",
                "ok"
            ]
        );
    }
    #[test]
    fn fractional_start_never_shortens_a_period_or_retry() {
        let mut w = Scheduler::new(Config::new(BTreeMap::from([(
            "g".into(),
            Policy::every(1392, 0),
        )])))
        .unwrap();
        let now = 748_686;
        w.tick(now);
        let mut task = spec("1");
        task.initial_secs = None;
        w.reconcile(BTreeMap::from([("a".into(), task)]), now);
        assert!(w.advance(2_140_999).is_empty());
        let run = w.advance(2_141_000).pop().unwrap();
        w.finish(
            run,
            Completion {
                status: "busy",
                retry_secs: Some(60),
                details: None,
            },
            2_141_200,
        );
        assert!(w.advance(2_201_999).is_empty());
        assert_eq!(w.advance(2_202_000).len(), 1);
    }
    #[test]
    fn lease_survives_resize_and_renews_only_on_last_release() {
        let mut w = wheel();
        let task = w.watch_task("a").unwrap();
        let first = w.watch("a").unwrap();
        let lease = first.upgrade().unwrap();
        let mut c = w.config().clone();
        c.slots = 32;
        w.configure(c, 0);
        assert!(first.ptr_eq(&w.watch("a").unwrap()));
        assert!(w.advance(1000).is_empty());
        assert!(w.state().jobs[0].bucket.is_none());
        std::thread::spawn(move || drop(lease)).join().unwrap();
        assert!(first.upgrade().is_none());
        assert!(task.ptr_eq(&w.watch_task("a").unwrap()));
        assert!(w.watch("a").unwrap().upgrade().is_some());
        assert!(w.state().jobs[0].queued);
    }
    #[test]
    fn remove_disarms_a_held_expired_callback() {
        let mut w = wheel();
        let lease = w.watch("a").unwrap().upgrade().unwrap();
        w.tick(1000);
        w.reconcile(BTreeMap::new(), 1000);
        w.reconcile(BTreeMap::from([("a".into(), spec("2"))]), 1000);
        drop(lease);
        assert!(w.advance(1000).is_empty());
        assert_eq!(w.advance(2000).len(), 1);
    }
    #[test]
    fn drop_renews_across_revolutions_and_coalesces_after_sleep() {
        let mut w = wheel();
        let run = w.advance(1000).pop().unwrap();
        let due = w.state().jobs[0].due.map(NonZeroU64::get).unwrap();
        assert!((301000..=331000).contains(&due));
        assert!(w.advance(due - 1).is_empty());
        assert!(w.advance(due).is_empty());
        assert!(w.state().history.events.iter().any(|e| e.kind == "skipped"));
        w.finish(run, "ok", due);
        for n in 1..100 {
            let now = n * 1_000_000;
            let run = w.advance(now).pop().unwrap();
            assert!(w.advance(now).is_empty());
            w.finish(run, "ok", now);
        }
        assert_eq!(w.state().history.events.len(), 128);
    }
    #[test]
    fn busy_retry_replaces_regular_timer_and_respects_live_edits() {
        let mut w = wheel();
        let retry = || Completion {
            status: "deferred_busy",
            retry_secs: Some(60),
            details: None,
        };
        let run = w.advance(1000).pop().unwrap();
        w.finish(run, retry(), 1000);
        let due = w.state().jobs[0].due.map(NonZeroU64::get).unwrap();
        assert!((61000..=91000).contains(&due));
        assert!(w.state().jobs[0].retry);
        assert_eq!(w.state().jobs[0].completed, 0);
        assert!(!w.state().jobs[0].initial);
        assert_eq!(w.state().history.events.back().unwrap().kind, "retry");
        let run = w.advance(due).pop().unwrap();
        let c = w
            .candidate(Edit::Task {
                id: "a".into(),
                policy: Policy::every(900, 0),
            })
            .unwrap();
        w.configure(c, due);
        w.finish(run, retry(), due);
        assert_eq!(
            w.state().jobs[0].due.map(NonZeroU64::get),
            Some(due + 900000)
        );
        assert!(w.advance(due + 899999).is_empty());
    }
    #[test]
    fn resize_pause_and_reset_never_fire_superseded_timers() {
        let mut w = wheel();
        let run = w.advance(1000).pop().unwrap();
        w.finish(run, "ok", 1000);
        let due = w.state().jobs[0].due.map(NonZeroU64::get).unwrap();
        let mut c = w.config().clone();
        c.tick_ms = 250;
        c.slots = 32;
        w.configure(c.clone(), 1111);
        assert_eq!(w.state().jobs[0].due.map(NonZeroU64::get), Some(due));
        let policy = Policy {
            enabled: false,
            ..Policy::every(300, 0)
        };
        w.configure(
            w.candidate(Edit::Task {
                id: "a".into(),
                policy,
            })
            .unwrap(),
            1200,
        );
        assert!(w.advance(due).is_empty());
        w.configure(c, due);
        assert_eq!(w.advance(due + 250).len(), 1);
        assert!(
            w.candidate(Edit::Group {
                id: "g".into(),
                policy: Policy::every(15, 16)
            })
            .is_none()
        );
    }
    #[test]
    fn physical_history_tracks_insert_cascade_expiry_and_resize() {
        let mut w = wheel();
        w.reconcile(
            BTreeMap::from([(
                "a".into(),
                Spec {
                    initial_secs: Some(4200),
                    ..spec("2")
                },
            )]),
            0,
        );
        assert_eq!(w.state().timers.levels(), 3);
        assert_eq!(w.state().history.events.back().unwrap().to, Some([3, 1]));
        assert!(w.advance(4096000).is_empty());
        let middle = w.state().jobs[0].bucket.unwrap();
        assert_eq!(middle[0], 2);
        let due = w.state().jobs[0].due.unwrap().get();
        let boundary = due / 64000 * 64000;
        w.advance(boundary);
        if due > boundary {
            assert_eq!(w.state().history.events.back().unwrap().from, Some(middle));
            assert_eq!(
                w.state().jobs[0].bucket,
                Some([1, ((due / 1000) % 64) as u8])
            );
            w.advance(due);
        }
        assert!(
            w.state()
                .history
                .events
                .iter()
                .any(|e| e.kind == "queued" && e.from.is_some())
        );
        let mut c = w.config().clone();
        c.slots = 256;
        w.configure(c, due);
        assert!(w.state().geometry_seq > 0);
        let addr = w.state().history.events.back().unwrap().to;
        assert_eq!(addr, w.state().jobs[0].bucket);
    }
    #[test]
    fn compaction_preserves_live_tokens_queue_order_and_deadlines() {
        let mut w = wheel();
        let mut specs: BTreeMap<_, _> = ["a", "b", "c", "d"]
            .into_iter()
            .map(|id| (id.to_owned(), spec("1")))
            .collect();
        w.reconcile(specs.clone(), 0);
        let a = w.advance(1000).pop().unwrap();
        w.finish(a, "ok", 1000);
        let b = w.advance(1000).pop().unwrap();
        let due = w.state().jobs[1].due;
        specs.remove("a");
        specs.remove("c");
        specs.insert("e".into(), spec("2"));
        w.reconcile(specs, 1000);
        w.finish(b, "ok", 1000);
        assert_eq!(w.state().jobs[0].callback.name.as_ref(), "b");
        assert_eq!(w.state().jobs[0].last, Some("ok"));
        assert_eq!(w.state().jobs[0].due, due);
        for name in ["d", "e"] {
            let run = w.advance(2000).pop().unwrap();
            assert_eq!(run.id.as_ref(), name);
            w.finish(run, "ok", 2000);
        }
        let mut seen = Vec::new();
        while let Some(run) = w.advance(400000).pop() {
            seen.push(run.id.to_string());
            w.finish(run, "ok", 400000);
        }
        seen.sort();
        assert_eq!(seen, ["b", "d", "e"]);
    }
    #[test]
    fn revision_fences_inflight_completion_and_queue_is_fifo() {
        let mut w = wheel();
        w.reconcile(
            BTreeMap::from([("a".into(), spec("1")), ("b".into(), spec("1"))]),
            0,
        );
        let first = w.advance(1000).pop().unwrap();
        w.reconcile(
            BTreeMap::from([("a".into(), spec("2")), ("b".into(), spec("1"))]),
            1000,
        );
        assert!(w.advance(2000).is_empty());
        w.finish(first, "failed", 2000);
        assert_eq!(w.state().jobs[0].last, None);
        let second = w.advance(2000).pop().unwrap();
        assert_eq!(second.id.as_ref(), "b");
        w.finish(second, "ok", 2000);
        assert_eq!(w.advance(2000).pop().unwrap().revision.as_ref(), "2");
    }
}
