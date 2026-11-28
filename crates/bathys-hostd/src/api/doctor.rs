// SPDX-License-Identifier: GPL-2.0-or-later
//! `doctor.run`, `doctor.status`, `doctor.answer` and the `doctor.progress` push (§8.2,
//! §10.1). Owner: M4. Trusted clients only (`api::check_access`): Home's tester screens.
//!
//! A run probes the device with bathys-doctor ([`DoctorBackend`]) on a thread of its own (the
//! probes block and run their own runtimes), pushes `doctor.progress {runId, id, status}` to
//! trusted clients for each checklist result, then asks the guided human steps one at a time
//! (`state: "waiting"` with `step`), and finally redacts and writes the report archive into
//! the reports directory (`state: "done"`). At most one run is active; finished runs are kept
//! for `doctor.status` until the next run starts. Consent flags must be the checklist's
//! (`EINVAL` otherwise); items the tester did not consent to are not probed.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bathys_proto::api::{push_names, DoctorProgressPush, Push};
use bathys_proto::doctor::{
    CheckStatus, Checklist, DoctorAnswerParams, DoctorRunParams, DoctorRunResult, DoctorStatus, HumanStep, ItemStatus,
    RunState,
};
use bathys_proto::paths::Paths;

use crate::ctx::HostCtx;
use crate::types::{internal, rpc_err, ErrorCode, RpcResult};
use crate::util::random;

/// The probes of one run, after they ran.
pub trait DoctorSession: Send {
    /// The checklist results.
    fn results(&self) -> Vec<ItemStatus>;
    /// The guided steps to ask, in order.
    fn steps(&self) -> Vec<HumanStep>;
    /// Record an answer (`Err` with a reason when it is not one of the step's options).
    fn answer(&mut self, step: &str, answer: &str, note: &str) -> Result<(), String>;
    /// Redact, build the report and write the archive; returns its path.
    fn finish(self: Box<Self>) -> Result<PathBuf, String>;
}

/// The device probes.
pub trait DoctorBackend: Send + Sync + fmt::Debug {
    /// The shipped checklist.
    fn checklist(&self) -> Checklist;
    /// Run the probes for `profile` (blocking).
    fn collect(
        &self,
        profile: &str,
        ids: Option<Vec<String>>,
        consent: BTreeMap<String, bool>,
    ) -> Result<Box<dyn DoctorSession>, String>;
}

struct Collected(bathys_doctor::Collected);

impl DoctorSession for Collected {
    fn results(&self) -> Vec<ItemStatus> {
        self.0.results.iter().map(|r| ItemStatus { id: r.id.clone(), status: r.status }).collect()
    }

    fn steps(&self) -> Vec<HumanStep> {
        self.0.guided_steps().into_iter().map(|g| g.step).collect()
    }

    fn answer(&mut self, step: &str, answer: &str, note: &str) -> Result<(), String> {
        self.0.answer(step, answer, note).map_err(|e| e.to_string())
    }

    fn finish(self: Box<Self>) -> Result<PathBuf, String> {
        let run = self.0.finish().map_err(|e| e.to_string())?;
        run.write_archive().map_err(|e| e.to_string())
    }
}

/// The real device, as `bathys doctor` probes it.
#[derive(Debug, Clone)]
pub struct SystemDoctor {
    paths: Paths,
}

impl SystemDoctor {
    /// Probes with the installed binaries of `paths`.
    pub fn new(paths: &Paths) -> SystemDoctor {
        SystemDoctor { paths: paths.clone() }
    }
}

impl DoctorBackend for SystemDoctor {
    fn checklist(&self) -> Checklist {
        bathys_doctor::checklist::checklist()
    }

    fn collect(
        &self,
        profile: &str,
        ids: Option<Vec<String>>,
        consent: BTreeMap<String, bool>,
    ) -> Result<Box<dyn DoctorSession>, String> {
        let p = &self.paths;
        let env = bathys_doctor::Env::from_process().ok_or("no home directory to probe")?;
        let binaries = bathys_doctor::BinaryConfig {
            sandbox_exec: p.bin("bathys-sandbox"),
            runtime_wasm: p.runtime_wasm.clone(),
            module_cache: p.cache_dir.join("modules"),
            prefix: p.prefix.clone(),
            state_dir: p.state_dir.clone(),
            cold_start_samples: 10,
            sandbox: profile != "v0",
            cgroup_scope: true,
            cdp: ("127.0.0.1".into(), 8080),
            l2_on: None,
            x_display: None,
            hostd_reachable: Some(true),
        };
        let bus = Arc::new(bathys_doctor::ZbusBus::connect(None, None, true, true));
        let cfg =
            bathys_doctor::DoctorConfig { env, bus, binaries, reports_dir: p.reports_dir.clone(), allow_root: false };
        let opts = bathys_doctor::RunOptions { profile: profile.to_owned(), consent, ids, alias: None };
        bathys_doctor::collect(&cfg, &opts)
            .map(|c| Box::new(Collected(c)) as Box<dyn DoctorSession>)
            .map_err(|e| e.to_string())
    }
}

/// A scripted doctor for tests: the shipped checklist, fixed results and steps, an archive
/// path that is never written.
#[derive(Debug, Clone, Default)]
pub struct FakeDoctor {
    /// Results every run reports (default: one `pass`).
    pub results: Option<Vec<ItemStatus>>,
    /// Steps every run asks (default: the first guided step of the shipped checklist).
    pub steps: Option<Vec<HumanStep>>,
}

struct FakeSession {
    results: Vec<ItemStatus>,
    steps: Vec<HumanStep>,
}

impl DoctorSession for FakeSession {
    fn results(&self) -> Vec<ItemStatus> {
        self.results.clone()
    }
    fn steps(&self) -> Vec<HumanStep> {
        self.steps.clone()
    }
    fn answer(&mut self, step: &str, answer: &str, _note: &str) -> Result<(), String> {
        let s = self.steps.iter().find(|s| s.id == step).ok_or("unknown step")?;
        s.options.iter().any(|o| o.value == answer).then_some(()).ok_or_else(|| format!("`{answer}` is not an option"))
    }
    fn finish(self: Box<Self>) -> Result<PathBuf, String> {
        Ok(PathBuf::from("/nonexistent/bathys-report-fake.tar.gz"))
    }
}

impl DoctorBackend for FakeDoctor {
    fn checklist(&self) -> Checklist {
        bathys_doctor::checklist::checklist()
    }

    fn collect(
        &self,
        _profile: &str,
        _ids: Option<Vec<String>>,
        _consent: BTreeMap<String, bool>,
    ) -> Result<Box<dyn DoctorSession>, String> {
        let c = self.checklist();
        let results = self.results.clone().unwrap_or_else(|| {
            c.items
                .first()
                .map(|i| vec![ItemStatus { id: i.id.clone(), status: CheckStatus::Pass }])
                .unwrap_or_default()
        });
        let steps = self
            .steps
            .clone()
            .unwrap_or_else(|| c.items.iter().find_map(|i| i.steps.first().cloned()).into_iter().collect());
        Ok(Box::new(FakeSession { results, steps }))
    }
}

struct Run {
    id: String,
    state: RunState,
    results: Vec<ItemStatus>,
    steps: VecDeque<HumanStep>,
    session: Option<Box<dyn DoctorSession>>,
    error: Option<String>,
}

/// hostd's doctor runs.
pub struct Doctor {
    ctx: HostCtx,
    backend: Arc<dyn DoctorBackend>,
    runs: Arc<Mutex<BTreeMap<String, Run>>>,
}

impl fmt::Debug for Doctor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Doctor").field("backend", &self.backend).finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<BTreeMap<String, Run>>) -> std::sync::MutexGuard<'_, BTreeMap<String, Run>> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The smallest kit profile (`v0`, `v1`, `v2`) whose items include every id; `v1` without ids
/// (the automatic subset of the kit testers run after M1).
fn profile_for(c: &Checklist, ids: Option<&[String]>) -> Option<String> {
    let Some(ids) = ids else { return Some("v1".into()) };
    bathys_proto::doctor::KITS
        .iter()
        .find(|k| ids.iter().all(|id| c.profile(k).any(|i| &i.id == id)))
        .map(|k| (*k).to_owned())
}

impl Doctor {
    /// A doctor over `backend`.
    pub fn new(ctx: HostCtx, backend: Arc<dyn DoctorBackend>) -> Doctor {
        Doctor { ctx, backend, runs: Arc::default() }
    }

    /// `doctor.run`.
    pub fn run(&self, p: &DoctorRunParams) -> RpcResult<DoctorRunResult> {
        let c = self.backend.checklist();
        if let Some(bad) = p.consent.keys().find(|k| !c.consent_flags.iter().any(|f| &f.id == *k)) {
            return Err(rpc_err(ErrorCode::Einval, format!("unknown consent flag `{bad}`")));
        }
        if let Some(ids) = &p.ids {
            if let Some(bad) = ids.iter().find(|i| !c.items.iter().any(|it| &it.id == *i)) {
                return Err(rpc_err(ErrorCode::Einval, format!("unknown checklist item `{bad}`")));
            }
        }
        let profile = profile_for(&c, p.ids.as_deref())
            .ok_or_else(|| rpc_err(ErrorCode::Einval, "these items are not all in one kit"))?;
        let id = random::try_hex(8).map_err(|e| internal(format!("no random source: {e}")))?;
        {
            let mut runs = lock(&self.runs);
            if runs.values().any(|r| matches!(r.state, RunState::Running | RunState::Waiting)) {
                return Err(rpc_err(ErrorCode::Ebusy, "a doctor run is already in progress"));
            }
            runs.clear();
            runs.insert(
                id.clone(),
                Run {
                    id: id.clone(),
                    state: RunState::Running,
                    results: Vec::new(),
                    steps: VecDeque::new(),
                    session: None,
                    error: None,
                },
            );
        }
        let (backend, runs, ctx, run_id) = (self.backend.clone(), self.runs.clone(), self.ctx.clone(), id.clone());
        let ids = p.ids.clone();
        let consent = p.consent.clone();
        let spawned = std::thread::Builder::new().name("bathys-doctor".into()).spawn(move || {
            let outcome = backend.collect(&profile, ids, consent);
            let finish_now = {
                let mut all = lock(&runs);
                let Some(run) = all.get_mut(&run_id) else { return };
                match outcome {
                    Ok(session) => {
                        run.results = session.results();
                        run.steps = session.steps().into();
                        run.session = Some(session);
                        for r in &run.results {
                            let push =
                                DoctorProgressPush { run_id: run.id.clone(), id: r.id.clone(), status: r.status };
                            ctx.clients().broadcast(&Push::new(push_names::DOCTOR_PROGRESS, &push));
                        }
                        if run.steps.is_empty() {
                            true
                        } else {
                            run.state = RunState::Waiting;
                            false
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "doctor run failed");
                        run.state = RunState::Error;
                        run.error = Some(e);
                        false
                    }
                }
            };
            if finish_now {
                finish(&runs, &run_id);
            }
        });
        if let Err(e) = spawned {
            lock(&self.runs).remove(&id);
            return Err(internal(format!("cannot start the doctor: {e}")));
        }
        Ok(DoctorRunResult { run_id: id })
    }

    /// `doctor.status`.
    pub fn status(&self, run_id: &str) -> RpcResult<DoctorStatus> {
        let runs = lock(&self.runs);
        let r = runs.get(run_id).ok_or_else(|| rpc_err(ErrorCode::Enoent, "no doctor run has this id"))?;
        Ok(DoctorStatus {
            state: r.state,
            results: r.results.clone(),
            step: (r.state == RunState::Waiting).then(|| r.steps.front().cloned()).flatten(),
        })
    }

    /// `doctor.answer`.
    pub fn answer(&self, p: &DoctorAnswerParams) -> RpcResult<()> {
        let done = {
            let mut runs = lock(&self.runs);
            let r = runs.get_mut(&p.run_id).ok_or_else(|| rpc_err(ErrorCode::Enoent, "no doctor run has this id"))?;
            if r.state != RunState::Waiting || r.steps.front().is_none_or(|s| s.id != p.step) {
                return Err(rpc_err(ErrorCode::Einval, "the run is not waiting for this step"));
            }
            let session = r.session.as_mut().ok_or_else(|| internal("the run has no session"))?;
            session
                .answer(&p.step, &p.answer, p.note.as_deref().unwrap_or(""))
                .map_err(|e| rpc_err(ErrorCode::Einval, e))?;
            r.steps.pop_front();
            if r.steps.is_empty() {
                r.state = RunState::Running;
                true
            } else {
                false
            }
        };
        if done {
            let (runs, id) = (self.runs.clone(), p.run_id.clone());
            std::thread::Builder::new()
                .name("bathys-doctor".into())
                .spawn(move || finish(&runs, &id))
                .map_err(|e| internal(format!("cannot finish the doctor run: {e}")))?;
        }
        Ok(())
    }
}

/// Write the report (on the run's thread).
fn finish(runs: &Mutex<BTreeMap<String, Run>>, run_id: &str) {
    let session = lock(runs).get_mut(run_id).and_then(|r| r.session.take());
    let Some(session) = session else { return };
    let outcome = session.finish();
    if let Some(r) = lock(runs).get_mut(run_id) {
        match outcome {
            Ok(path) => {
                tracing::info!(file = %path.display(), "doctor report written");
                r.state = RunState::Done;
            }
            Err(e) => {
                tracing::warn!(error = %e, "doctor report not written");
                r.state = RunState::Error;
                r.error = Some(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_for_ids() {
        let c = bathys_doctor::checklist::checklist();
        assert_eq!(profile_for(&c, None).as_deref(), Some("v1"));
        let v0 = c.profile("v0").next().map(|i| i.id.clone()).unwrap();
        assert_eq!(profile_for(&c, Some(&[v0])).as_deref(), Some("v0"));
    }
}
