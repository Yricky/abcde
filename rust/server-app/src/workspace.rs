//! JSON task bridge. Core objects never leave the dedicated owner thread.
mod operations;
#[cfg(test)]
mod tests;
use crate::host::file::FileSource;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::JoinHandle,
};

const QUEUE_CAPACITY: usize = 16;
const FINISHED_TASKS: usize = 128;
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceError {
    pub code: String,
    pub message: String,
}
impl WorkspaceError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }
}
impl std::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for WorkspaceError {}
impl From<anyhow::Error> for WorkspaceError {
    fn from(error: anyhow::Error) -> Self {
        let message = format!("{error:#}");
        let code = if message.contains("source_changed") {
            "source_changed"
        } else if message.contains("unsupported") {
            "unsupported"
        } else {
            "invalid_input"
        };
        Self::new(code, message)
    }
}
impl From<abcde::source::ReadError> for WorkspaceError {
    fn from(error: abcde::source::ReadError) -> Self {
        anyhow::Error::new(error).into()
    }
}
impl From<abcde::hap::HapError> for WorkspaceError {
    fn from(error: abcde::hap::HapError) -> Self {
        if let abcde::hap::HapError::MissingEntry(index) = error {
            return Self::new("not_found", format!("HAP entry {index} does not exist"));
        }
        anyhow::Error::new(error).into()
    }
}
type Result<T> = std::result::Result<T, WorkspaceError>;
#[derive(Clone)]
struct Guard {
    source: FileSource,
    active: Arc<AtomicBool>,
}
impl Guard {
    fn validate(&self) -> Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(WorkspaceError::new(
                "not_found",
                "session is closed; reopen the file",
            ));
        }
        self.source.validate()?;
        Ok(())
    }
}
struct Task {
    id: String,
    session: Option<String>,
    status: &'static str,
    cancelled: Arc<AtomicBool>,
    result: Option<Value>,
    error: Option<WorkspaceError>,
    progress: Option<Value>,
    guards: Vec<Guard>,
}
impl Task {
    fn terminal(&self) -> bool {
        matches!(self.status, "complete" | "failed" | "cancelled")
    }
    fn json(&self) -> Value {
        let mut value = json!({"id":self.id,"status":self.status});
        if let Some(result) = &self.result {
            value["result"] = result.clone();
        }
        if let Some(error) = &self.error {
            value["error"] = json!(error);
        }
        if let Some(progress) = &self.progress {
            value["progress"] = progress.clone();
        }
        value
    }
}
#[derive(Default)]
struct Registry {
    tasks: HashMap<String, Task>,
    finished: VecDeque<String>,
}
impl Registry {
    fn retain_finished(&mut self, id: &str) {
        if !self.finished.iter().any(|old| old == id) {
            self.finished.push_back(id.into());
        }
        while self.finished.len() > FINISHED_TASKS {
            if let Some(old) = self.finished.pop_front() {
                self.tasks.remove(&old);
            }
        }
    }
}
#[derive(Default)]
struct Shared {
    registry: Mutex<Registry>,
    stop: AtomicBool,
    next: AtomicU64,
}
struct Inner {
    sender: SyncSender<Option<Job>>,
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl Inner {
    fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Ok(mut registry) = self.shared.registry.lock() {
            for task in registry.tasks.values_mut().filter(|t| !t.terminal()) {
                task.cancelled.store(true, Ordering::Release);
                task.status = "cancelled";
                task.result = None;
            }
        }
        let _ = self.sender.try_send(None);
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.stop();
        if let Ok(worker) = self.worker.get_mut()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}
#[derive(Clone)]
pub struct Workspace(Arc<Inner>);
struct Job {
    id: String,
    request: Value,
    cancelled: Arc<AtomicBool>,
}
struct Context {
    id: String,
    shared: Arc<Shared>,
    cancelled: Arc<AtomicBool>,
}
impl Context {
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) || self.shared.stop.load(Ordering::Acquire) {
            Err(WorkspaceError::new("cancelled", "task cancelled"))
        } else {
            Ok(())
        }
    }
    fn progress(&self, scanned: usize, total: usize) {
        if let Ok(mut registry) = self.shared.registry.lock()
            && let Some(task) = registry.tasks.get_mut(&self.id)
            && !task.terminal()
        {
            task.progress = Some(json!({"scanned":scanned,"total":total}));
        }
    }
    fn guard(&self, guard: Guard) {
        if let Ok(mut registry) = self.shared.registry.lock()
            && let Some(task) = registry.tasks.get_mut(&self.id)
        {
            task.guards.push(guard);
        }
    }
}
impl Workspace {
    pub fn start() -> anyhow::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Option<Job>>(QUEUE_CAPACITY);
        let shared = Arc::new(Shared::default());
        let worker_shared = shared.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("abcdecoder-workspace".into())
            .spawn(move || {
                let mut state = match operations::State::new() {
                    Ok(state) => {
                        let _ = ready_tx.send(Ok(()));
                        state
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                        return;
                    }
                };
                while !worker_shared.stop.load(Ordering::Acquire) {
                    let Ok(Some(job)) = receiver.recv() else {
                        break;
                    };
                    let ctx = Context {
                        id: job.id.clone(),
                        shared: worker_shared.clone(),
                        cancelled: job.cancelled,
                    };
                    if ctx.check().is_err() {
                        if let Ok(mut registry) = worker_shared.registry.lock() {
                            registry.retain_finished(&job.id);
                        }
                        continue;
                    }
                    if let Ok(mut registry) = worker_shared.registry.lock()
                        && let Some(task) = registry.tasks.get_mut(&job.id)
                        && !task.terminal()
                    {
                        task.status = "running";
                    }
                    // Contain parser panics at the host boundary; no partial result is published.
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        state.execute(&job.request, &ctx)
                    }))
                    .unwrap_or_else(|_| {
                        Err(WorkspaceError::new("internal", "parser worker panicked"))
                    });
                    if let Ok(mut registry) = worker_shared.registry.lock() {
                        if let Some(task) = registry.tasks.get_mut(&job.id) {
                            if ctx.check().is_err() || task.status == "cancelled" {
                                state.discard_cancelled(&job.request, &outcome);
                                task.status = "cancelled";
                                task.result = None;
                                task.guards.clear();
                            } else {
                                let valid = task.guards.iter().try_for_each(Guard::validate);
                                match valid.and(outcome) {
                                    Ok(result) => {
                                        task.status = "complete";
                                        task.result = Some(result);
                                    }
                                    Err(error) => {
                                        task.status = "failed";
                                        task.error = Some(error);
                                        task.guards.clear();
                                    }
                                }
                            }
                        } else {
                            state.discard_cancelled(&job.request, &outcome);
                        }
                        registry.retain_finished(&job.id);
                    }
                }
                // Session drop cleans entry temporaries on this owner thread.
            })?;
        ready_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("worker failed to initialize"))?
            .map_err(anyhow::Error::msg)?;
        Ok(Self(Arc::new(Inner {
            sender,
            shared,
            worker: Mutex::new(Some(worker)),
        })))
    }
    pub fn submit(&self, request: Value) -> Result<String> {
        if self.0.shared.stop.load(Ordering::Acquire) {
            return Err(WorkspaceError::new("unavailable", "workspace stopped"));
        }
        let operation = operations::text(&request, "operation")?;
        if !operations::OPERATIONS.contains(&operation) {
            return Err(WorkspaceError::invalid("unknown operation"));
        }
        if !["open", "sessions"].contains(&operation) {
            operations::text(&request, "session")?;
        }
        let id = format!(
            "t{}",
            self.0.shared.next.fetch_add(1, Ordering::Relaxed) + 1
        );
        let cancelled = Arc::new(AtomicBool::new(false));
        let session = request
            .get("session")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let close = operation == "close";
        let mut registry = self
            .0
            .shared
            .registry
            .lock()
            .map_err(|_| WorkspaceError::new("internal", "task registry unavailable"))?;
        registry.tasks.insert(
            id.clone(),
            Task {
                id: id.clone(),
                session: session.clone(),
                status: "queued",
                cancelled: cancelled.clone(),
                result: None,
                error: None,
                progress: None,
                guards: Vec::new(),
            },
        );
        if self
            .0
            .sender
            .try_send(Some(Job {
                id: id.clone(),
                request,
                cancelled,
            }))
            .is_err()
        {
            registry.tasks.remove(&id);
            return Err(WorkspaceError::new(
                "busy",
                "workspace queue is full; retry shortly",
            ));
        }
        if close {
            for task in registry
                .tasks
                .values_mut()
                .filter(|t| t.id != id && t.session == session && !t.terminal())
            {
                task.cancelled.store(true, Ordering::Release);
                task.status = "cancelled";
                task.result = None;
            }
        }
        Ok(id)
    }
    pub fn task(&self, id: &str) -> Result<Value> {
        let mut registry = self
            .0
            .shared
            .registry
            .lock()
            .map_err(|_| WorkspaceError::new("internal", "task registry unavailable"))?;
        let task = registry
            .tasks
            .get_mut(id)
            .ok_or_else(|| WorkspaceError::new("not_found", "task expired or does not exist"))?;
        if task.status == "complete"
            && let Err(error) = task.guards.iter().try_for_each(Guard::validate)
        {
            task.result = None;
            task.status = "failed";
            task.error = Some(error);
            task.guards.clear();
        }
        Ok(task.json())
    }
    pub fn cancel(&self, id: &str) -> bool {
        let Ok(mut registry) = self.0.shared.registry.lock() else {
            return false;
        };
        let Some(task) = registry.tasks.get_mut(id) else {
            return false;
        };
        if task.terminal() {
            return false;
        }
        task.cancelled.store(true, Ordering::Release);
        task.status = "cancelled";
        task.result = None;
        registry.retain_finished(id);
        true
    }
    /// Release a delivered terminal result (used by the internal image route).
    pub fn forget(&self, id: &str) -> bool {
        let Ok(mut registry) = self.0.shared.registry.lock() else {
            return false;
        };
        if !registry.tasks.get(id).is_some_and(Task::terminal) {
            return false;
        }
        registry.tasks.remove(id);
        registry.finished.retain(|old| old != id);
        true
    }
    pub fn shutdown(&self) {
        self.0.stop();
        if let Ok(mut worker) = self.0.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}
