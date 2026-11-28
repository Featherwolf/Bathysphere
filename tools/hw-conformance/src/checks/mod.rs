// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The checks: one scenario world each (or a few), named `group.name`.

mod auth;
mod contract;
mod cpu;
mod drift;
mod fan;
mod gpu;
mod hostile;
mod leases;
mod misc;
mod rapl;

use std::future::Future;
use std::pin::Pin;
use std::time::Instant;

use serde::Serialize;

use crate::world::{DbusErr, ProviderSpec, World, WorldOpts};

/// What a check concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Every assertion held and no violation was recorded.
    Pass,
    /// At least one assertion failed or a violation was recorded.
    Fail,
    /// The check could not run here (the reason says why).
    Skip,
}

/// One check's result.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    /// `group.name`.
    pub id: String,
    /// What it checks (SPEC reference).
    pub what: String,
    /// Result.
    pub status: Status,
    /// Failures, or the skip reason.
    pub details: Vec<String>,
    /// Non-failing observations (extra members, notes).
    pub notes: Vec<String>,
    /// Duration in ms.
    pub ms: u64,
}

/// Collects assertion results for one check.
#[derive(Default)]
pub struct T {
    fails: Vec<String>,
    notes: Vec<String>,
    skip: Option<String>,
}

impl T {
    /// Record a failure unless `ok`.
    pub fn ok(&mut self, ok: bool, msg: impl Into<String>) -> bool {
        if !ok {
            self.fails.push(msg.into());
        }
        ok
    }

    /// A failure.
    pub fn fail(&mut self, msg: impl Into<String>) {
        self.fails.push(msg.into());
    }

    /// A non-failing note.
    pub fn note(&mut self, msg: impl Into<String>) {
        self.notes.push(msg.into());
    }

    /// Mark the check skipped.
    pub fn skip(&mut self, why: impl Into<String>) {
        self.skip = Some(why.into());
    }

    /// The call must fail with an error whose name ends in `name` (`InvalidArgs`,
    /// `Busy`, ...), and, when given, whose message contains `msg`.
    pub fn err<V>(
        &mut self,
        r: &Result<V, DbusErr>,
        name: &str,
        msg: Option<&str>,
        what: &str,
    ) -> bool {
        match r {
            Ok(_) => {
                self.fails
                    .push(format!("{what}: succeeded, expected {name}"));
                false
            }
            Err((n, m)) => {
                let good = n.ends_with(name) && msg.is_none_or(|x| m.contains(x));
                if !good {
                    self.fails.push(format!(
                        "{what}: got {n} {m:?}, expected {name}{}",
                        msg.map(|x| format!(" containing {x:?}"))
                            .unwrap_or_default()
                    ));
                }
                good
            }
        }
    }

    /// The call must succeed.
    pub fn yes<V>(&mut self, r: &Result<V, DbusErr>, what: &str) -> bool {
        match r {
            Ok(_) => true,
            Err((n, m)) => {
                self.fails.push(format!("{what}: failed with {n} {m:?}"));
                false
            }
        }
    }

    /// Failures and notes.
    pub fn into_parts(self) -> (Vec<String>, Vec<String>) {
        (self.fails, self.notes)
    }

    /// Add a world's kernel violations as failures.
    pub fn violations(&mut self, w: &World) {
        for v in w.kernel.violations() {
            self.fails.push(format!("kernel: {v}"));
        }
    }
}

/// Every authorized entry point once (for the uid-0 child).
pub async fn authorized_calls_pub(c: &crate::world::Client) -> Vec<(String, Result<(), DbusErr>)> {
    auth::authorized_calls(c).await
}

/// Shared settings.
#[derive(Clone)]
pub struct Ctx {
    /// The provider under test.
    pub spec: ProviderSpec,
    /// Keep scenario directories.
    pub keep: bool,
}

impl Ctx {
    /// A world with these options, or a failure on `t`.
    pub async fn world(&self, t: &mut T, opts: WorldOpts) -> Option<World> {
        match World::new(&self.spec, opts, self.keep).await {
            Ok(w) => Some(w),
            Err(e) => {
                t.fail(format!("scenario setup: {e}"));
                None
            }
        }
    }
}

type CheckFn = for<'a> fn(&'a Ctx, &'a mut T) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// A registered check.
pub struct Check {
    /// `group.name`.
    pub id: &'static str,
    /// What it checks.
    pub what: &'static str,
    /// The body.
    pub run: CheckFn,
}

macro_rules! check {
    ($id:literal, $what:literal, $f:path) => {
        Check {
            id: $id,
            what: $what,
            run: |c, t| Box::pin($f(c, t)),
        }
    };
}
pub(crate) use check;

/// Every check, in run order.
pub fn all() -> Vec<Check> {
    let mut v = Vec::new();
    v.extend(contract::checks());
    v.extend(auth::checks());
    v.extend(rapl::checks());
    v.extend(gpu::checks());
    v.extend(cpu::checks());
    v.extend(leases::checks());
    v.extend(drift::checks());
    v.extend(fan::checks());
    v.extend(misc::checks());
    v.extend(hostile::checks());
    v
}

/// Run one check.
pub async fn run(ctx: &Ctx, c: &Check) -> Outcome {
    let start = Instant::now();
    let mut t = T::default();
    (c.run)(ctx, &mut t).await;
    let status = if t.skip.is_some() && t.fails.is_empty() {
        Status::Skip
    } else if t.fails.is_empty() {
        Status::Pass
    } else {
        Status::Fail
    };
    let details = match (&status, t.skip) {
        (Status::Skip, Some(why)) => vec![why],
        _ => t.fails,
    };
    Outcome {
        id: c.id.to_string(),
        what: c.what.to_string(),
        status,
        details,
        notes: t.notes,
        ms: start.elapsed().as_millis() as u64,
    }
}
