//! Shared scheduler and background administration jobs.

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::time::{interval, interval_at, Instant, MissedTickBehavior};

use crate::backup::{Busy, CreateFailure, Repository};
use crate::config::ServerConfig;
use crate::db::now;
use crate::storage::{self, Sample};

const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) enum Action {
    Create,
    Verify(String),
    DryRunGc,
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Verify(_) => "verify",
            Self::DryRunGc => "gc_dry_run",
        }
    }

    fn run(self, repository: Repository) -> Result<Value> {
        Ok(match self {
            Self::Create => serde_json::to_value(repository.create()?)?,
            Self::Verify(id) => serde_json::to_value(repository.verify(&id)?)?,
            Self::DryRunGc => serde_json::to_value(repository.gc(true)?)?,
        })
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Operation {
    id: String,
    action: &'static str,
    snapshot_id: Option<String>,
    started_at: i64,
    finished_at: Option<i64>,
    error: Option<String>,
    result: Option<Value>,
}

#[derive(Default)]
struct State {
    sample: Option<Arc<Sample>>,
    refreshing: bool,
    refresh_again: bool,
    current: Option<Operation>,
    last: Option<Operation>,
    last_backup_error: Option<CreateFailure>,
    next_scheduled_at: Option<i64>,
}

pub struct Maintenance {
    config: Arc<ServerConfig>,
    state: Mutex<State>,
}

impl Maintenance {
    pub fn new(config: Arc<ServerConfig>) -> Arc<Self> {
        Arc::new(Self {
            config,
            state: Mutex::new(State::default()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn start(self: &Arc<Self>) {
        let service = self.clone();
        tokio::spawn(async move {
            let mut ticker = interval(REFRESH_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                service.refresh(false);
            }
        });
        if !self.config.backup_enabled {
            return;
        }
        if self.config.backup_destination_dir.is_none() {
            tracing::warn!("backup enabled but no destination_dir configured");
            return;
        }
        let seconds = self.config.backup_interval_minutes * 60;
        self.state().next_scheduled_at = Some(now() + seconds as i64);
        let service = self.clone();
        tokio::spawn(async move {
            let period = Duration::from_secs(seconds);
            let mut ticker = interval_at(Instant::now() + period, period);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                let tick = ticker.tick().await;
                let remaining = (tick + period).saturating_duration_since(Instant::now());
                service.state().next_scheduled_at = Some(now() + remaining.as_secs() as i64);
                if let Err(error) = service.run(Action::Create) {
                    tracing::warn!(%error, "scheduled backup could not start");
                    if !error.is::<Busy>() {
                        service.state().last_backup_error = Some(CreateFailure::new(&error));
                    }
                }
            }
        });
        tracing::info!(
            interval_minutes = self.config.backup_interval_minutes,
            "backup job scheduled"
        );
    }

    // Only one inventory walks the filesystems at a time. Actions completed
    // during a scan can request one trailing refresh to publish fresh results.
    pub(crate) fn refresh(self: &Arc<Self>, after_operation: bool) -> bool {
        {
            let mut state = self.state();
            if state.refreshing {
                state.refresh_again |= after_operation;
                return false;
            }
            state.refreshing = true;
        }
        let service = self.clone();
        tokio::spawn(async move {
            loop {
                let cfg = service.config.clone();
                let sample = tokio::task::spawn_blocking(move || storage::collect(&cfg)).await;
                let mut state = service.state();
                match sample {
                    Ok(sample) => state.sample = Some(Arc::new(sample)),
                    Err(error) => tracing::error!(%error, "storage refresh failed"),
                }
                if !std::mem::take(&mut state.refresh_again) {
                    state.refreshing = false;
                    break;
                }
            }
        });
        true
    }

    pub(crate) fn run(self: &Arc<Self>, action: Action) -> Result<Operation> {
        let repo = Repository::from_config(&self.config)?;
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            action: action.name(),
            snapshot_id: match &action {
                Action::Verify(id) => Some(id.clone()),
                _ => None,
            },
            started_at: now(),
            finished_at: None,
            error: None,
            result: None,
        };
        {
            let mut state = self.state();
            if state.current.is_some() {
                return Err(Busy.into());
            }
            state.current = Some(operation.clone());
        }
        let service = self.clone();
        let mut completed = operation.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || action.run(repo)).await;
            completed.finished_at = Some(now());
            match result {
                Ok(Ok(value)) => completed.result = Some(value),
                Ok(Err(error)) => completed.error = Some(format!("{error:#}")),
                Err(error) => {
                    tracing::error!(%error, "maintenance worker failed");
                    completed.error = Some(format!("maintenance worker failed: {error}"));
                }
            }
            {
                let mut state = service.state();
                if completed.action == "create" {
                    state.last_backup_error =
                        completed.error.as_ref().map(|message| CreateFailure {
                            at: completed.finished_at.unwrap_or_else(now),
                            message: message.clone(),
                        });
                }
                state.last = Some(completed);
                state.current = None;
            }
            service.refresh(true);
        });
        Ok(operation)
    }

    fn sample(self: &Arc<Self>) -> (bool, Option<Arc<Sample>>) {
        let state = self.state();
        let sample = state.sample.clone();
        let refreshing = state.refreshing;
        drop(state);
        if sample.is_none() && !refreshing {
            self.refresh(false);
            return (true, None);
        }
        (refreshing, sample)
    }

    pub(crate) fn storage(self: &Arc<Self>, vaults: bool) -> Value {
        let (refreshing, sample) = self.sample();
        let Some(sample) = sample else {
            return json!({"refreshing": refreshing, "data": null});
        };
        match &sample.overview {
            Ok(overview) if vaults => json!({
                "refreshing": refreshing, "refreshed_at": overview.refreshed_at(), "data": sample.vaults,
            }),
            Ok(overview) => json!({"refreshing": refreshing, "data": overview}),
            Err(error) => {
                json!({"refreshing": refreshing, "data": null, "error": format!("{error:#}")})
            }
        }
    }

    pub(crate) fn backups(self: &Arc<Self>) -> Value {
        let (refreshing, sample) = self.sample();
        let state = self.state();
        let inventory = sample.as_ref().map(|s| &s.backups);
        let snapshots = inventory
            .map(|i| i.snapshots.as_slice())
            .unwrap_or_default();
        let mut latest = snapshots
            .iter()
            .filter_map(|row| row.snapshot.as_ref())
            .max_by_key(|snapshot| (snapshot.completed_at, &snapshot.id))
            .map(|s| json!(s));
        if let Some(operation) = &state.last {
            if operation.action == "create" && operation.result.is_some() {
                let completed = operation
                    .result
                    .as_ref()
                    .and_then(|r| r["completed_at"].as_i64());
                let listed = latest.as_ref().and_then(|r| r["completed_at"].as_i64());
                if completed >= listed {
                    latest.clone_from(&operation.result);
                }
            }
        }
        let last_backup_error = [
            state.last_backup_error.as_ref(),
            inventory.and_then(|i| i.last_create_error.as_ref()),
        ]
        .into_iter()
        .flatten()
        .max_by_key(|error| error.at)
        .filter(|error| {
            latest
                .as_ref()
                .and_then(|s| s["completed_at"].as_i64())
                .is_none_or(|at| at <= error.at)
        });
        let unhealthy = last_backup_error.is_some()
            || inventory.is_some_and(|i| i.error.is_some())
            || snapshots.iter().any(|s| {
                s.error.is_some() || s.verification.as_ref().is_some_and(|v| v.error.is_some())
            });
        let configured = self.config.backup_destination_dir.is_some();
        let health = if !configured {
            "unconfigured"
        } else if unhealthy {
            "attention"
        } else if latest.is_some() {
            "available"
        } else if snapshots
            .iter()
            .any(|s| s.verification.as_ref().is_some_and(|v| v.error.is_none()))
        {
            "legacy_verified"
        } else {
            "awaiting_backup"
        };
        json!({
            "enabled": self.config.backup_enabled,
            "destination": self.config.backup_destination_dir,
            "health": health,
            "next_scheduled_at": state.next_scheduled_at,
            "retention_limit": self.config.retain_snapshots,
            "retained_snapshots": snapshots.iter().filter(|s| s.snapshot.is_some()).count(),
            "last_success": latest,
            "last_backup_error": last_backup_error.map(|failure| failure.message.as_str()),
            "refreshing": refreshing,
            "inventory": inventory,
            "operation": state.current,
            "last_operation": state.last,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::tests::Fixture;

    async fn wait_for_cache(service: &Arc<Maintenance>) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let data = service.storage(false);
                if data["refreshing"] == false {
                    return data;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn serves_cached_storage_and_coalesces_refreshes() {
        let fixture = Fixture::new(2);
        let service = Maintenance::new(Arc::new(fixture.cfg.clone()));
        assert!(service.refresh(false));
        assert!(!service.refresh(false));
        let first = wait_for_cache(&service).await;
        assert_eq!(first["data"]["file_count"], 0);
        fixture.revision("v", "new.cad", &[b"chunk"], false);
        assert_eq!(service.storage(false), first);
        assert!(service.refresh(false));
        let updated = wait_for_cache(&service).await;
        assert_eq!(updated["data"]["file_count"], 1);
        assert_eq!(updated["data"]["physical_chunk_bytes"], 5);
    }
}
