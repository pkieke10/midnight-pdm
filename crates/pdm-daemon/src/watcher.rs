//! Filesystem watcher with per-path debounce and ignore filtering.

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use pdm_core::ignore::IgnoreMatcher;
use pdm_core::path::RelPath;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum VaultEvent {
    Changed(RelPath),
    Deleted(RelPath),
}

struct Pending {
    last: Instant,
    deleted: bool,
}

/// Spawn the watcher thread. Returns a receiver of debounced vault events.
pub fn spawn(
    vault_root: PathBuf,
    ignore: Arc<IgnoreMatcher>,
    debounce: Duration,
) -> std::io::Result<Receiver<VaultEvent>> {
    let (tx, rx) = channel::<VaultEvent>();
    let (raw_tx, raw_rx) = channel::<(PathBuf, bool)>();

    // notify watcher on its own thread
    let root_for_events = vault_root.clone();
    let root_for_watch = vault_root.clone();
    std::thread::spawn(move || {
        let mut watcher = match RecommendedWatcher::new(
            move |res: notify::Result<Event>| {
                if let Ok(ev) = res {
                    handle_notify_event(&ev, &root_for_events, &raw_tx);
                }
            },
            notify::Config::default(),
        ) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!("failed to create watcher: {e}");
                return;
            }
        };
        if let Err(e) = watcher.watch(&root_for_watch, RecursiveMode::Recursive) {
            tracing::error!("failed to watch {}: {e}", root_for_watch.display());
            return;
        }
        tracing::info!(path = %root_for_watch.display(), "watching vault");
        // keep watcher alive for the process lifetime
        loop {
            std::thread::park();
        }
    });

    // debounce thread
    let tx2 = tx.clone();
    let ignore2 = ignore.clone();
    let vault2 = vault_root.clone();
    std::thread::spawn(move || {
        let mut pending: HashMap<String, Pending> = HashMap::new();
        loop {
            // compute sleep until next deadline
            let now = Instant::now();
            let next_deadline = pending
                .values()
                .map(|p| p.last + debounce)
                .min();
            let wait = match next_deadline {
                Some(d) if d > now => d - now,
                Some(_) => Duration::from_millis(0),
                None => Duration::from_secs(3600),
            };
            match raw_rx.recv_timeout(wait.min(Duration::from_secs(3600))) {
                Ok((path, deleted)) => {
                    if let Some(rel) = RelPath::from_fs_path(&vault2, &path) {
                        if ignore2.is_ignored(rel.as_str()) {
                            continue;
                        }
                        let key = rel.as_str().to_string();
                        let entry = pending.entry(key).or_insert(Pending {
                            last: now,
                            deleted,
                        });
                        entry.last = Instant::now();
                        // delete wins over modify within the debounce window
                        entry.deleted = entry.deleted || deleted;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // flush due entries
            let now = Instant::now();
            let due: Vec<(String, bool)> = pending
                .iter()
                .filter(|(_, p)| now.duration_since(p.last) >= debounce)
                .map(|(k, p)| (k.clone(), p.deleted))
                .collect();
            for (key, deleted) in due {
                pending.remove(&key);
                if let Ok(rel) = RelPath::new(&key) {
                    let ev = if deleted {
                        VaultEvent::Deleted(rel)
                    } else {
                        VaultEvent::Changed(rel)
                    };
                    if tx2.send(ev).is_err() {
                        return;
                    }
                }
            }
        }
    });

    Ok(rx)
}

fn handle_notify_event(ev: &Event, _root: &Path, tx: &std::sync::mpsc::Sender<(PathBuf, bool)>) {
    use notify::event::RemoveKind;
    let _ = RemoveKind::Any; // keep import used across notify versions
    for p in &ev.paths {
        let deleted = match ev.kind {
            EventKind::Remove(_) => true,
            _ => !p.exists(),
        };
        let _ = tx.send((p.clone(), deleted));
    }
}
