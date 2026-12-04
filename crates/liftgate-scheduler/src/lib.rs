//! Monotonic hashed timing wheel. Only expiration arms a timer's Drop action.
//! Executors own the work and report completion using the returned run token.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex},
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
    spec: Spec,
    group: String,
    policy: Policy,
    #[serde(skip)]
    epoch: u64,
    delay_secs: u32,
    retry: bool,
    deadline: Option<u64>,
    due: Option<u64>,
    jitter: u32,
    queued: bool,
    running: Option<u64>,
    last: Option<&'static str>,
    completed: u64,
    details: Option<Details>,
}
#[derive(Serialize)]
struct Event {
    seq: u64,
    details: Option<Details>,
    at: u64,
    id: String,
    kind: &'static str,
    due: Option<u64>,
    jitter: u32,
}
struct Timer {
    tick: u64,
    expiry: Option<(String, Arc<Mutex<Vec<String>>>)>,
}
impl Drop for Timer {
    fn drop(&mut self) {
        if let Some((id, sink)) = self.expiry.take() {
            sink.lock().unwrap_or_else(|e| e.into_inner()).push(id);
        }
    }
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
    epoch: u64,
    pub id: String,
    pub revision: String,
    token: u64,
}

#[derive(Serialize)]
pub struct Wheel {
    config: Config,
    cursor: u64,
    jobs: BTreeMap<String, Job>,
    events: VecDeque<Event>,
    seq: u64,
    #[serde(skip)]
    buckets: BTreeMap<u64, BTreeMap<String, Timer>>,
    #[serde(skip)]
    expired: Arc<Mutex<Vec<String>>>,
    #[serde(skip)]
    queue: VecDeque<String>,
    #[serde(skip)]
    active: BTreeMap<String, u64>,
}

impl Wheel {
    pub fn new(config: Config) -> Option<Self> {
        config.valid().then(|| Self {
            config,
            cursor: 0,
            jobs: BTreeMap::new(),
            events: VecDeque::new(),
            seq: 0,
            buckets: BTreeMap::new(),
            expired: Default::default(),
            queue: VecDeque::new(),
            active: BTreeMap::new(),
        })
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
    pub fn candidate(&self, edit: Edit) -> Option<Config> {
        let mut c = self.config.clone();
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
                self.jobs.get(&id)?;
                c.overrides.insert(id, policy);
            }
            Edit::Reset { id } => {
                c.overrides.remove(&id)?;
            }
        }
        c.valid().then_some(c)
    }
    fn record(&mut self, id: &str, kind: &'static str, at: u64) {
        self.seq += 1;
        if self.events.len() == 128 {
            self.events.pop_front();
        }
        let job = self.jobs.get(id);
        self.events.push_back(Event {
            seq: self.seq,
            details: None,
            at,
            id: id.into(),
            kind,
            due: job.and_then(|j| j.due),
            jitter: job.map_or(0, |j| j.jitter),
        });
    }
    fn insert(&mut self, id: &str, deadline: u64, now: u64) {
        let tick = deadline.div_ceil(self.config.tick_ms).max(self.cursor + 1);
        self.buckets
            .entry(tick % self.config.slots)
            .or_default()
            .insert(id.into(), Timer { tick, expiry: None });
        if let Some(j) = self.jobs.get_mut(id) {
            j.deadline = Some(deadline);
            j.due = Some(tick * self.config.tick_ms);
        }
        self.record(id, "scheduled", now);
    }
    fn renew(&mut self, id: &str, now: u64, delay_override: Option<u32>) {
        let Some(j) = self.jobs.get_mut(id) else {
            return;
        };
        j.retry = false;
        if !j.policy.enabled {
            j.deadline = None;
            j.due = None;
            j.jitter = 0;
            self.record(id, "paused", now);
            return;
        }
        let secs = delay_override.unwrap_or(j.policy.period_secs);
        j.delay_secs = secs;
        let max = j.policy.jitter_secs.min(secs);
        j.jitter = (RandomState::new().hash_one((id, self.seq)) % u64::from(max + 1)) as u32;
        let delay = 1000 * (u64::from(secs) + u64::from(j.jitter));
        self.insert(
            id,
            now / self.config.tick_ms * self.config.tick_ms + delay,
            now,
        );
    }
    /// Rebucket absolute deadlines without firing superseded timers.
    pub fn configure(&mut self, config: Config, now: u64) {
        if !config.valid() || !config.defaults.keys().eq(self.config.defaults.keys()) {
            return;
        }
        let resize = config.slots != self.config.slots || config.tick_ms != self.config.tick_ms;
        if resize {
            self.buckets.clear();
            self.cursor = now / config.tick_ms;
        }
        self.config = config;
        self.record("", "configured", now);
        for id in self.jobs.keys().cloned().collect::<Vec<_>>() {
            let Some(j) = self.jobs.get_mut(&id) else {
                continue;
            };
            let Some(policy) = self.config.policy(&id, &j.group) else {
                continue;
            };
            if policy != j.policy {
                let immediate = if j.policy.enabled {
                    None
                } else {
                    j.spec.initial_secs
                };
                j.epoch += 1;
                j.policy = policy;
                j.queued = false;
                self.cancel(&id);
                self.renew(&id, now, immediate);
            } else if resize && let Some(d) = j.deadline {
                self.insert(&id, d, now);
            }
        }
    }
    fn cancel(&mut self, id: &str) {
        for bucket in self.buckets.values_mut() {
            bucket.remove(id);
        }
        self.queue.retain(|k| k != id);
    }
    pub fn reconcile(&mut self, specs: BTreeMap<String, Spec>, now: u64) {
        let removed: Vec<_> = self
            .jobs
            .iter()
            .filter(|(id, j)| specs.get(*id) != Some(&j.spec))
            .map(|(id, _)| id.clone())
            .collect();
        for id in removed {
            self.cancel(&id);
            self.jobs.remove(&id);
            self.record(&id, "removed", now);
        }
        for (id, spec) in specs {
            if self.jobs.contains_key(&id) {
                continue;
            }
            let Some(policy) = self.config.policy(&id, &spec.group) else {
                continue;
            };
            let immediate = spec.initial_secs;
            self.jobs.insert(
                id.clone(),
                Job {
                    group: spec.group.clone(),
                    spec,
                    policy,
                    queued: false,
                    running: None,
                    last: None,
                    completed: 0,
                    details: None,
                    epoch: 0,
                    delay_secs: 0,
                    retry: false,
                    deadline: None,
                    due: None,
                    jitter: 0,
                },
            );
            self.record(&id, "added", now);
            self.renew(&id, now, immediate);
        }
    }
    /// Sweep at most one revolution after suspension. Missed periods coalesce.
    pub fn advance(&mut self, now: u64) -> Vec<Run> {
        let tick = now / self.config.tick_ms;
        for n in 1..=tick.saturating_sub(self.cursor).min(self.config.slots) {
            if let Some(bucket) = self
                .buckets
                .get_mut(&((self.cursor + n) % self.config.slots))
            {
                bucket.retain(|id, timer| {
                    if timer.tick > tick {
                        return true;
                    }
                    timer.expiry = Some((id.clone(), Arc::clone(&self.expired)));
                    false
                });
            }
        }
        self.cursor = tick.max(self.cursor);
        let fired = std::mem::take(&mut *self.expired.lock().unwrap_or_else(|e| e.into_inner()));
        for id in fired {
            if let Some(j) = self.jobs.get_mut(&id) {
                if j.running.is_none() && !j.queued {
                    j.queued = true;
                    self.queue.push_back(id.clone());
                    self.record(&id, "queued", now);
                } else {
                    self.record(&id, "skipped", now);
                }
                self.renew(&id, now, None);
            }
        }
        let mut runs = Vec::new();
        for _ in 0..self.queue.len() {
            if self.active.len() >= self.config.concurrency {
                break;
            }
            let Some(id) = self.queue.pop_front() else {
                break;
            };
            if self.active.contains_key(&id) {
                self.queue.push_back(id);
                continue;
            }
            self.record(&id, "running", now);
            if let Some(j) = self.jobs.get_mut(&id) {
                j.queued = false;
                j.running = Some(self.seq);
                self.active.insert(id.clone(), self.seq);
                runs.push(Run {
                    id,
                    token: self.seq,
                    epoch: j.epoch,
                    revision: j.spec.revision.clone(),
                });
            }
        }
        runs
    }
    pub fn finish(&mut self, run: Run, result: impl Into<Completion>, now: u64) {
        if self.active.get(&run.id) != Some(&run.token) {
            return;
        }
        self.active.remove(&run.id);
        if let Some(j) = self.jobs.get_mut(&run.id)
            && j.running == Some(run.token)
        {
            j.running = None;
            let result = result.into();
            j.last = Some(result.status);
            j.details = result.details.clone();
            let retry = result
                .retry_secs
                .filter(|_| j.policy.enabled && j.epoch == run.epoch);
            j.completed += 1;
            self.record(&run.id, result.status, now);
            if let Some(event) = self.events.back_mut() {
                event.details = result.details;
            }
            if let Some(delay) = retry {
                self.cancel(&run.id);
                self.renew(&run.id, now, Some(delay));
                if let Some(j) = self.jobs.get_mut(&run.id) {
                    j.retry = true;
                }
                if let Some(event) = self.events.back_mut() {
                    event.kind = "retry";
                }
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
    fn drop_renews_across_revolutions_and_coalesces_after_sleep() {
        let mut w = wheel();
        let run = w.advance(1000).pop().unwrap();
        let due = w.jobs["a"].due.unwrap();
        assert!((301000..=331000).contains(&due));
        assert!(w.advance(due - 1).is_empty());
        assert!(w.advance(due).is_empty());
        assert!(w.events.iter().any(|e| e.kind == "skipped"));
        w.finish(run, "ok", due);
        for n in 1..100 {
            let now = n * 1_000_000;
            let run = w.advance(now).pop().unwrap();
            assert!(w.advance(now).is_empty());
            w.finish(run, "ok", now);
        }
        assert_eq!(w.events.len(), 128);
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
        let due = w.jobs["a"].due.unwrap();
        assert!((61000..=91000).contains(&due));
        assert_eq!(w.buckets.values().map(BTreeMap::len).sum::<usize>(), 1);
        let run = w.advance(due).pop().unwrap();
        let c = w
            .candidate(Edit::Task {
                id: "a".into(),
                policy: Policy::every(900, 0),
            })
            .unwrap();
        w.configure(c, due);
        w.finish(run, retry(), due);
        assert_eq!(w.jobs["a"].due, Some(due + 900000));
        assert!(w.advance(due + 899999).is_empty());
    }
    #[test]
    fn resize_pause_and_reset_never_fire_superseded_timers() {
        let mut w = wheel();
        let run = w.advance(1000).pop().unwrap();
        w.finish(run, "ok", 1000);
        let due = w.jobs["a"].due.unwrap();
        let mut c = w.config().clone();
        c.tick_ms = 250;
        c.slots = 32;
        w.configure(c.clone(), 1111);
        assert_eq!(w.jobs["a"].due, Some(due));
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
        assert_eq!(w.jobs["a"].last, None);
        let second = w.advance(2000).pop().unwrap();
        assert_eq!(second.id, "b");
        w.finish(second, "ok", 2000);
        assert_eq!(w.advance(2000).pop().unwrap().revision, "2");
    }
}
