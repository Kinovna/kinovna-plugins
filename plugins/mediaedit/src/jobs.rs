//! Background jobs (file edit, track extraction, tool installation): progress, result
//! and cancellation. The UI polls them (`jobs`) while any is running.

use std::ffi::OsString;
use std::future::Future;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::tools::Tool;

/// How many finished jobs the plugin remembers.
const KEEP: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: u64,
    /// `apply`, `extract`, `install`
    pub kind: &'static str,
    /// File (empty for an installation).
    pub root_id: Option<Uuid>,
    pub path: String,
    pub state: JobState,
    /// 0-1, `None` = unknown.
    pub progress: Option<f64>,
    /// Step or result (`download`, `103.0`...).
    pub message: Option<String>,
    pub error: Option<String>,
}

/// Job cancellation: a flag for loops and waking up the waiting process.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    notify: Notify,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
pub struct Jobs {
    list: Mutex<Vec<(Job, Arc<Cancel>)>>,
    next: AtomicU64,
}

/// Handle to a running job for progress reporting.
#[derive(Clone)]
pub struct Handle {
    jobs: Arc<Jobs>,
    pub id: u64,
    pub cancel: Arc<Cancel>,
}

impl Handle {
    pub fn progress(&self, progress: f64, message: Option<&str>) {
        self.jobs.update(self.id, |j| {
            j.progress = Some(progress.clamp(0.0, 1.0));
            if let Some(m) = message {
                j.message = Some(m.to_owned());
            }
        });
    }
}

impl Jobs {
    /// Starts a job in the background; `work` returns a result message or an error.
    pub fn start<F, Fut>(
        self: &Arc<Self>,
        kind: &'static str,
        root_id: Option<Uuid>,
        path: String,
        work: F,
    ) -> u64
    where
        F: FnOnce(Handle) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<String>, String>> + Send + 'static,
    {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let cancel = Arc::new(Cancel::default());
        {
            let mut list = self.list.lock().expect("jobs");
            list.push((
                Job {
                    id,
                    kind,
                    root_id,
                    path,
                    state: JobState::Running,
                    progress: None,
                    message: None,
                    error: None,
                },
                Arc::clone(&cancel),
            ));
            while list.len() > KEEP {
                let Some(i) = list.iter().position(|(j, _)| j.state != JobState::Running) else {
                    break;
                };
                list.remove(i);
            }
        }
        let handle = Handle {
            jobs: Arc::clone(self),
            id,
            cancel,
        };
        let jobs = Arc::clone(self);
        tokio::spawn(async move {
            let cancel = Arc::clone(&handle.cancel);
            let result = work(handle).await;
            jobs.update(id, |j| match result {
                Ok(message) => {
                    j.state = JobState::Done;
                    j.progress = Some(1.0);
                    if message.is_some() {
                        j.message = message;
                    }
                }
                Err(_) if cancel.is_cancelled() => j.state = JobState::Cancelled,
                Err(e) => {
                    j.state = JobState::Failed;
                    j.error = Some(e);
                }
            });
        });
        id
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        if let Some((job, _)) = self
            .list
            .lock()
            .expect("jobs")
            .iter_mut()
            .find(|(j, _)| j.id == id)
        {
            f(job);
        }
    }

    pub fn list(&self) -> Vec<Job> {
        self.list
            .lock()
            .expect("jobs")
            .iter()
            .map(|(j, _)| j.clone())
            .collect()
    }

    pub fn cancel(&self, id: u64) -> bool {
        let list = self.list.lock().expect("jobs");
        match list
            .iter()
            .find(|(j, _)| j.id == id && j.state == JobState::Running)
        {
            Some((_, c)) => {
                c.cancel();
                true
            }
            None => false,
        }
    }

    /// Is a job running on the file (a concurrent edit of the same file is not started)?
    pub fn busy(&self, root_id: Uuid, path: &str) -> bool {
        self.list.lock().expect("jobs").iter().any(|(j, _)| {
            j.state == JobState::Running && j.root_id == Some(root_id) && j.path == path
        })
    }
}

/// Runs an MKVToolNix tool in `--gui-mode` (lines `#GUI#progress 42%`), reports progress
/// and kills the process on cancellation. Codes 0 and 1 (warning) are success.
pub async fn run_tool(tool: &Tool, args: Vec<OsString>, job: &Handle) -> Result<(), String> {
    let mut child = tool
        .command()
        .arg("--gui-mode")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start MKVToolNix: {e}"))?;
    let stdout = child.stdout.take().ok_or("no output")?;
    let stderr = child.stderr.take().ok_or("no output")?;
    let mut lines = BufReader::new(stdout).lines();
    let errors_task = tokio::spawn(async move {
        let mut out = Vec::new();
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            out.push(line);
        }
        out
    });
    let mut errors: Vec<String> = Vec::new();
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if let Some(p) = line.strip_prefix("#GUI#progress ") {
                        if let Ok(pct) = p.trim().trim_end_matches('%').parse::<f64>() {
                            job.progress(pct / 100.0, None);
                        }
                    } else if let Some(e) = line.strip_prefix("#GUI#error ") {
                        errors.push(e.to_owned());
                    }
                }
                _ => break,
            },
            () = job.cancel.notify.notified() => {
                let _ = child.kill().await;
                return Err("cancelled".into());
            }
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = errors_task.await.unwrap_or_default();
    if matches!(status.code(), Some(0 | 1)) {
        return Ok(());
    }
    errors.extend(stderr);
    Err(if errors.is_empty() {
        format!("MKVToolNix failed ({status})")
    } else {
        errors.join("; ")
    })
}
