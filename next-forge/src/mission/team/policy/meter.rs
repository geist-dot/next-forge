//! Second-generation staffing clock. Use the host's receipt time on both
//! streams, never a mixture of provider sourceTime and local event times.
//! All intervals are [start, end). Waiting only subtracts from that worker.
use super::*;
use std::{cell::RefCell, collections::BTreeSet};
mod turn;
use turn::{Fact, Turn};
#[cfg(test)]
mod tests;

type Span = (i64, i64);

fn merge(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_unstable();
    let mut result: Vec<Span> = Vec::new();
    for (a, b) in spans {
        if b <= a {
            continue;
        }
        if let Some(last) = result.last_mut().filter(|last| a <= last.1) {
            last.1 = last.1.max(b);
        } else {
            result.push((a, b));
        }
    }
    result
}

// Both inputs have already been coalesced. The same operation removes a
// worker's own waits, the team's paused phases and overlapping wait labels.
fn minus(spans: &[Span], exclusions: &[Span]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut i = 0;
    for &(mut a, b) in spans {
        while i < exclusions.len() && exclusions[i].0 < b {
            let (from, to) = exclusions[i];
            if from > a {
                out.push((a, from));
            }
            a = a.max(to);
            if a >= b {
                break;
            }
            i += 1;
        }
        if a < b {
            out.push((a, b));
        }
    }
    out
}

fn length(spans: &[Span]) -> i64 {
    spans.iter().map(|&(a, b)| b - a).sum()
}

#[derive(Default)]
struct View {
    actions: Vec<Span>,
    exclusions: Vec<Span>,
    waits: Vec<(&'static str, i64, i64)>,
    issues: Vec<(&'static str, i64, i64)>,
    live: bool,
}

impl View {
    fn wait(&mut self, reason: &'static str, from: i64, to: i64) {
        if to > from {
            self.waits.push((reason, from, to));
        }
    }

    fn exclude(&mut self, reason: &'static str, from: i64, to: i64) {
        self.wait(reason, from, to);
        self.exclusions.push((from, to));
    }
}

#[derive(Default)]
struct Worker {
    seq: i64,
    turns: BTreeMap<u64, Turn>,
}

impl Worker {
    fn sample(&mut self, c: &Connection, w: &Work, at: i64) -> Result<View> {
        // The feed index starts at the last processed seq, including late
        // records for older revisions. Never request stream deltas or diffs.
        let tail: i64 = c
            .prepare_cached("SELECT coalesce(max(seq),0) FROM events WHERE work=?")?
            .query_row([&w.id], |row| row.get(0))?;
        let mut pending = false;
        let mut snapshot: Option<BTreeMap<u64, Turn>> = None;
        let mut st = c.prepare_cached(
            "SELECT seq,rev,at,kind,body FROM events WHERE work=? AND seq>? AND kind IN
             ('instance.claimed','turn.dispatch','turn.accepted','turn/started','turn/completed',
              'work.end','work.error','core.gap','core.response','core.request_encoded',
              'core.stream_returned','item/started','item/completed','error','control.queued',
              'guard.request','guard.decision','process.limit') ORDER BY seq",
        )?;
        let mut rows = st.query(params![w.id, self.seq])?;
        let mut future = BTreeSet::new();
        while let Some(row) = rows.next()? {
            let rev: u64 = row.get(1)?;
            let time: i64 = row.get(2)?;
            if time > at {
                pending = true;
                // At a historical cut the Work may have advanced since the
                // active turn. Use its matching future end only as evidence
                // that the turn was alive, never for the duration.
                if let Some(t) = snapshot.as_ref().unwrap_or(&self.turns).get(&rev)
                    && row.get_ref(3)?.as_str().ok() == Some("turn/completed")
                    && let Some(f) = fact(row)
                    && t.matches(&f)
                {
                    future.insert(rev);
                }
                continue;
            }
            // A buffered driver record with an earlier capture time can
            // follow a future monitor receipt. Keep it for this sample, but
            // leave the persisted cursor before the first deferred row so
            // the next poll cannot skip that monitor receipt.
            let turns = if pending {
                snapshot.get_or_insert_with(|| self.turns.clone())
            } else {
                self.seq = row.get(0)?;
                &mut self.turns
            };
            let t = turns.entry(rev).or_default();
            let kind = row.get_ref(3)?.as_str().unwrap_or_default();
            if rev == 0 || rev > w.rev {
                t.doubt("revision", time);
            } else if let Some(f) = fact(row) {
                t.observe(rev, time, kind, f);
            } else {
                t.doubt("invalidEvent", time);
            }
        }
        // Do not rescan a long command's output deltas on every tick.
        if !pending {
            self.seq = tail;
        }
        let mut view = View::default();
        for (&rev, t) in snapshot.as_ref().unwrap_or(&self.turns) {
            t.project(&mut view, w, rev, at, future.contains(&rev));
        }
        Ok(view)
    }
}

fn fact(row: &rusqlite::Row<'_>) -> Option<Fact> {
    serde_json::from_str(row.get_ref(4).ok()?.as_str().ok()?).ok()
}

#[derive(Default)]
struct Ledger {
    seq: i64,
    last: i64,
    begin: Option<i64>,
    stop: Option<i64>,
    paused: Option<(String, i64)>,
    pauses: Vec<(String, i64, i64)>,
    question: Option<i64>,
    questions: Vec<Span>,
    issue: Option<i64>,
    workers: BTreeMap<String, Worker>,
    sampled: i64,
}

impl Ledger {
    fn phases(&mut self, c: &Connection, m: &Mission, at: i64) -> Result<()> {
        #[derive(Deserialize)]
        struct Entry {
            at: i64,
            phase: String,
            #[serde(default)]
            event: String,
        }
        let mut st = c.prepare_cached(
            "SELECT seq,body FROM mission_log WHERE mission=? AND seq>? ORDER BY seq",
        )?;
        let mut rows = st.query(params![m.id, self.seq])?;
        while let Some(row) = rows.next()? {
            let Some(e) = row
                .get_ref(1)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str::<Entry>(s).ok())
            else {
                self.issue.get_or_insert(self.last);
                break;
            };
            if e.at > at {
                break;
            }
            if e.at < self.last || e.phase.is_empty() {
                self.issue.get_or_insert(self.last);
                break;
            }
            self.seq = row.get(0)?;
            self.last = e.at;
            if e.event == "question" {
                self.question.get_or_insert(e.at);
            } else if matches!(e.event.as_str(), "answer" | "working" | "rework_decision")
                && let Some(s) = self.question.take()
            {
                self.questions.push((s, e.at));
            }
            if matches!(e.phase.as_str(), "delivered" | "cancelled") {
                self.stop.get_or_insert(e.at);
            }
            if e.phase == "working" {
                self.begin.get_or_insert(e.at);
            }
            let state = if e.event == "team.sealed" {
                "sealed"
            } else if e.phase == "working"
                && e.event != "working"
                && self.paused.as_ref().is_some_and(|p| p.0 == "sealed")
            {
                "sealed"
            } else {
                e.phase.as_str()
            };
            if self.paused.as_ref().is_some_and(|p| p.0 != state)
                && let Some((reason, s)) = self.paused.take()
            {
                self.pauses.push((reason, s, e.at));
            }
            if state != "working" && self.paused.is_none() {
                self.paused = Some((state.to_owned(), e.at));
            }
        }
        Ok(())
    }

    fn sample(
        &mut self,
        c: &Connection,
        m: &Mission,
        works: &[String],
        at: i64,
        detail: bool,
    ) -> Result<(i64, bool, Value)> {
        let ids: BTreeSet<_> = works.iter().collect();
        ensure!(
            ids.contains(&m.lead) && ids.len() <= 6,
            "团队计时须含集成人且至多六名正式成员"
        );
        self.phases(c, m, at)?;
        self.sampled = at;
        let end = self.stop.unwrap_or(at).min(at);
        let begin = self.begin.unwrap_or(end).min(end);
        let mut paused = vec![(0, begin)];
        let mut waits = Vec::new();
        let mut members = Vec::new();
        let mut intervals = Vec::new();
        let mut partial = self.issue.is_some() || self.seq == 0;
        let mut live = false;
        for (reason, a, b) in self
            .pauses
            .iter()
            .map(|(s, a, b)| (s, *a, *b))
            .chain(self.paused.as_ref().map(|(s, a)| (s, *a, end)))
        {
            let (a, b) = (a.max(begin), b.min(end));
            if b > a {
                paused.push((a, b));
                if detail {
                    waits.push(json!([reason, a, b]));
                }
            }
        }
        if let Some(s) = self.issue {
            paused.push((s, end));
            if detail {
                waits.push(json!(["unverifiedPhase", s, end]));
            }
        }
        for id in ids {
            let w = store::load(c, id)?;
            let lead = id == &m.lead;
            ensure!(
                w.mission == m.id
                    && (1..=4096).contains(&w.rev)
                    && (if lead {
                        w.duty == "lead"
                    } else {
                        w.parent == m.lead && w.duty == "builder"
                    }),
                "计时成员与委托不一致"
            );
            let mut v = self
                .workers
                .entry(id.clone())
                .or_default()
                .sample(c, &w, end)?;
            if lead {
                for (a, b) in self
                    .questions
                    .iter()
                    .copied()
                    .chain(self.question.map(|s| (s, end)))
                {
                    v.exclude("answer", a, b);
                }
                v.live &= self.question.is_none();
            }
            v.exclusions.extend_from_slice(&paused);
            let active = minus(&merge(v.actions), &merge(v.exclusions));
            partial |= !v.issues.is_empty();
            live |= v.live && self.paused.is_none() && self.begin.is_some() && self.issue.is_none();
            if detail {
                members.push(
                    json!({"work":id,"activeMs":length(&active),"intervals":active,
                    "waits":v.waits,"issues":v.issues}),
                );
            }
            intervals.extend(active);
        }
        let intervals = merge(intervals);
        let ms = length(&intervals);
        let report = if detail {
            json!({"activeMs":ms,"wallMs":end-begin,"startedAt":self.begin,"asOf":end,
                "partial":partial,"live":live,"intervals":intervals,"members":members,
                "idle":minus(&[(begin,end)],&intervals),"waits":waits})
        } else {
            Value::Null
        };
        Ok((ms, partial, report))
    }
}

// Reuse only committed append-only records. A writer recomputes from its
// transaction so a rollback can never leak temporary decisions to another poll.
thread_local! {
    static POLLS: RefCell<Vec<((String,String),Ledger)>> = const { RefCell::new(Vec::new()) };
}

fn read(
    c: &Connection,
    m: &Mission,
    works: &[String],
    at: i64,
    detail: bool,
) -> Result<(i64, bool, Value)> {
    let Some(path) = c.path().filter(|s| !s.is_empty() && c.is_autocommit()) else {
        return Ledger::default().sample(c, m, works, at, detail);
    };
    let key = (path.to_owned(), m.id.clone());
    POLLS.with_borrow_mut(|entries| {
        let mut h = entries
            .iter()
            .position(|(k, _)| k == &key)
            .map(|i| entries.swap_remove(i).1)
            .filter(|h| h.sampled <= at)
            .unwrap_or_default();
        // Without one snapshot a newly claimed revision could appear in
        // events after the Work read and permanently poison the cursor.
        let snapshot = c.unchecked_transaction()?;
        let result = h.sample(&snapshot, m, works, at, detail)?;
        snapshot.commit()?;
        if entries.len() >= 12 {
            entries.remove(0);
        }
        entries.push((key, h));
        Ok(result)
    })
}

pub(in crate::mission::team) fn effective(
    c: &Connection,
    m: &Mission,
    works: &[String],
    at: i64,
) -> Result<(i64, bool)> {
    let (ms, partial, _) = read(c, m, works, at, false)?;
    Ok((ms, partial))
}

pub(in crate::mission::team) fn timing(
    c: &Connection,
    m: &Mission,
    works: &[String],
    at: i64,
) -> Result<Value> {
    Ok(read(c, m, works, at, true)?.2)
}
