//! Async group callbacks. The scheduler owns admission and policy, the
//! runner owns the futures. Dropping the runner cancels all outstanding work.
#![forbid(unsafe_code)]
use liftgate_scheduler::{Completion, Run, Scheduler};
use std::{collections::HashMap, pin::Pin, sync::Arc};
use tokio::task::{Id, JoinSet};

pub struct Invocation {
    pub id: Arc<str>,
    pub revision: Arc<str>,
}
type Work = Pin<Box<dyn Future<Output = Completion> + Send>>;
type Handler = Arc<dyn Fn(Invocation) -> Work + Send + Sync>;

#[derive(Default)]
pub struct Runner {
    handlers: HashMap<&'static str, Handler>,
    workers: JoinSet<Completion>,
    dispatch: Vec<Run>,
    tokens: HashMap<Id, Run>,
}
impl Runner {
    /// Register an ordinary closure returning an async block for this group.
    pub fn register<F, Fut>(&mut self, group: &'static str, callback: F)
    where
        F: Fn(Invocation) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Completion> + Send + 'static,
    {
        self.handlers
            .insert(group, Arc::new(move |args| Box::pin(callback(args))));
    }
    /// Drive the shared clock and hand admitted work to Tokio.
    pub fn advance_to(&mut self, scheduler: &mut Scheduler, now: u64) {
        let mut runs = std::mem::take(&mut self.dispatch);
        scheduler.advance_into(now, &mut runs);
        for run in runs.drain(..) {
            self.submit(run);
        }
        self.dispatch = runs;
    }
    fn submit(&mut self, run: Run) {
        let callback = self.handlers.get(run.group.as_ref()).cloned();
        let args = Invocation {
            id: run.id.clone(),
            revision: run.revision.clone(),
        };
        let worker = self.workers.spawn(async move {
            match callback {
                Some(callback) => callback(args).await,
                None => "failed".into(),
            }
        });
        self.tokens.insert(worker.id(), run);
    }
    /// Cancel-safe. Panicking callbacks still return their admission token.
    pub async fn next(&mut self) -> Option<(Run, Completion)> {
        let result = self.workers.join_next_with_id().await?;
        let (id, result) = result.unwrap_or_else(|e| (e.id(), "failed".into()));
        self.tokens.remove(&id).map(|run| (run, result))
    }
    pub fn is_empty(&self) -> bool {
        self.workers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liftgate_scheduler::{Config, Policy, Spec};
    use std::collections::BTreeMap;
    #[test]
    fn failed_worker_returns_permit_and_next_callback_runs() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let mut config = Config::new(BTreeMap::from([("g".into(), Policy::every(300, 0))]));
                config.concurrency = 1;
                let mut scheduler = Scheduler::new(config).unwrap();
                scheduler.reconcile(
                    BTreeMap::from([(
                        "a".into(),
                        Spec {
                            group: "g".into(),
                            revision: "v1".into(),
                            initial_secs: Some(0),
                        },
                    )]),
                    0,
                );
                let mut runner = Runner::default();
                runner.register("g", |_| async { panic!("worker panic") });
                runner.advance_to(&mut scheduler, 1000);
                let (run, outcome) = runner.next().await.unwrap();
                assert_eq!(outcome.status, "failed");
                scheduler.finish(run, outcome, 1000);
                runner.register("g", |args| async move {
                    assert_eq!(&*args.id, "a");
                    assert_eq!(&*args.revision, "v1");
                    "ok".into()
                });
                runner.advance_to(&mut scheduler, 301000);
                let (run, outcome) = runner.next().await.unwrap();
                assert_eq!(outcome.status, "ok");
                scheduler.finish(run, outcome, 301000);
                assert!(runner.is_empty());
            });
    }
}
