//! Exports and uploads in progress. Each kind runs one at a time, in order, and can be cancelled.

use crate::media::CANCELLED;
use crate::Notify;
use serde::Serialize;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Export,
    Upload,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Waiting,
    Running,
    Done,
    Failed,
    Cancelled,
}

/// What came out of a job.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub path: Option<PathBuf>,
    pub url: Option<String>,
    /// Shown below the title, for example the finished size.
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u32,
    pub kind: Kind,
    /// The preset or the destination.
    pub action: String,
    pub title: String,
    pub state: State,
    pub step: String,
    pub progress: f64,
    pub outcome: Outcome,
    pub error: String,
}

/// May run more than once, because a failed job can be tried again.
type Work = Arc<dyn Fn(&Ticket) -> Result<Outcome, String> + Send + Sync>;

struct Entry {
    job: Job,
    cancel: Arc<AtomicBool>,
    work: Work,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<u32>,
    busy: bool,
}

struct Inner {
    list: Mutex<Vec<Entry>>,
    queues: [Mutex<Queue>; 2],
    notify: Notify,
    finished: Box<dyn Fn(&Job) + Send + Sync>,
}

#[derive(Clone)]
pub struct Jobs(Arc<Inner>);

/// Lets running work report progress and notice a cancellation.
pub struct Ticket {
    jobs: Jobs,
    id: u32,
    pub cancel: Arc<AtomicBool>,
    last: Mutex<Instant>,
}

impl Ticket {
    #[cfg(test)]
    pub fn for_test() -> Ticket {
        Ticket { jobs: Jobs::new(Arc::new(|_, _| {}), |_| {}), id: 0, cancel: Arc::default(), last: Mutex::new(Instant::now()) }
    }

    pub fn step(&self, step: &str) {
        self.jobs.change(self.id, |j| {
            j.step = step.into();
            j.progress = 0.0;
        });
    }

    pub fn progress(&self, part: f64) {
        let mut last = self.last.lock().unwrap();
        if last.elapsed() > Duration::from_millis(150) {
            *last = Instant::now();
            self.jobs.change(self.id, |j| j.progress = part.clamp(0.0, 1.0));
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.cancel.load(Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
    }

    /// Waits, but not longer than until the job is cancelled.
    pub fn wait(&self, time: Duration) -> Result<(), String> {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.check()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        self.check()
    }
}

impl Jobs {
    pub fn new(notify: Notify, finished: impl Fn(&Job) + Send + Sync + 'static) -> Jobs {
        Jobs(Arc::new(Inner { list: Mutex::default(), queues: Default::default(), notify, finished: Box::new(finished) }))
    }

    pub fn list(&self) -> Vec<Job> {
        self.0.list.lock().unwrap().iter().map(|e| e.job.clone()).collect()
    }

    fn change(&self, id: u32, f: impl FnOnce(&mut Job)) {
        if let Some(e) = self.0.list.lock().unwrap().iter_mut().find(|e| e.job.id == id) {
            f(&mut e.job);
        }
        (self.0.notify)("jobs", serde_json::to_value(self.list()).unwrap_or_default());
    }

    pub fn add(&self, kind: Kind, action: &str, title: &str, work: impl Fn(&Ticket) -> Result<Outcome, String> + Send + Sync + 'static) -> u32 {
        let mut list = self.0.list.lock().unwrap();
        let id = list.iter().map(|e| e.job.id).max().unwrap_or(0) + 1;
        let job = Job {
            id,
            kind,
            action: action.into(),
            title: title.into(),
            state: State::Waiting,
            step: "Waiting".into(),
            progress: 0.0,
            outcome: Outcome::default(),
            error: String::new(),
        };
        list.push(Entry { job, cancel: Arc::default(), work: Arc::new(work) });
        drop(list);
        self.enqueue(id, kind);
        id
    }

    /// Runs a failed or cancelled job once more.
    pub fn retry(&self, id: u32) {
        let mut kind = None;
        if let Some(e) = self.0.list.lock().unwrap().iter_mut().find(|e| e.job.id == id && matches!(e.job.state, State::Failed | State::Cancelled)) {
            e.cancel = Arc::default();
            e.job.state = State::Waiting;
            e.job.step = "Waiting".into();
            e.job.progress = 0.0;
            e.job.error.clear();
            kind = Some(e.job.kind);
        }
        if let Some(k) = kind {
            self.enqueue(id, k);
        }
    }

    fn enqueue(&self, id: u32, kind: Kind) {
        let mut q = self.0.queues[kind as usize].lock().unwrap();
        q.waiting.push_back(id);
        if !q.busy {
            q.busy = true;
            let me = self.clone();
            std::thread::spawn(move || me.work_off(kind));
        }
        drop(q);
        self.change(id, |_| {});
    }

    /// Runs waiting jobs until there are none left, then ends its thread.
    fn work_off(&self, kind: Kind) {
        loop {
            let id = {
                let mut q = self.0.queues[kind as usize].lock().unwrap();
                let Some(next) = q.waiting.pop_front() else {
                    q.busy = false;
                    return;
                };
                next
            };
            let entry = self.0.list.lock().unwrap().iter().find(|e| e.job.id == id).map(|e| (e.cancel.clone(), e.work.clone()));
            let Some((cancel, work)) = entry.filter(|(c, _)| !c.load(Relaxed)) else { continue };
            self.change(id, |j| {
                j.state = State::Running;
                j.step = "Starting".into();
            });
            let ticket = Ticket { jobs: self.clone(), id, cancel: cancel.clone(), last: Mutex::new(Instant::now()) };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&ticket))).unwrap_or_else(|_| Err("Something went wrong".into()));
            self.change(id, |j| match result {
                Ok(o) => {
                    j.state = State::Done;
                    j.progress = 1.0;
                    j.outcome = o;
                }
                Err(_) if cancel.load(Relaxed) => j.state = State::Cancelled,
                Err(e) => {
                    j.state = State::Failed;
                    j.error = e;
                }
            });
            if let Some(j) = self.list().into_iter().find(|j| j.id == id) {
                (self.0.finished)(&j);
            }
        }
    }

    pub fn cancel(&self, id: u32) {
        if let Some(e) = self.0.list.lock().unwrap().iter().find(|e| e.job.id == id) {
            e.cancel.store(true, Relaxed);
        }
        self.change(id, |j| {
            if j.state == State::Waiting {
                j.state = State::Cancelled;
            }
        });
    }

    /// Takes finished jobs off the list.
    pub fn clear(&self, id: Option<u32>) {
        self.0.list.lock().unwrap().retain(|e| matches!(e.job.state, State::Waiting | State::Running) || id.is_some_and(|i| i != e.job.id));
        (self.0.notify)("jobs", serde_json::to_value(self.list()).unwrap_or_default());
    }

    pub fn is_busy(&self) -> bool {
        self.list().iter().any(|j| matches!(j.state, State::Waiting | State::Running))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(jobs: &Jobs) {
        let t = Instant::now();
        while jobs.is_busy() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn runs_in_order_and_survives_failures() {
        let jobs = Jobs::new(Arc::new(|_, _| {}), |_| {});
        let order = Arc::new(Mutex::new(Vec::new()));
        for i in 0..4 {
            let o = order.clone();
            jobs.add(Kind::Export, "Test", "x", move |_| {
                o.lock().unwrap().push(i);
                match i {
                    1 => Err("no".into()),
                    2 => panic!("on purpose"),
                    _ => Ok(Outcome::default()),
                }
            });
        }
        wait_until(&jobs);
        assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3]);
        let states: Vec<State> = jobs.list().iter().map(|j| j.state).collect();
        assert_eq!(states, [State::Done, State::Failed, State::Failed, State::Done]);
        jobs.retry(2);
        jobs.retry(1);
        wait_until(&jobs);
        assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 1], "only the failed one runs again");
    }

    #[test]
    fn cancels_running_and_waiting_jobs() {
        let jobs = Jobs::new(Arc::new(|_, _| {}), |_| {});
        let a = jobs.add(Kind::Upload, "Test", "a", |t| t.wait(Duration::from_secs(60)).map(|_| Outcome::default()));
        let b = jobs.add(Kind::Upload, "Test", "b", |_| Ok(Outcome::default()));
        jobs.cancel(b);
        std::thread::sleep(Duration::from_millis(50));
        jobs.cancel(a);
        wait_until(&jobs);
        assert!(jobs.list().iter().all(|j| j.state == State::Cancelled));
        jobs.clear(None);
        assert!(jobs.list().is_empty());
    }
}
