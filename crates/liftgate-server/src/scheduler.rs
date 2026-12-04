//! Gateway bindings for the recurring wheel. No commands or credentials in snapshots.
use crate::{
    acp_client::AcpBackend,
    quota::{QuotaContext, WARMUP, automatic, plan_probe},
    routes::AppState,
};
use liftgate_provider_registry::{launch_revision, persist::write_json_private};
use liftgate_scheduler::{Config, Edit, Policy, Spec, Wheel};
use liftgate_types::{provider::ProviderId, quota::QuotaFailureKind};
use std::{collections::BTreeMap, io::Read, path::PathBuf, sync::Mutex, time::Duration};
use tokio::{
    sync::{Notify, watch},
    task::JoinSet,
    time::Instant,
};

pub use liftgate_scheduler::{Completion, Details};
use std::sync::Arc;

/// The control plane supplies upgrade actions. No updater has its own clock.
pub trait UpdateJob: Send + Sync {
    fn initial_secs(&self) -> u32;
    fn refresh_period(&self) -> Option<u32>;
    fn sweep(&self) -> std::pin::Pin<Box<dyn Future<Output = Completion> + Send + '_>>;
}
const UPDATE: &str = "auto-update";
const CLEAN: &str = "session-cleanup";
fn defaults() -> Config {
    Config::new(BTreeMap::from([
        ("quota".into(), Policy::every(300, 30)),
        (UPDATE.into(), Policy::every(1800, 30)),
        (CLEAN.into(), Policy::every(60, 5)),
    ]))
}
/// Gateway-lifetime counters, independent of the bounded event log.
#[derive(Default, serde::Serialize)]
struct UpdateStats {
    attempts: u64,
    deferred: u64,
    updated_targets: u64,
}
impl UpdateStats {
    fn record(&mut self, result: &Completion) {
        self.attempts += 1;
        self.deferred += u64::from(result.status == "deferred_busy");
        // A sweep may change a target before a later target hits the idle gate.
        if let Some(d) = &result.details {
            self.updated_targets += d
                .targets
                .iter()
                .filter(|(_, status)| *status == "updated")
                .count() as u64;
        }
    }
}
struct Runtime {
    wheel: Wheel,
    updates: UpdateStats,
}

pub(crate) struct Service {
    start: Instant,
    runtime: Mutex<Runtime>,
    edits: Mutex<()>,
    path: Option<PathBuf>,
    invalid: bool,
    wake: Notify,
}
fn load(path: &std::path::Path) -> Option<Config> {
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(defaults()),
        Err(_) => return None,
    };
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    f.take(1_048_577).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 1_048_576 {
        return None;
    }
    let mut config: Config = serde_json::from_slice(&bytes).ok()?;
    // Older wheels only had quota and cleanup defaults. The host supplies this group.
    config
        .defaults
        .entry(UPDATE.into())
        .or_insert(Policy::every(1800, 30));
    if config
        .overrides
        .get(UPDATE)
        .is_some_and(|p| p.period_secs < 300)
    {
        return None;
    }
    (config.valid() && config.defaults.keys().eq(defaults().defaults.keys())).then_some(config)
}
impl Service {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn runtime(&self) -> std::sync::MutexGuard<'_, Runtime> {
        self.runtime.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn enabled(&self, id: &str) -> Option<bool> {
        if self.invalid {
            return None;
        }
        self.runtime()
            .wheel
            .config()
            .policy(&format!("quota/{id}"), "quota")
            .map(|p| p.enabled)
    }
    pub fn snapshot(&self) -> serde_json::Value {
        let rt = self.runtime();
        serde_json::json!({"wheel":rt.wheel,"updates":rt.updates,"now":self.now(),"invalid":self.invalid,"warmup":*WARMUP})
    }
    pub fn edit(&self, edit: Edit) -> Result<(), axum::http::StatusCode> {
        use axum::http::StatusCode;
        let _edit = self.edits.lock().unwrap_or_else(|e| e.into_inner());
        if self.invalid {
            return Err(StatusCode::CONFLICT);
        }
        if matches!(&edit,Edit::Group{id,..} if id==UPDATE)
            || matches!(&edit,Edit::Task{id,policy} if id==UPDATE && policy.period_secs<300)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let candidate = self
            .runtime()
            .wheel
            .candidate(edit)
            .ok_or(StatusCode::BAD_REQUEST)?;
        if let Some(path) = &self.path {
            write_json_private(path, &candidate).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        self.runtime().wheel.configure(candidate, self.now());
        self.wake.notify_one();
        Ok(())
    }
}
fn specs<B: AcpBackend>(
    state: &AppState<B>,
    ctx: &QuotaContext,
    warm: bool,
) -> BTreeMap<String, Spec> {
    let mut list = BTreeMap::from([(
        CLEAN.into(),
        Spec {
            group: CLEAN.into(),
            revision: String::new(),
            initial_secs: None,
        },
    )]);
    if warm {
        let registry = state.telemetry.provider_registry();
        let profiles = registry.profiles_with_effective_proxy();
        registry.forget_removed_quota(&profiles);
        for (p, proxy) in profiles {
            if plan_probe(&registry, ctx, &p, proxy.as_ref())
                .is_some_and(|(_, probe)| automatic(&p, &probe))
            {
                list.insert(
                    format!("quota/{}", p.id.as_str()),
                    Spec {
                        group: "quota".into(),
                        revision: launch_revision(&p, proxy.as_ref()),
                        initial_secs: Some(0),
                    },
                );
            }
        }
    }
    list
}
async fn execute<B: AcpBackend>(state: AppState<B>, id: &str, revision: &str) -> &'static str {
    if id == CLEAN {
        if state.pool.reap_expired_idle_sessions_with_pool(
            crate::telemetry::unix_timestamp_ms(),
            crate::session_pool::DEFAULT_MAX_IDLE_SESSION_AGE_MS,
            &state.agy_backends,
        ) > 0
        {
            state.telemetry.notify_change();
        }
        return "ok";
    }
    let registry = state.telemetry.provider_registry();
    let Some(p) = id
        .strip_prefix("quota/")
        .and_then(|s| ProviderId::try_new(s).ok())
        .and_then(|id| registry.profile(&id))
    else {
        return "cancelled";
    };
    let ctx = QuotaContext::for_gateway(&state);
    let proxy = registry.effective_proxy_for(&p);
    let Some((driver, probe)) = plan_probe(&registry, &ctx, &p, proxy.as_ref()) else {
        return "cancelled";
    };
    if !automatic(&p, &probe) || launch_revision(&p, proxy.as_ref()) != revision {
        return "cancelled";
    }
    let pending = registry.quota_cache().begin(
        p.id.as_str(),
        driver,
        probe,
        true,
        Instant::now() + ctx.limits.timeout,
    );
    registry.forget_removed_quota(&registry.profiles_with_effective_proxy());
    let answer = pending.wait().await;
    match answer.outcome {
        Ok(_) if answer.cached => "shared",
        Ok(_) => "ok",
        Err(e) => match e.failure.kind {
            QuotaFailureKind::NotInstalled => "missing",
            QuotaFailureKind::SignedOut => "signed_out",
            QuotaFailureKind::Timeout => "timeout",
            QuotaFailureKind::Unsupported => "unsupported",
            _ => "failed",
        },
    }
}
/// Start once per gateway. Workers are owned by the join set and cancelled on shutdown.
pub async fn run<B: AcpBackend>(
    state: AppState<B>,
    mut stop: watch::Receiver<bool>,
    updater: Option<Arc<dyn UpdateJob>>,
) {
    let path = state
        .config
        .settings_path
        .as_ref()
        .map(|p| p.with_file_name("scheduler.json"));
    let loaded = if let Some(p) = path.clone() {
        tokio::task::spawn_blocking(move || load(&p))
            .await
            .ok()
            .flatten()
    } else {
        Some(defaults())
    };
    let invalid = loaded.is_none();
    if invalid {
        tracing::error!("invalid scheduler.json: upgrades, warming and edits disabled");
    }
    let Some(wheel) = Wheel::new(loaded.unwrap_or_else(defaults)) else {
        return;
    };
    let registry = state.telemetry.provider_registry();
    if registry
        .scheduler
        .set(Service {
            start: Instant::now(),
            runtime: Mutex::new(Runtime {
                wheel,
                updates: Default::default(),
            }),
            edits: Mutex::new(()),
            path,
            invalid,
            wake: Notify::new(),
        })
        .is_err()
    {
        return;
    }
    let Some(service) = registry.scheduler.get() else {
        return;
    };
    let ctx = QuotaContext::for_gateway(&state);
    let mut workers = JoinSet::new();
    let mut runs = std::collections::HashMap::new();
    let mut dispatch = Vec::new();
    let mut reconcile = 0;
    loop {
        if *stop.borrow() {
            break;
        }
        if service.now() >= reconcile {
            let mut list = specs(&state, &ctx, *WARMUP && !invalid);
            if let Some(updater) = updater.as_ref().filter(|_| !invalid) {
                let host = Arc::clone(updater);
                if let Ok(Some(period)) =
                    tokio::task::spawn_blocking(move || host.refresh_period()).await
                    && let Ok(_edit) = service.edits.try_lock()
                {
                    let mut rt = service.runtime();
                    let wheel = &mut rt.wheel;
                    let inherited = Policy::every(period.clamp(15, 86400), 30.min(period));
                    if wheel.config().defaults.get(UPDATE) != Some(&inherited) {
                        let mut c = wheel.config().clone();
                        c.defaults.insert(UPDATE.into(), inherited);
                        wheel.configure(c, service.now());
                    }
                }
                list.insert(
                    UPDATE.into(),
                    Spec {
                        group: UPDATE.into(),
                        revision: String::new(),
                        initial_secs: Some(updater.initial_secs()),
                    },
                );
            }
            service.runtime().wheel.reconcile(list, service.now());
            reconcile = service.now() + 5000;
        }
        let next = {
            let mut rt = service.runtime();
            let wheel = &mut rt.wheel;
            let now = service.now();
            wheel.advance_into(now, &mut dispatch);
            for run in dispatch.drain(..) {
                let host = updater.clone();
                let state = state.clone();
                let id = run.id.clone();
                let revision = run.revision.clone();
                let task = workers.spawn(async move {
                    if id.as_ref() == UPDATE
                        && let Some(host) = host
                    {
                        host.sweep().await
                    } else {
                        execute(state, &id, &revision).await.into()
                    }
                });
                runs.insert(task.id(), run);
            }
            let tick = wheel.config().tick_ms;
            service.start + Duration::from_millis(((now / tick + 1) * tick).min(reconcile))
        };
        tokio::select! {
            biased;
            _=stop.wait_for(|s|*s)=>break,
            Some(done)=workers.join_next_with_id(),if !workers.is_empty()=>{
                let (id,result)=done.unwrap_or_else(|err|(err.id(),"failed".into()));
                if let Some(run)=runs.remove(&id){let mut rt=service.runtime();
                    if run.id.as_ref()==UPDATE{rt.updates.record(&result);}
                    rt.wheel.finish(run,result,service.now());}
            }
            _=service.wake.notified()=>{},
            _=tokio::time::sleep_until(next)=>{},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_confirmed_targets_even_in_a_partially_deferred_sweep() {
        let mut stats = UpdateStats::default();
        stats.record(&"up_to_date".into());
        stats.record(&"deferred_busy".into());
        assert_eq!(stats.updated_targets, 0);
        stats.record(&Completion {
            status: "deferred_busy",
            details: Some(Details {
                targets: vec![("agy", "updated"), ("lg", "deferred_busy")],
                reason: None,
            }),
            retry_secs: Some(60),
        });
        assert_eq!(
            (stats.attempts, stats.deferred, stats.updated_targets),
            (3, 2, 1)
        );
    }
}
