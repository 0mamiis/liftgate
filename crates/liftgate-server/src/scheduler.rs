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

const CLEAN: &str = "session-cleanup";
fn defaults() -> Config {
    Config::new(BTreeMap::from([
        ("quota".into(), Policy::every(300, 30)),
        (CLEAN.into(), Policy::every(60, 5)),
    ]))
}
pub(crate) struct Service {
    start: Instant,
    wheel: Mutex<Wheel>,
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
    let config: Config = serde_json::from_slice(&bytes).ok()?;
    (config.valid() && config.defaults.keys().eq(defaults().defaults.keys())).then_some(config)
}
impl Service {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn wheel(&self) -> std::sync::MutexGuard<'_, Wheel> {
        self.wheel.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn enabled(&self, id: &str) -> Option<bool> {
        if self.invalid {
            return None;
        }
        self.wheel()
            .config()
            .policy(&format!("quota/{id}"), "quota")
            .map(|p| p.enabled)
    }
    pub fn snapshot(&self) -> serde_json::Value {
        let wheel = self.wheel();
        serde_json::json!({"wheel":*wheel,"now":self.now(),"invalid":self.invalid,"warmup":*WARMUP})
    }
    pub fn edit(&self, edit: Edit) -> Result<(), axum::http::StatusCode> {
        use axum::http::StatusCode;
        let _edit = self.edits.lock().unwrap_or_else(|e| e.into_inner());
        if self.invalid {
            return Err(StatusCode::CONFLICT);
        }
        let candidate = self
            .wheel()
            .candidate(edit)
            .ok_or(StatusCode::BAD_REQUEST)?;
        if let Some(path) = &self.path {
            write_json_private(path, &candidate).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        self.wheel().configure(candidate, self.now());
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
            immediate: false,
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
                        immediate: true,
                    },
                );
            }
        }
    }
    list
}
async fn execute<B: AcpBackend>(state: AppState<B>, id: String, revision: String) -> &'static str {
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
pub async fn run<B: AcpBackend>(state: AppState<B>, mut stop: watch::Receiver<bool>) {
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
        tracing::error!("invalid scheduler.json: quota warming and edits disabled");
    }
    let Some(wheel) = Wheel::new(loaded.unwrap_or_else(defaults)) else {
        return;
    };
    let registry = state.telemetry.provider_registry();
    if registry
        .scheduler
        .set(Service {
            start: Instant::now(),
            wheel: Mutex::new(wheel),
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
    let mut reconcile = 0;
    loop {
        if *stop.borrow() {
            break;
        }
        if service.now() >= reconcile {
            let list = specs(&state, &ctx, *WARMUP && !invalid);
            service.wheel().reconcile(list, service.now());
            reconcile = service.now() + 5000;
        }
        let next = {
            let mut wheel = service.wheel();
            let now = service.now();
            for run in wheel.advance(now) {
                let task =
                    workers.spawn(execute(state.clone(), run.id.clone(), run.revision.clone()));
                runs.insert(task.id(), run);
            }
            let tick = wheel.config().tick_ms;
            service.start + Duration::from_millis(((now / tick + 1) * tick).min(reconcile))
        };
        tokio::select! {
            biased;
            _=stop.wait_for(|s|*s)=>break,
            Some(done)=workers.join_next_with_id(),if !workers.is_empty()=>{
                let (id,result)=done.unwrap_or_else(|err|(err.id(),"failed"));
                if let Some(run)=runs.remove(&id){service.wheel().finish(run,result,service.now());}
            }
            _=service.wake.notified()=>{},
            _=tokio::time::sleep_until(next)=>{},
        }
    }
}
