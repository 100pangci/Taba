//! Volatile, explicit one-shot selection. A restored job never owns an action.
use super::*;
use crate::queue::completion::{Action, Backend, Completion, JobSnapshot, JobState, Report};

struct Choice {
    job_id: String,
    name: String,
    seconds: u64,
    state: &'static str,
    remaining: Option<u64>,
}

#[derive(Default)]
pub(super) struct After {
    choice: Option<Choice>,
    timer: Completion,
    power: Option<reservation::Power>,
}

impl Job {
    fn snapshot(&self) -> JobSnapshot {
        // A running sibling can hide a question or failure in the aggregate.
        let state = if self.restored {
            JobState::Recovered
        } else if self.paused {
            JobState::Paused
        } else if let Some(i) = self
            .children
            .iter()
            .find(|i| !matches!(i.status.as_str(), "queued" | "running" | "completed"))
        {
            match i.status.as_str() {
                "password" => JobState::WaitingPassword,
                "conflict" => JobState::Conflict,
                "cancelled" => JobState::Cancelled,
                "failed" => JobState::Failed,
                "partial" | "skipped" => JobState::Partial,
                "interrupted" => JobState::Lost,
                _ => JobState::Unknown,
            }
        } else if self.children.iter().any(|i| {
            i.active.as_ref().is_some_and(|(c, _)| {
                matches!(
                    c.snapshot().phase,
                    Phase::Waiting
                        | Phase::Password
                        | Phase::Cancelling
                        | Phase::Failed
                        | Phase::Cancelled
                        | Phase::Partial
                )
            })
        }) {
            JobState::Unknown
        } else {
            match self.status() {
                "running" => JobState::Running,
                "queued" => JobState::Queued,
                "completed" => JobState::Completed,
                _ => JobState::Unknown,
            }
        };
        JobSnapshot {
            id: self.job_id.clone(),
            state,
        }
    }
    fn report(&self) -> Report {
        let count = |status: &str| self.children.iter().filter(|i| i.status == status).count();
        Report {
            total: self.children.len(),
            completed: count("completed"),
            skipped: count("skipped"),
            failed: count("failed"),
        }
    }
}

impl After {
    pub(super) fn view(&self) -> Value {
        let Some(c) = &self.choice else {
            return Value::Null;
        };
        json!({"job_id":c.job_id,"action":c.name,"seconds":c.seconds,"state":c.state,"remaining":c.remaining})
    }
    pub(super) fn pending(&self) -> bool {
        self.choice
            .as_ref()
            .is_some_and(|c| matches!(c.state, "armed" | "countdown"))
    }
    pub(super) fn cancel(&mut self) {
        if self.pending()
            && let Some(c) = &mut self.choice
        {
            self.timer.cancel();
            self.power = None;
            c.remaining = None;
            c.state = "cancelled";
        }
    }
    pub(super) fn disarm(&mut self, id: &str) -> Result<Value> {
        if !self.pending() || self.choice.as_ref().is_none_or(|c| c.job_id != id) {
            return Err(Error::option("service.action"));
        }
        self.cancel();
        Ok(self.view())
    }
    pub(super) fn arm(
        &mut self,
        r: &Request,
        jobs: &BTreeMap<String, Job>,
        now: Instant,
        lock: &Path,
    ) -> Result<Value> {
        let invalid = || Error::option("service.action");
        if r.version != 3 || r.request != "confirm" {
            return Err(invalid());
        }
        if self.pending() {
            return Err(Error::option("service.arm_active"));
        }
        let mut fields = r.answer.split(':');
        let name = fields.next().ok_or_else(invalid)?;
        let seconds = fields
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|s| (30..=3600).contains(s))
            .ok_or_else(invalid)?;
        let action = match name {
            "notify" => {
                let language = if let Some(tag) = fields.next() {
                    Language::ALL
                        .iter()
                        .copied()
                        .find(|l| *l != Language::System && l.tag() == tag)
                        .ok_or_else(invalid)?
                } else {
                    Language::default().current()
                };
                Action::Notify { language }
            }
            "poweroff" => Action::PowerOff,
            "hibernate" => Action::Hibernate,
            _ => return Err(invalid()),
        };
        if fields.next().is_some() {
            return Err(invalid());
        }
        let job = jobs
            .get(&r.id)
            .ok_or_else(|| Error::option("service.missing"))?;
        // Do not take power away from another active or paused batch.
        let unsafe_job = || Error::option("service.arm_unsafe");
        if !matches!(job.snapshot().state, JobState::Running | JobState::Queued)
            || jobs
                .values()
                .any(|j| j.job_id != r.id && j.children.iter().any(Item::pending))
        {
            return Err(unsafe_job());
        }
        let state = jobs.values().map(Job::snapshot).collect::<Vec<_>>();
        let power = matches!(action, Action::PowerOff | Action::Hibernate)
            .then(|| reservation::Power::take(lock))
            .transpose()?;
        self.timer
            .arm(
                action,
                r.id.clone(),
                &state,
                job.report(),
                now,
                Duration::from_secs(seconds),
            )
            .map_err(|_| unsafe_job())?;
        self.power = power;
        self.choice = Some(Choice {
            job_id: r.id.clone(),
            name: name.into(),
            seconds,
            state: "armed",
            remaining: None,
        });
        Ok(self.view())
    }
    pub(super) fn tick<B: Backend>(
        &mut self,
        jobs: &BTreeMap<String, Job>,
        now: Instant,
        backend: &mut B,
    ) {
        if !self.pending() {
            return;
        }
        let Ok(_idle) = self
            .power
            .as_ref()
            .map(reservation::Power::check)
            .transpose()
        else {
            self.cancel();
            return;
        };
        let Some(c) = &mut self.choice else { return };
        let Some(job) = jobs.get(&c.job_id) else {
            self.cancel();
            return;
        };
        let state = jobs.values().map(Job::snapshot).collect::<Vec<_>>();
        let Some(view) = self.timer.update_progress(now, &state, job.report()) else {
            self.cancel();
            return;
        };
        c.remaining = view.remaining;
        if c.remaining.is_some() {
            c.state = "countdown"
        }
        if let Some(ready) = self.timer.tick(now, &state) {
            c.state = if backend.dispatch(ready).is_ok() {
                "done"
            } else {
                "failed"
            };
            c.remaining = None;
            self.power = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::completion::Ready;

    #[derive(Default)]
    struct Recorder(Vec<Action>);
    impl Backend for Recorder {
        type Error = ();
        fn dispatch(&mut self, ready: Ready) -> std::result::Result<(), ()> {
            self.0.push(ready.action());
            Ok(())
        }
    }

    fn request(action: &str, id: &str) -> Request {
        Request {
            version: 3,
            action: action.into(),
            id: id.into(),
            request: String::new(),
            answer: String::new(),
            plans: vec![],
        }
    }

    #[test]
    fn foreground_work_vetoes_and_revokes_a_countdown() {
        #[cfg(target_os = "linux")]
        if crate::lease_test_in_child() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("targets.lock");
        let source = dir.path().join("example.zip");
        fs::write(&source, b"sample").unwrap();
        let mut store = Store::new();
        let mut submit = request("submit", "first");
        submit.plans.push(Plan::read(source, None).unwrap());
        let job = handle(submit, None, &mut store, dir.path()).unwrap();
        let id = job["job_id"].as_str().unwrap();
        let start = Instant::now();
        let mut recorder = Recorder::default();
        let mut arm = request("arm", id);
        arm.answer = "poweroff:30".into();
        arm.request = "confirm".into();
        let held = reservation::enter(&path, &Control::default()).unwrap();
        assert!(store.after.arm(&arm, &store.jobs, start, &path).is_err());
        drop(held);
        store.after.arm(&arm, &store.jobs, start, &path).unwrap();
        store.jobs.get_mut(id).unwrap().children[0].status = "completed".into();
        store.after.tick(&store.jobs, start, &mut recorder);
        assert_eq!(store.after.view()["remaining"], 30);
        let next = path.clone();
        let worker = std::thread::spawn(move || reservation::enter(&next, &Control::default()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while store.after.power.as_ref().unwrap().check().is_ok() {
            assert!(Instant::now() < deadline && !worker.is_finished());
            std::thread::sleep(Duration::from_millis(5));
        }
        store
            .after
            .tick(&store.jobs, start + Duration::from_secs(30), &mut recorder);
        assert_eq!(store.after.view()["state"], "cancelled");
        assert!(recorder.0.is_empty());
        drop(worker.join().unwrap().unwrap());
        assert_eq!(fs::metadata(path).unwrap().len(), 0);
    }

    #[test]
    fn single_use_with_no_persisted_intent_and_no_implicit_replacement() {
        #[cfg(target_os = "linux")]
        if crate::lease_test_in_child() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("example.zip");
        fs::write(&source, b"sample").unwrap();
        let mut store = Store::new();
        let mut submit = request("submit", "first");
        submit.plans.push(Plan::read(source, None).unwrap());
        let job = handle(submit, None, &mut store, dir.path()).unwrap();
        let id = job["job_id"].as_str().unwrap();
        let start = Instant::now();
        let mut recorder = Recorder::default();
        let mut arm = request("arm", id);
        arm.answer = "poweroff:30".into();
        assert!(
            store
                .after
                .arm(&arm, &store.jobs, start, &dir.path().join("targets.lock"))
                .is_err()
        );
        arm.request = "confirm".into();
        store
            .after
            .arm(&arm, &store.jobs, start, &dir.path().join("targets.lock"))
            .unwrap();
        assert!(
            store
                .after
                .arm(&arm, &store.jobs, start, &dir.path().join("targets.lock"))
                .is_err()
        );
        assert!(store.after.disarm("other").is_err());
        assert_eq!(store.after.view()["state"], "armed");
        let mut recovered = Store::restore(dir.path()).unwrap();
        assert!(recovered.after.view().is_null());
        assert!(
            recovered
                .after
                .arm(
                    &arm,
                    &recovered.jobs,
                    start,
                    &dir.path().join("targets.lock")
                )
                .is_err()
        );
        let state = fs::read_to_string(dir.path().join(format!("{id}.json"))).unwrap();
        assert!(!state.contains("poweroff") && !state.contains("confirm"));
        store.jobs.get_mut(id).unwrap().children[0].status = "completed".into();
        store.after.tick(&store.jobs, start, &mut recorder);
        assert_eq!(store.after.view()["remaining"], 30);
        store
            .after
            .tick(&store.jobs, start + Duration::from_secs(29), &mut recorder);
        assert!(recorder.0.is_empty());
        store.after.disarm(id).unwrap();
        store
            .after
            .tick(&store.jobs, start + Duration::from_secs(31), &mut recorder);
        assert!(recorder.0.is_empty());
        store.jobs.get_mut(id).unwrap().children[0].status = "queued".into();
        arm.answer = "hibernate:30".into();
        store
            .after
            .arm(&arm, &store.jobs, start, &dir.path().join("targets.lock"))
            .unwrap();
        store.jobs.get_mut(id).unwrap().children[0].status = "completed".into();
        for delay in [0, 30, 45] {
            store.after.tick(
                &store.jobs,
                start + Duration::from_secs(delay),
                &mut recorder,
            );
        }
        assert_eq!(recorder.0, [Action::Hibernate]);
        assert_eq!(store.after.view()["state"], "done");
    }

    #[test]
    fn hidden_failure_or_request_cancels_even_with_another_running_child() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("fresh.zip");
        fs::write(&source, b"sample").unwrap();
        let mut store = Store::new();
        let mut submit = request("submit", "batch");
        submit.plans = vec![Plan::read(source, None).unwrap(); 2];
        let job = handle(submit, None, &mut store, dir.path()).unwrap();
        let id = job["job_id"].as_str().unwrap();
        let start = Instant::now();
        let mut arm = request("arm", id);
        arm.request = "confirm".into();
        arm.answer = "notify:30:en".into();
        let mut recorder = Recorder::default();
        for state in [
            "password",
            "conflict",
            "failed",
            "partial",
            "skipped",
            "cancelled",
            "interrupted",
        ] {
            let j = store.jobs.get_mut(id).unwrap();
            j.children[0].status = "running".into();
            j.children[1].status = "queued".into();
            store
                .after
                .arm(&arm, &store.jobs, start, &dir.path().join("targets.lock"))
                .unwrap();
            store.jobs.get_mut(id).unwrap().children[1].status = state.into();
            store.after.tick(&store.jobs, start, &mut recorder);
            assert_eq!(store.after.view()["state"], "cancelled");
            assert!(!store.after.pending());
        }
        assert!(recorder.0.is_empty());
    }
}
