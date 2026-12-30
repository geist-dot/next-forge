use super::*;

// A long open segment can still be verified later by its matching end.
// Never let silence alone advance an unverified span through a time lock.
const SILENCE_MS: i64 = 180_000;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    will_retry: bool,
    turn_id: Option<String>,
    thread_id: Option<String>,
    status: Option<String>,
}

// Intentionally skip command output, messages, patches and model content.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Fact {
    rev: u64,
    phase: String,
    instance: String,
    thread: String,
    turn: String,
    kind: String,
    state: String,
    source: u64,
    request: u64,
    ok: Option<bool>,
    span: u64,
    reason: String,
    payload: Payload,
}

// Resolve ties by receipt order, but never use insertion order to compare
// different sources' timestamps.
type Stamp = (i64, u64);

#[derive(Clone, Default)]
struct Pair {
    sent: Option<i64>,
    open: Option<Stamp>,
    end: Option<i64>,
}

impl Pair {
    fn begin(&mut self, at: Stamp) -> bool {
        if self.open.is_some() || self.end.is_some() || self.sent.is_some_and(|s| s > at.0) {
            return false;
        }
        self.open = Some(at);
        true
    }

    fn finish(&mut self, at: i64, failed: bool) -> bool {
        if self.end.is_some() || self.open.is_some_and(|s| s.0 > at) {
            return false;
        }
        self.end = Some(at);
        self.open.is_some() || failed
    }
}

#[derive(Clone, Default)]
pub(super) struct Turn {
    instance: String,
    thread: String,
    turn: String,
    start: Option<i64>,
    stop: Option<i64>,
    interrupted: bool,
    last: [i64; 3],
    ordinal: u64,
    verified: i64,
    problem: Option<(&'static str, i64)>,
    requests: BTreeMap<u64, Pair>,
    files: BTreeMap<String, Pair>,
    commands: BTreeMap<String, Pair>,
    grants: BTreeMap<u64, i64>,
    retries: Vec<Stamp>,
    accepted: Vec<Stamp>,
    waits: Vec<(&'static str, i64, i64)>,
}

impl Turn {
    pub(super) fn matches(&self, f: &Fact) -> bool {
        !self.instance.is_empty()
            && !self.thread.is_empty()
            && !self.turn.is_empty()
            && f.instance == self.instance
            && f.thread == self.thread
            && f.turn == self.turn
    }

    pub(super) fn doubt(&mut self, reason: &'static str, at: i64) {
        self.problem.get_or_insert((reason, at));
    }

    fn stop(&mut self, time: i64, interrupted: bool) {
        if self.stop.is_none_or(|prior| time < prior) {
            self.stop = Some(time);
            self.interrupted = interrupted;
        }
    }

    pub(super) fn observe(&mut self, rev: u64, time: i64, kind: &str, f: Fact) {
        // Driver output is captured before it reaches SQLite. The observer
        // and the tool guard have independent writers. Only compare times
        // on an ordered feed, or the two receipts for one approval.
        let lane = match kind {
            "item/started" | "item/completed"
                if !matches!(f.payload.kind.as_str(), "fileChange" | "commandExecution") =>
            {
                return;
            }
            "error" if !f.payload.will_retry => return,
            "instance.claimed" if f.phase == "publishing" => return,
            "instance.claimed" | "turn.dispatch" | "turn.accepted" | "work.end" | "work.error" => {
                Some(0)
            }
            "turn/started" | "turn/completed" | "item/started" | "item/completed" | "error" => {
                Some(1)
            }
            k if k.starts_with("core.") => Some(2),
            _ => None,
        };
        if let Some(i) = lane {
            if time < self.last[i] || (i == 2 && self.start.is_some_and(|a| time < a)) {
                self.doubt("timeReversed", time);
                return;
            }
            self.last[i] = time;
        }
        self.ordinal += 1;
        let stamp = (time, self.ordinal);
        match kind {
            "instance.claimed"
                if f.phase == "starting" && self.instance.is_empty() && !f.instance.is_empty() =>
            {
                self.instance = f.instance
            }
            "turn.dispatch"
                if f.rev == rev
                    && !self.instance.is_empty()
                    && f.instance == self.instance
                    && self.thread.is_empty()
                    && !f.thread.is_empty() =>
            {
                self.thread = f.thread
            }
            "turn.accepted" | "turn/started"
                if f.thread == self.thread
                    && !f.thread.is_empty()
                    && !f.turn.is_empty()
                    && (self.turn.is_empty() || self.turn == f.turn) =>
            {
                self.turn = f.turn;
                if kind == "turn/started" {
                    if self.start.is_some() || self.stop.is_some() || self.instance != f.instance {
                        self.doubt("invalidStart", time);
                    } else {
                        self.start = Some(time);
                    }
                }
            }
            "turn/completed" if self.matches(&f) && self.start.is_some() => {
                self.stop(
                    time,
                    matches!(f.payload.status.as_deref(), Some("interrupted" | "failed")),
                );
            }
            "process.limit" if f.instance == self.instance => self.stop(time, true),
            "control.queued" => {
                if f.kind == "cancel" {
                    self.stop(time, true);
                }
            }
            "work.error" | "work.end" => {
                // A recovery work.error can be hours after power loss. Its
                // timestamp cannot establish how long an open request ran.
                if self.start.is_some() && self.stop.is_none() {
                    self.doubt("missingTurnEnd", time);
                    self.stop(time, false);
                }
            }
            "core.gap" => self.doubt("coreGap", time),
            "guard.request" if f.instance == self.instance && f.turn == self.turn && f.span > 0 => {
                // Automatic tool policy checks are not human approvals.
                if f.reason == "pending" || f.reason.is_empty() {
                    self.grants.insert(f.span, time);
                }
            }
            "guard.decision" if f.instance == self.instance && f.span > 0 => {
                if let Some(a) = self.grants.remove(&f.span) {
                    if time < a {
                        self.doubt("timeReversed", time);
                    } else {
                        self.waits.push(("approval", a, time));
                    }
                }
            }
            _ if !self.matches(&f) || self.start.is_none() => self.doubt("turnMismatch", time),
            "error" => {
                if f.payload.turn_id.as_ref().is_some_and(|v| v != &self.turn)
                    || f.payload
                        .thread_id
                        .as_ref()
                        .is_some_and(|v| v != &self.thread)
                {
                    self.doubt("foreignRetry", time);
                    return;
                }
                self.retries.push(stamp);
            }
            "core.request_encoded" if f.source > 0 => {
                let p = self.requests.entry(f.source).or_default();
                if p.sent.replace(time).is_some() || p.open.is_some() || p.end.is_some() {
                    self.doubt("duplicateRequest", time);
                }
            }
            "core.stream_returned" if f.ok == Some(true) => (),
            "core.response" | "core.stream_returned" if f.request > 0 => {
                let p = self.requests.entry(f.request).or_default();
                let valid = match (kind, f.state.as_str(), f.ok) {
                    ("core.response", "created", _) => {
                        let ok = p.begin(stamp);
                        if ok {
                            self.accepted.push(stamp);
                        }
                        ok
                    }
                    ("core.response", "completed", _) => p.finish(time, false),
                    ("core.response", "failed" | "dropped", _)
                    | ("core.stream_returned", _, Some(false)) => p.finish(time, true),
                    _ => false,
                };
                if valid {
                    self.verified = self.verified.max(time);
                } else {
                    self.doubt("requestPair", time);
                }
            }
            "item/started" | "item/completed" => {
                let file = f.payload.kind == "fileChange";
                let Some(id) = f.payload.id.filter(|id| !id.is_empty()) else {
                    if file {
                        self.doubt("fileIdentity", time);
                    }
                    return;
                };
                let p = if file {
                    &mut self.files
                } else {
                    &mut self.commands
                }
                .entry(id)
                .or_default();
                let valid = if kind == "item/started" {
                    p.begin(stamp)
                } else {
                    p.finish(time, false)
                };
                if file && !valid {
                    self.doubt("filePair", time);
                } else if file {
                    self.verified = self.verified.max(time);
                }
            }
            _ => self.doubt("invalidEvent", time),
        }
    }

    pub(super) fn project(&self, v: &mut View, w: &Work, rev: u64, at: i64, historical: bool) {
        let end = self.stop.unwrap_or(at).min(at);
        if let Some((reason, a)) = self.problem {
            v.issues.push((reason, a, end.max(a)));
        }
        let Some(start) = self.start else { return };
        let running = self.stop.is_none()
            && (historical
                || (rev == w.rev
                    && w.status == "running"
                    && self.instance == w.instance
                    && self.turn == w.turn
                    && self.thread == w.thread));
        if self.stop.is_none() && !running {
            v.issues.push(("unconfirmedTurn", start, end));
        }
        for &(reason, a, b) in &self.waits {
            v.exclude(reason, a, b.min(end));
        }
        // Reconcile the two short ordered streams at projection time.
        // A late error captured before an already recorded acknowledgement
        // cannot cancel the newly accepted request.
        let mut retrying = false;
        let mut resume = None;
        for &notice in &self.retries {
            if resume.is_some_and(|r| notice < r) {
                continue;
            }
            let next = self.accepted.partition_point(|&ack| ack <= notice);
            resume = self.accepted.get(next).copied();
            v.exclude("retry", notice.0, resume.map_or(end, |r| r.0.min(end)));
            if resume.is_none() {
                retrying = true;
                break;
            }
        }
        for &a in self.grants.values() {
            v.exclude("approval", a, end);
            if self.stop.is_some() && !self.interrupted {
                v.issues.push(("missingDecision", a, end));
            }
        }
        for p in self.commands.values() {
            if let Some((a, _)) = p.open {
                v.wait("command", a, p.end.unwrap_or(end).min(end));
            }
        }
        for p in self.requests.values().chain(self.files.values()) {
            if let Some(sent) = p.sent {
                v.wait(
                    "admission",
                    sent,
                    p.open.map(|s| s.0).or(p.end).unwrap_or(end).min(end),
                );
                if p.open.is_none() && p.end.is_none() && self.stop.is_some() && !self.interrupted {
                    v.issues.push(("missingResponse", sent, end));
                }
            }
            let Some(open) = p.open else { continue };
            let a = open.0;
            if a > end {
                continue;
            }
            let cut = self.retries.partition_point(|&retry| retry <= open);
            if let Some(&(b, _)) = self.retries.get(cut) {
                v.actions.push((a, b.min(p.end.unwrap_or(end)).min(end)));
            } else if let Some(b) = p.end {
                v.actions.push((a, b.min(end)));
            } else if self.interrupted {
                v.actions.push((a, end));
            } else if !running || self.problem.is_some() {
                v.issues.push(("unpairedAction", a, end));
            } else if end - self.verified > SILENCE_MS {
                v.issues.push(("silence", self.verified, end));
                v.actions.push((a, self.verified));
            } else {
                v.actions.push((a, end));
                v.live |= !retrying && self.grants.is_empty();
            }
        }
    }
}
