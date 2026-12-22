//! An operator owns the right to change direction. Workers receive a scoped handle.
//! This module does not perform I/O while holding a decision lock.
use crate::live::{self, Cue, Kind};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Invalid,
    Foreign,
    Stale,
    Busy,
    Held,
    Exhausted,
    TooLarge,
    Rejected,
    Closed,
}
pub type Result<T> = std::result::Result<T, Fault>;
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Fault {}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub parallel: u16,
    pub steps_per_direction: u16,
    pub total_steps: u32,
    /// Unavailable to the first direction, available on correction.
    pub reserve_steps: u32,
    pub max_piece_bytes: usize,
    pub max_retained_bytes: usize,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            parallel: 2,
            steps_per_direction: 4,
            total_steps: 12,
            reserve_steps: 2,
            max_piece_bytes: 256 * 1024,
            max_retained_bytes: 2 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Request,
    Inspect,
    Draft,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gate {
    #[default]
    Open,
    EvidenceOnly,
    Hold,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub gate: Gate,
    pub revision: u64,
    pub admitted: u32,
    pub running: u32,
    pub draining: u32,
    pub abandoned: u32,
    pub completed: u32,
    pub late: u32,
    pub reused: u32,
    pub reserved_bytes: usize,
    pub closed: bool,
}
struct State {
    status: Status,
    starts: u16,
    plan: u64,
}
struct Shared {
    goal: Arc<str>,
    policy: Policy,
    state: Mutex<State>,
    signal: OnceLock<(Instant, live::Publisher, live::View)>,
}
impl Shared {
    fn notify(&self, kind: Kind, revision: u64, reference: u64, value: u64) {
        if let Some((clock, bus, _)) = self.signal.get() {
            bus.emit(Cue {
                kind,
                revision,
                reference,
                value,
                tick: clock.elapsed().as_micros() as u64,
            });
        }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("decision state poisoned")
    }
}
impl State {
    fn current(&self, rev: u64) -> Result<()> {
        if self.status.closed {
            return Err(Fault::Closed);
        }
        if self.status.revision != rev {
            return Err(Fault::Stale);
        }
        Ok(())
    }
}
fn text(s: &str) -> Result<Arc<str>> {
    if s.trim().is_empty() || s.len() > 16384 || s.contains('\0') {
        Err(Fault::Invalid)
    } else {
        Ok(Arc::from(s))
    }
}

pub struct Director(Arc<Shared>);
#[derive(Clone)]
pub struct Assignment {
    core: Arc<Shared>,
    rev: u64,
    instruction: Arc<str>,
}
#[derive(Clone)]
pub struct Observation {
    core: Arc<Shared>,
    rev: u64,
    serial: u64,
    plan: Arc<str>,
}
pub struct Advice {
    basis: Observation,
    change: Arc<str>,
}
impl Observation {
    pub fn plan(&self) -> &str {
        &self.plan
    }
    pub fn suggest(&self, change: &str) -> Result<Advice> {
        Ok(Advice {
            basis: self.clone(),
            change: text(change)?,
        })
    }
}
impl Advice {
    pub fn proposed(&self) -> &str {
        &self.change
    }
    pub fn evidence(&self) -> &Observation {
        &self.basis
    }
}
pub struct Permit {
    worker: Assignment,
    id: u32,
    step: Step,
    active: bool,
}
pub struct Piece {
    core: Arc<Shared>,
    from: u64,
    id: u32,
    step: Step,
    bytes: Box<[u8]>,
}
impl Piece {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn revision(&self) -> u64 {
        self.from
    }
    pub fn step(&self) -> Step {
        self.step
    }
    pub fn id(&self) -> u32 {
        self.id
    }
}
impl Drop for Piece {
    fn drop(&mut self) {
        self.core.lock().status.reserved_bytes -= self.bytes.len();
    }
}
/// Proof of a controller-supplied check against a specific current assignment.
pub struct Checked {
    plan: u64,
    for_rev: u64,
    piece: Piece,
}
impl Checked {
    pub fn bytes(&self) -> &[u8] {
        self.piece.bytes()
    }
    pub fn origin(&self) -> u64 {
        self.piece.from
    }
}
/// An immutable result. File creation is a separate, explicit caller action.
pub struct Delivery {
    piece: Piece,
}
impl Delivery {
    pub fn revision(&self) -> u64 {
        self.piece.from
    }
    pub fn bytes(&self) -> &[u8] {
        self.piece.bytes()
    }
}
impl Director {
    pub fn open(goal: &str, instruction: &str, policy: Policy) -> Result<(Self, Assignment)> {
        if policy.parallel == 0
            || policy.steps_per_direction == 0
            || policy.total_steps <= policy.reserve_steps
            || policy.max_piece_bytes == 0
            || policy
                .max_piece_bytes
                .checked_mul(2)
                .is_none_or(|x| x > policy.max_retained_bytes)
        {
            return Err(Fault::Invalid);
        }
        let core = Arc::new(Shared {
            signal: OnceLock::new(),
            goal: text(goal)?,
            policy,
            state: Mutex::new(State {
                status: Status {
                    revision: 1,
                    ..Status::default()
                },
                starts: 0,
                plan: 0,
            }),
        });
        Ok((
            Self(core.clone()),
            Assignment {
                core,
                rev: 1,
                instruction: text(instruction)?,
            },
        ))
    }
    /// Allocate a timeline only on first use. No renderer, threads or channels by default.
    pub fn view(&self) -> live::View {
        self.0
            .signal
            .get_or_init(|| {
                let (p, v) = live::channel(512);
                (Instant::now(), p, v)
            })
            .2
            .clone()
    }
    pub fn status(&self) -> Status {
        self.0.lock().status
    }
    fn owns(&self, other: &Arc<Shared>) -> Result<()> {
        if !Arc::ptr_eq(&self.0, other) {
            return Err(Fault::Foreign);
        }
        Ok(())
    }
    /// No running permit is destroyed. This changes eligibility at the next boundary.
    /// Returning a new observation invalidates decisions based on the previous gate.
    pub fn gate(&self, obs: &Observation, gate: Gate) -> Result<Observation> {
        self.owns(&obs.core)?;
        let mut s = self.0.lock();
        s.current(obs.rev)?;
        if s.plan != obs.serial {
            return Err(Fault::Stale);
        }
        s.plan = s.plan.checked_add(1).ok_or(Fault::Exhausted)?;
        s.status.gate = gate;
        self.0.notify(Kind::Gate, obs.rev, s.plan, gate as u64);
        Ok(Observation {
            serial: s.plan,
            ..obs.clone()
        })
    }
    /// Only the current public plan can justify a change. No waiting for old workers.
    pub fn redirect(&self, advice: &Advice) -> Result<Assignment> {
        let obs = &advice.basis;
        self.owns(&obs.core)?;
        let mut s = self.0.lock();
        s.current(obs.rev)?;
        if obs.serial != s.plan {
            return Err(Fault::Stale);
        }
        // Revocation must still be possible even with a fully spent budget.
        s.status.gate = Gate::Open;
        s.status.revision = s.status.revision.checked_add(1).ok_or(Fault::Exhausted)?;
        s.status.draining = s.status.running;
        s.starts = 0;
        self.0.notify(
            Kind::Decision,
            s.status.revision,
            s.plan,
            u64::from(s.status.draining),
        );
        Ok(Assignment {
            core: self.0.clone(),
            rev: s.status.revision,
            instruction: advice.change.clone(),
        })
    }
    /// A rejected proposal or an unrelated event cannot redirect the work.
    pub fn check(
        &self,
        target: &Assignment,
        piece: Piece,
        validator: impl FnOnce(&Assignment, &Piece) -> bool,
    ) -> Result<Checked> {
        self.owns(&target.core)?;
        self.owns(&piece.core)?;
        let plan = {
            let s = self.0.lock();
            s.current(target.rev)?;
            s.plan
        };
        if !validator(target, &piece) {
            return Err(Fault::Rejected);
        }
        let s = self.0.lock();
        s.current(target.rev)?;
        if s.plan != plan {
            return Err(Fault::Stale);
        }
        self.0
            .notify(Kind::Verified, target.rev, u64::from(piece.id), piece.from);
        Ok(Checked {
            plan,
            for_rev: target.rev,
            piece,
        })
    }
    /// Only newly built, verified drafts can be released. Reused inputs never bypass this.
    pub fn release(&self, checked: Checked) -> Result<Delivery> {
        self.owns(&checked.piece.core)?;
        let mut s = self.0.lock();
        s.current(checked.for_rev)?;
        if s.status.gate != Gate::Open {
            return Err(Fault::Held);
        }
        if checked.plan != s.plan {
            return Err(Fault::Stale);
        }
        if checked.piece.from != checked.for_rev || checked.piece.step != Step::Draft {
            return Err(Fault::Rejected);
        }
        s.status.closed = true;
        s.status.draining = s.status.running;
        self.0.notify(
            Kind::Released,
            checked.for_rev,
            u64::from(checked.piece.id),
            0,
        );
        Ok(Delivery {
            piece: checked.piece,
        })
    }
    pub fn close(&self) {
        let mut s = self.0.lock();
        s.status.closed = true;
        s.status.draining = s.status.running;
    }
}
impl Assignment {
    pub fn goal(&self) -> &str {
        &self.core.goal
    }
    pub fn revision(&self) -> u64 {
        self.rev
    }
    pub fn instruction(&self) -> &str {
        &self.instruction
    }
    pub fn current(&self) -> bool {
        self.core.lock().current(self.rev).is_ok()
    }
    pub fn announce(&self, plan: &str) -> Result<Observation> {
        let plan = text(plan)?;
        let mut s = self.core.lock();
        s.current(self.rev)?;
        s.plan = s.plan.checked_add(1).ok_or(Fault::Exhausted)?;
        self.core.notify(Kind::Plan, self.rev, s.plan, 0);
        Ok(Observation {
            core: self.core.clone(),
            rev: self.rev,
            serial: s.plan,
            plan,
        })
    }
    pub fn begin(&self, step: Step) -> Result<Permit> {
        self.admit(step, None)
    }
    pub fn using(&self, step: Step, source: &Checked) -> Result<Permit> {
        if !Arc::ptr_eq(&source.piece.core, &self.core) {
            return Err(Fault::Foreign);
        }
        if source.for_rev != self.rev {
            return Err(Fault::Stale);
        }
        self.admit(step, Some(source))
    }
    fn admit(&self, step: Step, source: Option<&Checked>) -> Result<Permit> {
        let p = self.core.policy;
        let mut s = self.core.lock();
        s.current(self.rev)?;
        if source.is_some_and(|c| c.plan != s.plan) {
            return Err(Fault::Stale);
        }
        match s.status.gate {
            Gate::Open => {}
            Gate::EvidenceOnly if step == Step::Inspect => {}
            _ => return Err(Fault::Held),
        }
        let reserve = if self.rev == 1 { p.reserve_steps } else { 0 };
        if s.starts >= p.steps_per_direction || s.status.admitted >= p.total_steps - reserve {
            return Err(Fault::Exhausted);
        }
        // One bounded allowance for draining workers in addition to the current set.
        let live = s.status.running - s.status.draining;
        if live >= u32::from(p.parallel) || s.status.running >= 2 * u32::from(p.parallel) {
            return Err(Fault::Busy);
        }
        let new = s
            .status
            .reserved_bytes
            .checked_add(p.max_piece_bytes)
            .ok_or(Fault::Busy)?;
        let keep = if reserve > 0 { p.max_piece_bytes } else { 0 };
        if new > p.max_retained_bytes - keep {
            return Err(Fault::Busy);
        }
        s.status.reserved_bytes = new;
        s.starts += 1;
        s.status.running += 1;
        s.status.admitted += 1;
        if source.is_some_and(|c| c.piece.from != self.rev) {
            s.status.reused += 1;
        }
        self.core.notify(
            if step == Step::Request {
                Kind::Request
            } else {
                Kind::Tool
            },
            self.rev,
            u64::from(s.status.admitted),
            source.map_or(0, |c| u64::from(c.piece.id)),
        );
        Ok(Permit {
            worker: self.clone(),
            id: s.status.admitted,
            step,
            active: true,
        })
    }
}
impl Permit {
    pub fn limit(&self) -> usize {
        self.worker.core.policy.max_piece_bytes
    }
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn step(&self) -> Step {
        self.step
    }
    pub fn current(&self) -> bool {
        self.worker.current()
    }
    fn account(&mut self, size: Option<usize>) {
        let mut s = self.worker.core.lock();
        s.status.running -= 1;
        if s.current(self.worker.rev).is_err() {
            s.status.draining -= 1;
            if size.is_some() {
                s.status.late += 1
            }
        }
        s.status.reserved_bytes -= self.limit() - size.unwrap_or(0);
        if size.is_some() {
            s.status.completed += 1
        } else {
            s.status.abandoned += 1
        }
        self.worker.core.notify(
            if size.is_some() {
                Kind::Output
            } else {
                Kind::Failure
            },
            self.worker.rev,
            u64::from(self.id),
            size.unwrap_or(0) as u64,
        );
        self.active = false;
    }
    pub fn finish(mut self, bytes: Vec<u8>) -> Result<Piece> {
        if bytes.len() > self.limit() {
            return Err(Fault::TooLarge);
        }
        let bytes = bytes.into_boxed_slice();
        self.account(Some(bytes.len()));
        Ok(Piece {
            core: self.worker.core.clone(),
            from: self.worker.rev,
            id: self.id,
            step: self.step,
            bytes,
        })
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        if self.active {
            self.account(None)
        }
    }
}
