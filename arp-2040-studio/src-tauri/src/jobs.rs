//! Background jobs with step-by-step progress, a bounded log and a result, polled by the UI.
//!
//! Hardware jobs (firmware, validation) are exclusive: only one may run at a time because they
//! take over the board's USB port. Every finished job is also written to the Studio data folder
//! (`logs/`) so its log and result survive a restart.

use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

const MAX_LOG_LINES: usize = 4000;
const MAX_HISTORY: usize = 40;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobStep {
    pub name: String,
    /// pending | running | ok | failed | skipped
    pub state: String,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobSnapshot {
    pub id: u64,
    pub kind: String,
    pub title: String,
    /// running | waiting | succeeded | failed | cancelled
    pub state: String,
    pub steps: Vec<JobStep>,
    pub percent: Option<f32>,
    pub log: Vec<String>,
    pub result: Option<Value>,
    pub error: Option<String>,
    /// A question the job is waiting on (for example "Confirm pairing code 123456").
    pub prompt: Option<JobPrompt>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub log_file: Option<String>,
    /// False while the job is in a step that must not be interrupted (writing flash).
    pub cancellable: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobPrompt {
    pub title: String,
    pub body: String,
    pub confirm_label: String,
}

pub struct JobHandle {
    snapshot: Mutex<JobSnapshot>,
    cancelled: AtomicBool,
    answer: Mutex<Option<bool>>,
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

impl JobHandle {
    fn new(id: u64, kind: &str, title: &str, steps: &[&str]) -> Self {
        Self {
            snapshot: Mutex::new(JobSnapshot {
                id,
                kind: kind.to_owned(),
                title: title.to_owned(),
                state: "running".to_owned(),
                steps: steps
                    .iter()
                    .map(|name| JobStep {
                        name: (*name).to_owned(),
                        state: "pending".to_owned(),
                        detail: String::new(),
                    })
                    .collect(),
                percent: None,
                log: Vec::new(),
                result: None,
                error: None,
                prompt: None,
                started_at_ms: now_ms(),
                finished_at_ms: None,
                log_file: None,
                cancellable: true,
            }),
            cancelled: AtomicBool::new(false),
            answer: Mutex::new(None),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut JobSnapshot) -> R) -> R {
        let mut guard = self
            .snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut guard)
    }

    pub fn snapshot(&self) -> JobSnapshot {
        self.with(|snap| snap.clone())
    }

    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.with(|snap| {
            for part in line.lines() {
                if snap.log.len() >= MAX_LOG_LINES {
                    snap.log.remove(0);
                }
                snap.log.push(part.to_owned());
            }
        });
    }

    /// Starts the named step (adding it if it was not planned) and marks it running.
    pub fn step(&self, name: &str) {
        self.with(|snap| {
            if let Some(step) = snap.steps.iter_mut().find(|step| step.name == name) {
                step.state = "running".to_owned();
            } else {
                snap.steps.push(JobStep {
                    name: name.to_owned(),
                    state: "running".to_owned(),
                    detail: String::new(),
                });
            }
            snap.percent = None;
        });
        self.log(format!("▶ {name}"));
    }

    pub fn step_done(&self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        self.with(|snap| {
            if let Some(step) = snap.steps.iter_mut().find(|step| step.name == name) {
                step.state = if ok { "ok" } else { "failed" }.to_owned();
                step.detail = detail.clone();
            }
        });
        self.log(format!(
            "{} {name}{}",
            if ok { "✔" } else { "✖" },
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        ));
    }

    pub fn step_skip(&self, name: &str, detail: impl Into<String>) {
        let detail = detail.into();
        self.with(|snap| {
            if let Some(step) = snap.steps.iter_mut().find(|step| step.name == name) {
                step.state = "skipped".to_owned();
                step.detail = detail.clone();
            }
        });
    }

    pub fn set_percent(&self, percent: Option<f32>) {
        self.with(|snap| snap.percent = percent.map(|value| value.clamp(0.0, 100.0)));
    }

    pub fn set_cancellable(&self, cancellable: bool) {
        self.with(|snap| snap.cancellable = cancellable);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn check_cancelled(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err("Cancelled.".to_owned())
        } else {
            Ok(())
        }
    }

    /// Shows a prompt in Studio and blocks until the user answers, the job is cancelled, or the
    /// timeout passes. Returns true only for an explicit confirmation.
    #[allow(dead_code)] // reserved for steps that need an in-app decision
    pub fn ask(&self, prompt: JobPrompt, timeout: Duration) -> bool {
        *self.answer.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.with(|snap| {
            snap.prompt = Some(prompt);
            snap.state = "waiting".to_owned();
        });
        let deadline = std::time::Instant::now() + timeout;
        let answer = loop {
            if let Some(answer) = *self.answer.lock().unwrap_or_else(|p| p.into_inner()) {
                break answer;
            }
            if self.is_cancelled() || std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        self.with(|snap| {
            snap.prompt = None;
            snap.state = "running".to_owned();
        });
        answer
    }

    fn finish(&self, outcome: Result<Value, String>) {
        let cancelled = self.is_cancelled();
        self.with(|snap| {
            snap.finished_at_ms = Some(now_ms());
            snap.percent = None;
            snap.prompt = None;
            for step in snap.steps.iter_mut().filter(|step| step.state == "running") {
                step.state = "failed".to_owned();
            }
            match outcome {
                Ok(value) => {
                    snap.state = "succeeded".to_owned();
                    snap.result = Some(value);
                }
                Err(error) => {
                    snap.state = if cancelled { "cancelled" } else { "failed" }.to_owned();
                    snap.error = Some(error);
                }
            }
        });
    }
}

#[derive(Default)]
pub struct Jobs {
    next_id: AtomicU64,
    jobs: Mutex<VecDeque<Arc<JobHandle>>>,
    hardware_busy: Mutex<Option<u64>>,
}

impl Jobs {
    pub fn get(&self, id: u64) -> Option<Arc<JobHandle>> {
        self.jobs
            .lock()
            .ok()?
            .iter()
            .find(|job| job.snapshot().id == id)
            .cloned()
    }

    pub fn hardware_job(&self) -> Option<u64> {
        *self.hardware_busy.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn logs_dir(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Starts `work` on a background thread. Exclusive (hardware) jobs refuse to start while
/// another hardware job runs.
pub fn start<F>(
    app: &AppHandle,
    kind: &str,
    title: &str,
    steps: &[&str],
    exclusive: bool,
    work: F,
) -> Result<u64, String>
where
    F: FnOnce(&AppHandle, &JobHandle) -> Result<Value, String> + Send + 'static,
{
    let jobs = app.state::<Jobs>();
    let id = jobs.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    if exclusive {
        let mut busy = jobs
            .hardware_busy
            .lock()
            .map_err(|_| "Job state is unavailable.".to_owned())?;
        if let Some(running) = *busy {
            return Err(format!(
                "Another board operation (job {running}) is still running. Wait for it to finish."
            ));
        }
        *busy = Some(id);
    }
    let handle = Arc::new(JobHandle::new(id, kind, title, steps));
    {
        let mut list = jobs
            .jobs
            .lock()
            .map_err(|_| "Job state is unavailable.".to_owned())?;
        list.push_back(handle.clone());
        while list.len() > MAX_HISTORY {
            list.pop_front();
        }
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app, &handle)))
                .unwrap_or_else(|_| {
                    Err("The job stopped unexpectedly (internal error).".to_owned())
                });
        handle.finish(outcome);
        if let Some(dir) = logs_dir(&app) {
            let snap = handle.snapshot();
            let path = dir.join(format!(
                "{}-{}-{}.json",
                snap.started_at_ms, snap.kind, snap.id
            ));
            if let Ok(text) = serde_json::to_string_pretty(&snap) {
                if std::fs::write(&path, text).is_ok() {
                    handle.with(|s| s.log_file = Some(path.display().to_string()));
                }
            }
        }
        if exclusive {
            let jobs = app.state::<Jobs>();
            let mut busy = jobs.hardware_busy.lock().unwrap_or_else(|p| p.into_inner());
            if *busy == Some(id) {
                *busy = None;
            }
        }
    });
    Ok(id)
}

#[tauri::command]
pub fn job_get(jobs: State<'_, Jobs>, id: u64) -> Result<JobSnapshot, String> {
    jobs.get(id)
        .map(|job| job.snapshot())
        .ok_or_else(|| format!("Job {id} is unknown."))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSummary {
    id: u64,
    kind: String,
    title: String,
    state: String,
    started_at_ms: u64,
    finished_at_ms: Option<u64>,
}

#[tauri::command]
pub fn job_list(jobs: State<'_, Jobs>) -> Vec<JobSummary> {
    let list = jobs.jobs.lock().map(|l| l.clone()).unwrap_or_default();
    list.iter()
        .rev()
        .map(|job| {
            let snap = job.snapshot();
            JobSummary {
                id: snap.id,
                kind: snap.kind,
                title: snap.title,
                state: snap.state,
                started_at_ms: snap.started_at_ms,
                finished_at_ms: snap.finished_at_ms,
            }
        })
        .collect()
}

#[tauri::command]
pub fn job_cancel(jobs: State<'_, Jobs>, id: u64) -> Result<(), String> {
    let job = jobs
        .get(id)
        .ok_or_else(|| format!("Job {id} is unknown."))?;
    if !job.snapshot().cancellable {
        return Err("This step cannot be interrupted safely (the board's flash is being written). It finishes in a few seconds.".to_owned());
    }
    job.cancelled.store(true, Ordering::Relaxed);
    job.log("Cancellation requested; the job stops at the next safe point.");
    Ok(())
}

#[tauri::command]
pub fn job_answer(jobs: State<'_, Jobs>, id: u64, confirm: bool) -> Result<(), String> {
    let job = jobs
        .get(id)
        .ok_or_else(|| format!("Job {id} is unknown."))?;
    if job.snapshot().prompt.is_none() {
        return Err("This job is not waiting for an answer.".to_owned());
    }
    *job.answer
        .lock()
        .map_err(|_| "Job state is unavailable.".to_owned())? = Some(confirm);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_logs_and_outcome_are_tracked() {
        let job = JobHandle::new(1, "test", "Test", &["one", "two"]);
        job.step("one");
        job.step_done("one", true, "done");
        job.step("extra");
        job.set_percent(Some(140.0));
        assert_eq!(job.snapshot().percent, Some(100.0));
        job.finish(Err("boom".into()));
        let snap = job.snapshot();
        assert_eq!(snap.state, "failed");
        assert_eq!(snap.steps[0].state, "ok");
        assert_eq!(snap.steps[1].state, "pending");
        assert_eq!(snap.steps[2].state, "failed");
        assert!(snap.log.iter().any(|line| line.contains("one: done")));
    }

    #[test]
    fn log_is_bounded() {
        let job = JobHandle::new(1, "test", "Test", &[]);
        for index in 0..(MAX_LOG_LINES + 10) {
            job.log(format!("line {index}"));
        }
        let snap = job.snapshot();
        assert_eq!(snap.log.len(), MAX_LOG_LINES);
        assert_eq!(snap.log[0], "line 10");
    }

    #[test]
    fn prompt_answers_and_times_out() {
        let job = Arc::new(JobHandle::new(1, "test", "Test", &[]));
        let prompt = JobPrompt {
            title: "t".into(),
            body: "b".into(),
            confirm_label: "Yes".into(),
        };
        assert!(!job.ask(prompt.clone(), Duration::from_millis(60)));
        let answerer = job.clone();
        let thread = std::thread::spawn(move || {
            while answerer.snapshot().prompt.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            *answerer.answer.lock().unwrap() = Some(true);
        });
        assert!(job.ask(prompt, Duration::from_secs(5)));
        thread.join().unwrap();
        assert!(job.snapshot().prompt.is_none());
    }
}
