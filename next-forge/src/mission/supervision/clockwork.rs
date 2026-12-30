//! Builder time and evidence of continued work are separate facts. Do not
//! infer a live turn from a queue entry, a claim, a token count or a message.
use super::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

pub(super) struct Clock {
    pub active_ms: i64,
    pub can_add: bool,
    pub defer: &'static str,
}

const RECENT_MS: i64 = 30_000;

// Deserialize only the envelope and a few structured fields. Command output,
// user text and diffs never enter the poller's cache.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Payload {
    id: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    phase: Option<String>,
    status: Option<String>,
    turn_id: Option<String>,
    thread_id: Option<String>,
    will_retry: bool,
    truncated: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Fact {
    instance: String,
    thread: String,
    turn: String,
    phase: String,
    rev: u64,
    payload: Payload,
    kind: String,
    span: u64,
}

#[derive(Default, Clone)]
struct Turn {
    instance: String,
    thread: String,
    turn: String,
    start: Option<i64>,
    end: Option<i64>,
    start_seq: i64,
    close_seq: Option<i64>,
    closed: bool,
    invalid: bool,
    last: i64,
}

impl Turn {
    fn matches(&self, f: &Fact) -> bool {
        f.instance == self.instance && f.thread == self.thread && f.turn == self.turn
    }

    fn observe(&mut self, rev: u64, seq: i64, time: i64, kind: &str, f: Fact) {
        self.invalid |= time < self.last;
        self.last = time;
        match kind {
            "instance.claimed" if f.phase == "publishing" => (),
            "instance.claimed"
                if f.phase == "starting" && self.instance.is_empty() && !f.instance.is_empty() =>
            {
                self.instance = f.instance
            }
            "turn.dispatch"
                if f.instance == self.instance
                    && !f.instance.is_empty()
                    && f.rev == rev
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
                if kind == "turn/started" {
                    self.start_seq = seq;
                    self.invalid |=
                        f.instance != self.instance || self.start.replace(time).is_some();
                }
                self.turn = f.turn;
            }
            "turn/completed" if self.start.is_some() && self.matches(&f) && !self.closed => {
                self.end = Some(time);
                self.closed = true;
            }
            "work.end" | "work.error" => self.closed = true,
            _ => self.invalid = true,
        }
        if self.closed {
            self.close_seq.get_or_insert(seq);
        }
    }
}

#[derive(Default)]
struct Activity {
    pending: BTreeMap<(String, String), Option<i64>>,
    retrying: bool,
    finishing: bool,
    stopped: bool,
    grants: BTreeSet<u64>,
    action: Option<i64>,
}

impl Activity {
    fn forget_action(&mut self) {
        self.action = None;
        // Still wait for in-flight tools, but their return cannot resurrect
        // evidence from before a retry or a possible final answer.
        for started in self.pending.values_mut() {
            *started = None;
        }
    }

    fn observe(&mut self, kind: &str, time: i64, f: Fact) {
        let p = f.payload;
        if kind == "error" {
            if p.will_retry
                && p.turn_id.as_ref() == Some(&f.turn)
                && p.thread_id.as_ref().is_none_or(|id| id == &f.thread)
            {
                self.retrying = true;
                self.forget_action();
            }
            return;
        }
        if p.kind == "agentMessage" {
            match p.phase.as_deref() {
                Some("commentary") => (),
                Some("final_answer") => self.finishing = true,
                // A provider may omit the phase even for the last message.
                // A new edit can reopen the gate after an unclassified message.
                _ => self.forget_action(),
            }
            return;
        }
        if !matches!(
            p.kind.as_str(),
            "commandExecution" | "mcpToolCall" | "dynamicToolCall" | "fileChange"
        ) {
            return;
        }
        let Some(id) = p.id.filter(|s| !s.is_empty()) else {
            self.action = None;
            return;
        };
        let key = (p.kind, id);
        if kind == "item/started" {
            self.pending.entry(key).or_insert(Some(time));
            self.action = None;
        } else {
            let started = self.pending.remove(&key);
            if key.0 == "commandExecution" && started.is_none() {
                self.action = None;
                return;
            }
            if p.status.as_deref() != Some("completed") {
                return;
            }
            // A test returning does not prove a decision to continue. Date
            // the command by its launch, and a successful edit by its write.
            let action = match key.0.as_str() {
                "fileChange" => time,
                "commandExecution" => {
                    let Some(start) = started
                        .flatten()
                        .filter(|&s| s <= time && time - s <= RECENT_MS)
                    else {
                        return;
                    };
                    start
                }
                _ => return,
            };
            self.action = self.action.max(Some(action));
            self.retrying = false;
        }
    }
}

#[derive(Default)]
struct History {
    log_seq: i64,
    event_seq: i64,
    last_log: i64,
    working: Vec<(i64, i64)>,
    since: Option<i64>,
    finished: Vec<(i64, i64)>,
    current: Turn,
    activity: Activity,
    invalid: bool,
    sampled: i64,
    // Only the one-time blind review requests historical identities. Normal
    // polls keep time intervals and never cache the audit payload.
    audit_turns: Option<Vec<Turn>>,
}

impl History {
    fn phases(&mut self, c: &Connection, m: &Mission, at: i64) -> Result<()> {
        #[derive(Deserialize)]
        struct Entry {
            at: i64,
            phase: String,
        }
        let mut st = c.prepare_cached(
            "SELECT seq,body FROM mission_log WHERE mission=? AND seq>? ORDER BY seq",
        )?;
        let mut rows = st.query(params![m.id, self.log_seq])?;
        while let Some(row) = rows.next()? {
            let Some(e) = row
                .get_ref(1)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str::<Entry>(s).ok())
            else {
                self.invalid = true;
                break;
            };
            if e.at > at {
                break;
            }
            if e.at < self.last_log || e.phase.is_empty() {
                self.invalid = true;
                break;
            }
            self.last_log = e.at;
            self.log_seq = row.get(0)?;
            if e.phase == "working" {
                self.since.get_or_insert(e.at);
            } else if let Some(start) = self.since.take() {
                self.working.push((start, e.at));
            }
        }
        Ok(())
    }

    fn turns(&mut self, c: &Connection, w: &Work, at: i64, actions: bool) -> Result<()> {
        // Select seqs with by_kind first. Sorting payloads, or following feed
        // in sequence order, would read every stream delta on a busy turn.
        let mut st = c.prepare_cached(
            "SELECT seq,at,kind,body FROM events WHERE seq IN (
               SELECT seq FROM events INDEXED BY by_kind WHERE work=?1 AND rev=?2 AND seq>?3 AND kind IN
               ('instance.claimed','turn.dispatch','turn.accepted','turn/started','turn/completed','work.end','work.error')
               UNION ALL SELECT seq FROM events INDEXED BY by_kind WHERE ?4 AND work=?1 AND rev=?2 AND seq>?3
               AND kind IN ('item/started','item/completed','error','guard.request','guard.decision','process.limit','control.queued')
             ) ORDER BY seq")?;
        let first = if self.sampled == 0 { 1 } else { w.rev };
        for rev in first..=w.rev {
            let need_actions = actions && rev == w.rev && w.status == "running";
            let mut rows = st.query(params![w.id, rev, self.event_seq, need_actions])?;
            while let Some(row) = rows.next()? {
                let Ok(time) = row.get::<_, i64>(1) else {
                    self.current.invalid = true;
                    continue;
                };
                if time > at {
                    break;
                }
                self.event_seq = row.get(0)?;
                let kind = row.get_ref(2)?.as_str().unwrap_or_default();
                let Some(f) = row
                    .get_ref(3)?
                    .as_str()
                    .ok()
                    .and_then(|s| serde_json::from_str::<Fact>(s).ok())
                else {
                    self.current.invalid = true;
                    continue;
                };
                match kind {
                    "control.queued" => self.activity.stopped |= f.kind == "cancel",
                    "process.limit" => self.activity.stopped |= f.instance == w.instance,
                    "guard.request" | "guard.decision" => {
                        if f.instance == w.instance && f.span > 0 {
                            if kind == "guard.request" && f.turn == w.turn {
                                self.activity.grants.insert(f.span);
                                self.activity.action = None;
                            } else if kind == "guard.decision" {
                                self.activity.grants.remove(&f.span);
                            }
                        }
                    }
                    "item/started" | "item/completed" | "error" => {
                        if self.current.start.is_some_and(|s| time >= s)
                            && !self.current.closed
                            && self.current.matches(&f)
                        {
                            self.activity.observe(kind, time, f);
                        }
                    }
                    _ => self.current.observe(rev, self.event_seq, time, kind, f),
                }
            }
            if let Some(turns) = &mut self.audit_turns {
                turns.push(self.current.clone());
            }
            if rev != w.rev {
                let t = std::mem::take(&mut self.current);
                if !t.invalid
                    && let Some(pair) = t.start.zip(t.end)
                {
                    self.finished.push(pair);
                }
                self.event_seq = 0;
            }
        }
        self.sampled = at;
        Ok(())
    }

    fn append_intervals(&self, w: &Work, at: i64, spans: &mut Vec<(i64, i64)>) -> bool {
        let t = &self.current;
        let live = !t.invalid
            && !t.closed
            && t.start.is_some()
            && w.status == "running"
            && w.instance == t.instance
            && w.thread == t.thread
            && w.turn == t.turn;
        let last = t
            .start
            .zip(t.end.or(live.then_some(at)))
            .filter(|_| !t.invalid);
        spans.extend_from_slice(&self.finished);
        spans.extend(last);
        live
    }

    // Merge overlapping turns across revisions and members before clipping
    // to the disjoint working phases. Missing ends cannot fill idle gaps.
    fn active_ms(&self, mut spans: Vec<(i64, i64)>, at: i64) -> i64 {
        spans.sort_unstable();
        let mut active_ms = 0;
        let mut cursor = 0;
        let mut phases = self
            .working
            .iter()
            .copied()
            .chain(self.since.map(|s| (s, at)))
            .peekable();
        for (start, end) in spans {
            let from = start.max(cursor);
            cursor = cursor.max(end);
            while let Some(&(a, b)) = phases.peek() {
                if a >= end {
                    break;
                }
                active_ms += (end.min(b) - from.max(a)).max(0);
                if b > end {
                    break;
                }
                phases.next();
            }
        }
        active_ms
    }

    fn sample(&mut self, c: &Connection, m: &Mission, w: &Work, at: i64) -> Result<Clock> {
        self.phases(c, m, at)?;
        self.turns(c, w, at, self.audit_turns.is_none())?;
        let mut spans = Vec::with_capacity(self.finished.len() + 1);
        let live = self.append_intervals(w, at, &mut spans);
        let active_ms = self.active_ms(spans, at);
        let a = &self.activity;
        let defer = if self.invalid || self.current.invalid || self.log_seq == 0 {
            "施工计时证据不完整"
        } else if m.phase != "working" || self.since.is_none() {
            "当前不在施工阶段"
        } else if !live || w.candidate_seq != 0 || a.finishing || a.stopped {
            "施工回合未运行或正在收尾"
        } else if !a.grants.is_empty() {
            "等待工具授权"
        } else if a.retrying {
            "正在重试，等待继续施工"
        } else if !a.pending.is_empty() {
            "命令或工具仍在运行"
        } else if a
            .action
            .is_none_or(|time| time < self.since.unwrap_or(at) || at - time > RECENT_MS)
        {
            "等待新的施工动作"
        } else {
            ""
        };
        Ok(Clock {
            active_ms,
            can_add: defer.is_empty(),
            defer,
        })
    }
}

// Only the scheduler's read-only polls reuse append-only rows. The writer
// always recomputes from its own snapshot before changing a role. Never
// retain an uncommitted event, an in-memory fixture or a previous revision.
type Key = (String, String, String, u64, bool);
thread_local! {
    static POLLS: RefCell<Vec<(Key, History)>> = const { RefCell::new(Vec::new()) };
}

fn bound(m: &Mission, lead: &Work) -> bool {
    lead.id == m.lead
        && lead.mission == m.id
        && lead.duty == "lead"
        && (1..=4096).contains(&lead.rev)
}

pub(super) fn read(c: &Connection, m: &Mission, lead: &Work, at: i64) -> Result<Clock> {
    if !bound(m, lead) || at <= 0 {
        return Ok(Clock {
            active_ms: 0,
            can_add: false,
            defer: "施工者或轮次不匹配",
        });
    }
    cached(c, m, lead, at, true, |h| h.sample(c, m, lead, at))
}

fn cached<T>(
    c: &Connection,
    m: &Mission,
    w: &Work,
    at: i64,
    actions: bool,
    read: impl FnOnce(&mut History) -> Result<T>,
) -> Result<T> {
    let Some(path) = c.path().filter(|s| !s.is_empty() && c.is_autocommit()) else {
        return read(&mut History::default());
    };
    // A timing-only cursor must never consume an action that the lead's
    // separate evidence check still needs to see.
    let key = (path.to_owned(), m.id.clone(), w.id.clone(), w.rev, actions);
    POLLS.with_borrow_mut(|cache| {
        let mut h = cache
            .iter()
            .position(|(k, _)| k == &key)
            .map(|i| cache.swap_remove(i).1)
            .filter(|h| h.sampled <= at)
            .unwrap_or_default();
        let result = read(&mut h)?;
        if cache.len() == 32 {
            cache.remove(0);
        }
        cache.push((key, h));
        Ok(result)
    })
}

pub(in crate::mission) fn progress(c: &Connection, m: &Mission, w: &Work, at: i64) -> Result<bool> {
    Ok(read(c, m, w, at)?.can_add)
}

/// Working-time union of exactly the supplied formal roster. The caller
/// rebases on admission or departure. An unassigned auditor or a terminal
/// reviewer must not be added just because it has membership in this mission.
pub(in crate::mission) fn union(
    c: &Connection,
    m: &Mission,
    works: &[String],
    at: i64,
) -> Result<i64> {
    let ids: BTreeSet<_> = works.iter().collect();
    ensure!(
        ids.contains(&m.lead) && ids.len() <= 6,
        "有效工作计时须包含 A 且最多六人"
    );
    let mut spans = Vec::with_capacity(ids.len());
    let mut st = c.prepare_cached("SELECT id,status,body FROM works WHERE id=?")?;
    let mut load = |id: &str| -> Result<Work> {
        st.query_row([id], store::work_record)?
            .context("成员工作记录不完整")
    };
    for key in ids.into_iter().filter(|key| *key != &m.lead) {
        let w = load(key)?;
        ensure!(
            w.mission == m.id
                && w.parent == m.lead
                && w.duty == "builder"
                && (1..=4096).contains(&w.rev),
            "计时成员未绑定当前委托或不是常规席位"
        );
        cached(c, m, &w, at, false, |h| {
            h.turns(c, &w, at, false)?;
            h.append_intervals(&w, at, &mut spans);
            Ok(())
        })?;
    }
    // All members use the same mission timeline. Only A reads it.
    let w = load(&m.lead)?;
    ensure!(bound(m, &w), "集成人或轮次不匹配");
    cached(c, m, &w, at, false, |h| {
        h.phases(c, m, at)?;
        h.turns(c, &w, at, false)?;
        h.append_intervals(&w, at, &mut spans);
        Ok(if h.invalid { 0 } else { h.active_ms(spans, at) })
    })
}

const ITEM_LIMIT: usize = 128;

// Do not open a path supplied by an event. Absolute paths can only contribute
// their suffix below this builder's project. Reuse the host's filename policy.
fn relative_file(raw: &str, root: &str) -> Option<String> {
    let path = raw.replace('\\', "/");
    if let Some(rel) = scope::relative(path.strip_prefix("./").unwrap_or(&path)) {
        return Some(rel);
    }
    let root = root.replace('\\', "/");
    let root = root
        .strip_prefix("//?/")
        .unwrap_or(&root)
        .trim_end_matches('/');
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    if root.is_empty() || !path.get(..root.len())?.eq_ignore_ascii_case(root) {
        return None;
    }
    scope::relative(path.get(root.len()..)?.strip_prefix('/')?)
}

#[derive(Default)]
struct Audit {
    turns: usize,
    seals: u64,
    sampled: usize,
    succeeded: usize,
    failed: usize,
    operations: BTreeSet<(u64, String, String)>,
    files: BTreeSet<String>,
    samples: Vec<String>,
    partial: bool,
}

impl Audit {
    fn item(&mut self, raw: &str, turn: &Turn, rev: u64, root: &str) {
        let Ok(f) = serde_json::from_str::<Fact>(raw) else {
            self.partial = true;
            return;
        };
        if !matches!(f.payload.kind.as_str(), "commandExecution" | "fileChange") {
            return;
        }
        if !turn.matches(&f) || f.payload.truncated {
            self.partial = true;
            return;
        }
        let p = f.payload;
        let Some(id) = p.id.filter(|id| !id.is_empty()) else {
            self.partial = true;
            return;
        };
        if !self.operations.insert((rev, p.kind.clone(), id)) {
            return;
        }
        match (p.kind.as_str(), p.status.as_deref()) {
            ("commandExecution", Some("completed")) => self.succeeded += 1,
            ("commandExecution", Some("failed")) => self.failed += 1,
            ("fileChange", Some("completed")) => self.patch(raw, root),
            (_, Some("declined" | "failed")) => (),
            _ => self.partial = true,
        }
    }

    fn patch(&mut self, raw: &str, root: &str) {
        // Project only the path fields. Never collect diff text or a command.
        #[derive(Deserialize)]
        struct Patch {
            payload: Changes,
        }
        #[derive(Deserialize)]
        struct Changes {
            changes: Vec<File>,
        }
        #[derive(Deserialize)]
        struct File {
            path: String,
        }
        let Ok(patch) = serde_json::from_str::<Patch>(raw) else {
            self.partial = true;
            return;
        };
        for file in patch.payload.changes {
            let Some(path) = relative_file(&file.path, root) else {
                self.partial = true;
                continue;
            };
            if self.files.insert(path.to_lowercase())
                && self.samples.len() < 4
                && path.len() <= 160
                && path
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ".-_/".contains(ch))
            {
                self.samples.push(path);
            }
        }
    }
}

// Frozen by the caller on the first blind read. Count all starts and seals,
// but bound item bodies across revisions, newest first. Untrusted text from
// the original builder, teammates and tool streams is outside this projection.
pub(in crate::mission) fn audit_facts(c: &Connection, m: &Mission, lead: &Work) -> Result<Value> {
    ensure!(bound(m, lead), "施工者或轮次不匹配");
    let at = now();
    let mut h = History {
        audit_turns: Some(Vec::new()),
        ..Default::default()
    };
    let clock = h.sample(c, m, lead, at)?;
    let mut audit = Audit {
        partial: h.invalid || h.log_seq == 0,
        ..Default::default()
    };
    let mut seals = c.prepare_cached(
        "SELECT count(*) FROM events WHERE work=? AND rev=? AND kind='release.staged'",
    )?;
    let mut items = c.prepare_cached(
        "SELECT at,body FROM events WHERE work=? AND rev=? AND kind='item/completed'
         AND seq>? AND seq<? ORDER BY seq DESC LIMIT ?",
    )?;
    for (i, t) in h
        .audit_turns
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .rev()
    {
        let rev = i as u64 + 1;
        audit.seals += seals.query_row(params![lead.id, rev], |r| r.get::<_, u64>(0))?;
        if t.invalid
            || (rev == lead.rev
                && lead.status == "running"
                && (t.instance != lead.instance || t.thread != lead.thread || t.turn != lead.turn))
        {
            audit.partial = true;
            continue;
        }
        let Some(start) = t.start else { continue };
        audit.turns += 1;
        audit.partial |=
            t.end.is_none() && (rev != lead.rev || lead.status != "running" || t.closed);
        if audit.sampled > ITEM_LIMIT {
            continue;
        }
        let mut rows = items.query(params![
            lead.id,
            rev,
            t.start_seq,
            t.close_seq.unwrap_or(i64::MAX),
            ITEM_LIMIT + 1 - audit.sampled
        ])?;
        while let Some(row) = rows.next()? {
            audit.sampled += 1;
            if audit.sampled > ITEM_LIMIT {
                audit.partial = true;
                break;
            }
            let (Ok(time), Ok(raw)) = (row.get::<_, i64>(0), row.get_ref(1)?.as_str()) else {
                audit.partial = true;
                continue;
            };
            if time < start || time > t.end.unwrap_or(at) {
                audit.partial = true;
                continue;
            }
            audit.item(raw, &t, rev, &lead.path);
        }
    }
    Ok(
        json!({"activeMs":clock.active_ms,"builderTurns":audit.turns,"sealedVersions":audit.seals,
        "commandsSucceeded":audit.succeeded,"commandsFailed":audit.failed,
        "distinctChangedFiles":audit.files.len(),"samplePaths":audit.samples,
        "sampledItems":audit.sampled.min(ITEM_LIMIT),"itemLimit":ITEM_LIMIT,"partial":audit.partial,
        "scope":"施工时长、已开工轮数和封存次数跨轮累计。命令与文件仅统计最近 128 条施工者完成事件中的成功或失败命令及成功修改，文件按项目相对路径去重，最多列 4 个路径。partial 为真时存在截断、未绑定或不可核实的记录。文件事件不代表当前内容。"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<(Connection, Mission, Work)> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
             CREATE INDEX by_kind ON events(work,rev,kind,seq);
             CREATE TABLE mission_log(seq INTEGER PRIMARY KEY,mission TEXT,body TEXT);
             CREATE INDEX mission_events ON mission_log(mission,seq);")?;
        let m = Mission {
            id: "m".into(),
            lead: "builder".into(),
            phase: "working".into(),
            ..Default::default()
        };
        let w = Work {
            id: m.lead.clone(),
            mission: m.id.clone(),
            duty: "lead".into(),
            rev: 1,
            status: "running".into(),
            instance: "i".into(),
            thread: "th".into(),
            turn: "a".into(),
            ..Default::default()
        };
        phase(&c, 1, "working")?;
        Ok((c, m, w))
    }

    fn phase(c: &Connection, at: i64, state: &str) -> Result<()> {
        c.execute(
            "INSERT INTO mission_log(mission,body) VALUES('m',?)",
            [json!({"at":at,"phase":state}).to_string()],
        )?;
        Ok(())
    }

    fn event(c: &Connection, w: &Work, time: i64, kind: &str, data: Value) -> Result<()> {
        c.execute(
            "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
            params![w.id, w.rev, time, kind, data.to_string()],
        )?;
        Ok(())
    }

    fn signal(c: &Connection, w: &Work, time: i64, kind: &str, payload: Value) -> Result<()> {
        event(
            c,
            w,
            time,
            kind,
            json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,"payload":payload}),
        )
    }

    fn start(c: &Connection, w: &Work, time: i64) -> Result<()> {
        event(
            c,
            w,
            time - 3,
            "instance.claimed",
            json!({"phase":"starting","instance":w.instance}),
        )?;
        event(
            c,
            w,
            time - 2,
            "turn.dispatch",
            json!({"rev":w.rev,"thread":w.thread,"instance":w.instance}),
        )?;
        event(
            c,
            w,
            time - 1,
            "turn.accepted",
            json!({"thread":w.thread,"turn":w.turn}),
        )?;
        signal(c, w, time, "turn/started", json!({}))
    }

    #[test]
    fn formal_team_union_counts_parallel_turns_once_and_excludes_machine_and_pause() -> Result<()> {
        let (c, m, a) = fixture()?;
        c.execute_batch("CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,body TEXT)")?;
        let save = |w: &Work| -> Result<()> {
            c.execute(
                "INSERT OR REPLACE INTO works VALUES(?,?,?)",
                params![w.id, w.status, serde_json::to_string(w)?],
            )?;
            Ok(())
        };
        let member = |key: &str| Work {
            id: key.into(),
            duty: "builder".into(),
            parent: a.id.clone(),
            thread: format!("thread-{key}"),
            turn: format!("turn-{key}"),
            instance: format!("instance-{key}"),
            ..a.clone()
        };
        let mut b = member("B");
        let mut third = member("C");
        let outsider = member("auditor");
        start(&c, &a, 100)?;
        edit(&c, &a, 120)?;
        signal(&c, &a, 200, "turn/completed", json!({}))?;
        start(&c, &b, 150)?;
        signal(&c, &b, 250, "turn/completed", json!({}))?;
        b.rev = 2;
        b.turn = "next".into();
        b.instance = "new".into();
        start(&c, &b, 270)?;
        signal(&c, &b, 350, "turn/completed", json!({}))?;
        start(&c, &third, 280)?;
        // An unassigned auditor with its own history is deliberately omitted.
        start(&c, &outsider, 20)?;
        for w in [&a, &b, &third, &outsider] {
            save(w)?;
        }
        phase(&c, 170, "paused")?;
        phase(&c, 190, "working")?;
        phase(&c, 300, "verifying")?;
        phase(&c, 340, "working")?;
        let ids = [a.id.clone(), b.id.clone(), third.id.clone()];
        assert_eq!(union(&c, &m, &ids[..1], 400)?, 80);
        assert_eq!(union(&c, &m, &ids[..2], 400)?, 170);
        // [100,170), [190,250), [270,300), [340,400).
        assert_eq!(union(&c, &m, &ids, 400)?, 220);
        assert_eq!(union(&c, &m, &ids, 180)?, 70);
        assert!(progress(&c, &m, &a, 130)?);
        assert!(!progress(&c, &m, &a, 200)?);
        assert!(union(&c, &m, &ids[1..], 400).is_err());
        third.duty = "review".into();
        save(&third)?;
        assert!(union(&c, &m, &ids, 400).is_err());
        third.duty = "builder".into();
        third.mission = "elsewhere".into();
        save(&third)?;
        assert!(union(&c, &m, &ids, 400).is_err());
        Ok(())
    }

    fn edit(c: &Connection, w: &Work, time: i64) -> Result<()> {
        signal(
            c,
            w,
            time,
            "item/completed",
            json!({"id":"patch","type":"fileChange","status":"completed"}),
        )
    }

    #[test]
    fn counts_intersection_of_working_phases_with_union_of_builder_turns() -> Result<()> {
        let (c, m, mut w) = fixture()?;
        start(&c, &w, 100)?;
        phase(&c, 120, "paused")?;
        phase(&c, 170, "working")?;
        signal(&c, &w, 200, "turn/completed", json!({}))?;
        event(&c, &w, 201, "work.end", json!({"status":"done"}))?;
        event(
            &c,
            &w,
            202,
            "instance.claimed",
            json!({"phase":"publishing","instance":"seal"}),
        )?;
        let mut other = w.clone();
        other.id = "inspector".into();
        start(&c, &other, 50)?;
        signal(&c, &other, 270, "turn/completed", json!({}))?;
        w.rev = 2;
        w.turn = "b".into();
        w.instance = "j".into();
        start(&c, &w, 180)?;
        phase(&c, 210, "verifying")?;
        phase(&c, 220, "reviewing")?;
        phase(&c, 230, "working")?;
        phase(&c, 250, "working")?;
        // [100,120) + [170,210) + [230,300). Overlap at 180 never doubles.
        let clock = read(&c, &m, &w, 300)?;
        assert_eq!(clock.active_ms, 130);
        assert!(!clock.can_add);
        edit(&c, &w, 310)?;
        assert!(read(&c, &m, &w, 310)?.can_add);
        signal(&c, &w, 320, "turn/completed", json!({}))?;
        let sealed = read(&c, &m, &w, 90_000)?;
        assert_eq!(sealed.active_ms, 150);
        assert!(!sealed.can_add);
        Ok(())
    }

    #[test]
    fn live_actions_expire_and_cannot_cross_a_pause_retry_or_parallel_command() -> Result<()> {
        let (c, mut m, w) = fixture()?;
        let mut h = History::default();
        start(&c, &w, 10)?;
        edit(&c, &w, 15)?;
        assert!(h.sample(&c, &m, &w, 15)?.can_add);
        assert!(!h.sample(&c, &m, &w, 16 + RECENT_MS)?.can_add);
        edit(&c, &w, 40_000)?;
        assert!(h.sample(&c, &m, &w, 40_000)?.can_add);
        phase(&c, 40_001, "paused")?;
        m.phase = "paused".into();
        let paused = h.sample(&c, &m, &w, 40_050)?;
        assert_eq!(paused.active_ms, 39_991);
        assert!(!paused.can_add);
        phase(&c, 40_100, "working")?;
        m.phase = "working".into();
        assert!(!h.sample(&c, &m, &w, 40_101)?.can_add);
        edit(&c, &w, 40_102)?;
        signal(
            &c,
            &w,
            40_103,
            "error",
            json!({"willRetry":true,"turnId":w.turn}),
        )?;
        signal(
            &c,
            &w,
            40_104,
            "item/completed",
            json!({"type":"agentMessage","text":"progress"}),
        )?;
        assert!(h.sample(&c, &m, &w, 40_104)?.defer.contains("重试"));
        edit(&c, &w, 40_105)?;
        assert!(h.sample(&c, &m, &w, 40_105)?.can_add);
        for id in ["test", "lint"] {
            signal(
                &c,
                &w,
                40_106,
                "item/started",
                json!({"type":"commandExecution","id":id}),
            )?;
        }
        signal(
            &c,
            &w,
            40_107,
            "item/completed",
            json!({"type":"commandExecution","id":"lint","status":"completed"}),
        )?;
        edit(&c, &w, 40_108)?;
        assert!(!h.sample(&c, &m, &w, 40_108)?.can_add);
        signal(
            &c,
            &w,
            40_109,
            "item/completed",
            json!({"type":"commandExecution","id":"test","status":"completed"}),
        )?;
        assert!(h.sample(&c, &m, &w, 40_109)?.can_add);
        signal(
            &c,
            &w,
            40_110,
            "item/started",
            json!({"type":"agentMessage","phase":"final_answer"}),
        )?;
        assert!(!h.sample(&c, &m, &w, 40_110)?.can_add);
        Ok(())
    }

    #[test]
    fn unclassified_messages_require_a_new_action_and_final_answers_stay_closed() -> Result<()> {
        let (c, m, w) = fixture()?;
        let mut h = History::default();
        start(&c, &w, 10)?;
        for (time, kind) in [(100, "item/started"), (200, "item/completed")] {
            edit(&c, &w, time)?;
            signal(
                &c,
                &w,
                time + 1,
                kind,
                json!({"type":"agentMessage","phase":"commentary"}),
            )?;
            assert!(h.sample(&c, &m, &w, time + 1)?.can_add);
            signal(&c, &w, time + 2, kind, json!({"type":"agentMessage"}))?;
            assert!(!h.sample(&c, &m, &w, time + 2)?.can_add);
            edit(&c, &w, time + 3)?;
            assert!(h.sample(&c, &m, &w, time + 3)?.can_add);
        }
        signal(
            &c,
            &w,
            210,
            "item/completed",
            json!({"type":"agentMessage","phase":"final_answer"}),
        )?;
        edit(&c, &w, 211)?;
        assert!(!h.sample(&c, &m, &w, 211)?.can_add);
        assert!(!read(&c, &m, &w, 211)?.can_add);
        Ok(())
    }

    #[test]
    fn command_returns_require_recent_launch_in_the_current_working_phase() -> Result<()> {
        let (c, m, w) = fixture()?;
        let mut h = History::default();
        start(&c, &w, 10)?;
        let launch = |at, id: &str| {
            signal(
                &c,
                &w,
                at,
                "item/started",
                json!({"type":"commandExecution","id":id,"status":"inProgress"}),
            )
        };
        let finish = |at, id: &str| {
            signal(
                &c,
                &w,
                at,
                "item/completed",
                json!({"type":"commandExecution","id":id,"status":"completed"}),
            )
        };
        launch(500_000, "long")?;
        assert!(!h.sample(&c, &m, &w, 600_010)?.can_add);
        finish(600_020, "long")?;
        assert!(!h.sample(&c, &m, &w, 600_020)?.can_add);
        edit(&c, &w, 600_021)?;
        finish(600_022, "unknown")?;
        assert!(!h.sample(&c, &m, &w, 600_022)?.can_add);
        launch(600_030, "before pause")?;
        phase(&c, 600_031, "paused")?;
        phase(&c, 600_032, "working")?;
        finish(600_033, "before pause")?;
        assert!(!h.sample(&c, &m, &w, 600_033)?.can_add);
        launch(600_040, "before answer")?;
        signal(
            &c,
            &w,
            600_041,
            "item/started",
            json!({"type":"agentMessage","phase":null}),
        )?;
        finish(600_042, "before answer")?;
        assert!(!h.sample(&c, &m, &w, 600_042)?.can_add);
        launch(600_050, "new")?;
        finish(600_100, "new")?;
        assert!(h.sample(&c, &m, &w, 600_100)?.can_add);
        assert!(read(&c, &m, &w, 600_100)?.can_add);
        assert!(!h.sample(&c, &m, &w, 600_051 + RECENT_MS)?.can_add);
        Ok(())
    }

    #[test]
    fn requires_current_instance_and_turn_and_respects_admission_and_cancel() -> Result<()> {
        let (c, m, w) = fixture()?;
        start(&c, &w, 100)?;
        let mut wrong = w.clone();
        wrong.instance = "old".into();
        edit(&c, &wrong, 101)?;
        assert!(!read(&c, &m, &w, 103)?.can_add);
        assert_eq!(read(&c, &m, &wrong, 103)?.active_ms, 0);
        wrong = w.clone();
        wrong.turn = "old".into();
        edit(&c, &wrong, 104)?;
        assert!(!read(&c, &m, &w, 105)?.can_add);
        edit(&c, &w, 106)?;
        assert!(read(&c, &m, &w, 106)?.can_add);
        event(
            &c,
            &w,
            107,
            "guard.request",
            json!({"instance":w.instance,"turn":w.turn,"span":7}),
        )?;
        assert!(read(&c, &m, &w, 108)?.defer.contains("授权"));
        event(
            &c,
            &w,
            109,
            "guard.decision",
            json!({"instance":w.instance,"span":7}),
        )?;
        assert!(!read(&c, &m, &w, 110)?.can_add);
        edit(&c, &w, 111)?;
        assert!(read(&c, &m, &w, 112)?.can_add);
        event(
            &c,
            &w,
            113,
            "control.queued",
            json!({"kind":"cancel","target":w.turn}),
        )?;
        assert!(!read(&c, &m, &w, 114)?.can_add);
        Ok(())
    }

    #[test]
    fn interrupted_or_unbound_turns_cannot_extend_a_later_revision() -> Result<()> {
        let (c, m, mut w) = fixture()?;
        start(&c, &w, 10)?;
        event(&c, &w, 90, "work.error", json!({"status":"unknown"}))?;
        w.status = "unknown".into();
        assert_eq!(read(&c, &m, &w, 120)?.active_ms, 0);
        w.rev = 2;
        w.turn = "b".into();
        w.status = "running".into();
        signal(&c, &w, 200, "turn/started", json!({}))?;
        edit(&c, &w, 220)?;
        signal(&c, &w, 300, "turn/completed", json!({}))?;
        assert_eq!(read(&c, &m, &w, 400)?.active_ms, 0);
        w.rev = 3;
        w.turn = "c".into();
        w.instance = "new".into();
        start(&c, &w, 500)?;
        edit(&c, &w, 510)?;
        let resumed = read(&c, &m, &w, 520)?;
        assert_eq!(resumed.active_ms, 20);
        assert!(resumed.can_add);
        Ok(())
    }

    #[test]
    fn blind_audit_exposes_only_bound_counts_and_safe_relative_paths() -> Result<()> {
        let (c, m, mut w) = fixture()?;
        w.path = r"C:\private_root\project".into();
        w.plan = "private_plan".into();
        start(&c, &w, 10)?;
        let success = json!({"type":"commandExecution","id":"cmd","status":"completed",
            "command":"private_command","aggregatedOutput":"private_output"});
        signal(&c, &w, 11, "item/completed", success.clone())?;
        signal(&c, &w, 12, "item/completed", success.clone())?;
        signal(
            &c,
            &w,
            13,
            "item/completed",
            json!({"type":"agentMessage","text":"private_advice"}),
        )?;
        signal(
            &c,
            &w,
            14,
            "item/completed",
            json!({"type":"fileChange","id":"p","status":"completed",
            "changes":[{"path":r"C:\private_root\project\src\main.rs","diff":"private_diff"},
                {"path":"d:/private_external.txt"},{"path":"../private_escape"},
                {"path":r"C:\private_root\project2\private_sibling"},{"path":".env"}]}),
        )?;
        signal(&c, &w, 20, "turn/completed", json!({}))?;
        event(
            &c,
            &w,
            21,
            "release.staged",
            json!({"path":"private_release"}),
        )?;
        w.rev = 2;
        w.turn = "b".into();
        w.instance = "j".into();
        start(&c, &w, 30)?;
        signal(
            &c,
            &w,
            31,
            "item/completed",
            json!({"type":"commandExecution","id":"cmd","status":"failed"}),
        )?;
        signal(
            &c,
            &w,
            32,
            "item/completed",
            json!({"type":"fileChange","id":"p","status":"completed",
            "changes":[{"path":"src/util.rs"},{"path":"./src/MAIN.rs"}]}),
        )?;
        let mut foreign = w.clone();
        foreign.instance = "old".into();
        signal(&c, &foreign, 33, "item/completed", success.clone())?;
        signal(&c, &w, 50, "turn/completed", json!({}))?;
        signal(&c, &w, 51, "item/completed", success)?;
        let facts = audit_facts(&c, &m, &w)?;
        assert_eq!(facts["builderTurns"], 2);
        assert_eq!(facts["activeMs"], 30);
        assert_eq!(facts["sealedVersions"], 1);
        assert_eq!(facts["commandsSucceeded"], 1);
        assert_eq!(facts["commandsFailed"], 1);
        assert_eq!(facts["distinctChangedFiles"], 2);
        assert_eq!(facts["samplePaths"], json!(["src/util.rs", "src/MAIN.rs"]));
        assert_eq!(facts["partial"], true);
        assert!(!facts.to_string().contains("private_"));
        w.duty = "consult".into();
        assert!(audit_facts(&c, &m, &w).is_err());
        Ok(())
    }

    #[test]
    fn blind_audit_bounds_item_scan_but_counts_older_turns_and_seals() -> Result<()> {
        let (c, m, mut w) = fixture()?;
        start(&c, &w, 10)?;
        signal(
            &c,
            &w,
            11,
            "item/completed",
            json!({"type":"commandExecution","id":"old","status":"failed"}),
        )?;
        signal(&c, &w, 20, "turn/completed", json!({}))?;
        event(&c, &w, 21, "release.staged", json!({}))?;
        w.rev = 2;
        w.turn = "new".into();
        w.instance = "j".into();
        start(&c, &w, 30)?;
        for i in 0..ITEM_LIMIT {
            signal(
                &c,
                &w,
                31 + i as i64,
                "item/completed",
                json!({"type":"commandExecution","id":i.to_string(),"status":"completed"}),
            )?;
        }
        signal(&c, &w, 300, "turn/completed", json!({}))?;
        let facts = audit_facts(&c, &m, &w)?;
        assert_eq!(facts["sampledItems"], ITEM_LIMIT);
        assert_eq!(facts["commandsSucceeded"], ITEM_LIMIT);
        assert_eq!(facts["commandsFailed"], 0);
        assert_eq!(facts["partial"], true);
        assert_eq!(facts["builderTurns"], 2);
        assert_eq!(facts["sealedVersions"], 1);
        assert_eq!(facts["activeMs"], 280);
        Ok(())
    }
}
