//! A revision may be reserved long before a role is allowed to run.
//! Match driver facts within one Work, revision, instance, thread and turn.
use super::*;
mod trace;
pub(super) use trace::Trace;

#[derive(Default)]
struct Marks {
    instance: String,
    thread: String,
    turn: String,
    claim: Option<i64>,
    start: Option<i64>,
    complete: Option<i64>,
    end: Option<i64>,
    notices: Vec<i64>,
    ambiguous: bool,
}

impl Marks {
    fn read(c: &Connection, w: &Work, rev: u64, l: &Ledger) -> Result<Self> {
        // The work/revision/kind index avoids scanning output deltas.
        let mut st=c.prepare_cached("SELECT at,kind,CASE WHEN kind='work.end' THEN '{}' ELSE body END
            FROM events WHERE work=? AND rev=? AND kind IN
            ('instance.claimed','turn.dispatch','turn.accepted','turn/started','turn/completed','error','work.end')
            ORDER BY seq LIMIT 4097")?;
        let mut rows = st.query(params![w.id, rev])?;
        let mut t = Self::default();
        let mut last = l.start;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            n += 1;
            let Ok(at) = row.get::<_, i64>(0) else {
                t.ambiguous = true;
                break;
            };
            if at > l.end {
                continue;
            }
            if at < last || n > 4096 {
                t.ambiguous = true;
                break;
            }
            last = at;
            let Some(body) = row
                .get_ref(2)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            else {
                t.ambiguous = true;
                break;
            };
            let k = row.get_ref(1)?.as_str().unwrap_or_default();
            let instance = text(&body, "instance");
            let thread = text(&body, "thread");
            let turn = text(&body, "turn");
            if t.end.is_some() && !(k == "instance.claimed" && body["phase"] == "publishing") {
                t.ambiguous = true;
                break;
            }
            match k {
                "instance.claimed" if body["phase"] != "starting" => continue,
                "instance.claimed" if !instance.is_empty() && t.claim.is_none() => {
                    t.instance = instance.into();
                    t.claim = Some(at)
                }
                "turn.dispatch"
                    if instance == t.instance
                        && t.claim.is_some()
                        && body["rev"] == rev
                        && t.thread.is_empty()
                        && !thread.is_empty() =>
                {
                    t.thread = thread.into()
                }
                "turn.accepted"
                    if !thread.is_empty()
                        && thread == t.thread
                        && !turn.is_empty()
                        && (t.turn.is_empty() || turn == t.turn) =>
                {
                    t.turn = turn.into()
                }
                "turn/started"
                    if t.claim.is_some()
                        && !thread.is_empty()
                        && thread == t.thread
                        && instance == t.instance
                        && !turn.is_empty()
                        && (t.turn.is_empty() || turn == t.turn)
                        && t.start.is_none() =>
                {
                    // The driver also accepts the start before the RPC reply.
                    t.turn = turn.into();
                    t.start = Some(at)
                }
                "turn/completed"
                    if t.start.is_some()
                        && t.complete.is_none()
                        && instance == t.instance
                        && thread == t.thread
                        && turn == t.turn =>
                {
                    t.complete = Some(at)
                }
                "error" => {
                    let p = &body["payload"];
                    if p["willRetry"] == true
                        && t.start.is_some()
                        && t.complete.is_none()
                        && instance == t.instance
                        && thread == t.thread
                        && turn == t.turn
                        && p["turnId"] == turn
                        && p.get("threadId").is_none_or(|id| id == thread)
                    {
                        t.notices.push(at);
                    }
                }
                "work.end" if t.claim.is_some() && t.end.is_none() => t.end = Some(at),
                _ => {
                    t.ambiguous = true;
                    break;
                }
            }
        }
        Ok(t)
    }
}

pub(super) fn collect(c: &Connection, m: &Mission, l: &mut Ledger, a: &mut Activity) -> Result<()> {
    let mut keys: BTreeSet<_> = l.gates.keys().cloned().collect();
    for key in [&m.lead, &m.consult, &m.reviewer] {
        if !key.is_empty() {
            keys.insert(key.clone());
        }
    }
    let mut st = c.prepare("SELECT work FROM mission_participants WHERE mission=?")?;
    for key in st.query_map([&m.id], |r| r.get::<_, String>(0))? {
        keys.insert(key?);
    }
    for key in keys {
        let Some(w) = store::available(c, &key)?.filter(|w| {
            w.mission == m.id
                && match w.duty.as_str() {
                    "lead" => w.id == m.lead,
                    "review" | "consult" | "controller" | "inspector" | "builder" => {
                        w.parent == m.lead && w.id != m.lead
                    }
                    _ => false,
                }
        }) else {
            l.partial = true;
            continue;
        };
        if w.rev > 4096
            || l.gates
                .get(&key)
                .is_some_and(|g| g.keys().any(|&rev| rev > w.rev))
        {
            l.partial = true;
            continue;
        }
        for rev in 1..=w.rev {
            let t = Marks::read(c, &w, rev, l)?;
            let gate = l.gates.get(&key).and_then(|g| g.get(&rev)).copied();
            if gate.is_none() && t.claim.is_none() && !t.ambiguous {
                continue;
            }
            if t.ambiguous {
                l.partial = true;
                continue;
            }
            let current = w.rev == rev && !matches!(m.phase.as_str(), "cancelled" | "delivered");
            let live = current
                && matches!(w.status.as_str(), "running" | "starting" | "stopping")
                && w.instance == t.instance
                && (t.turn.is_empty() || w.turn == t.turn);
            let queued = t
                .claim
                .or_else(|| (current && w.status == "queued").then_some(l.end));
            let queue_ms = match (gate, queued) {
                (Some(from), Some(to)) if to >= from => {
                    let phase = if w.duty == "review" {
                        "reviewing"
                    } else {
                        "working"
                    };
                    let mut ms = 0;
                    for p in l
                        .phases
                        .iter()
                        .filter(|p| p.kind == phase && p.overlap(from, to) > 0)
                    {
                        ms += a.add("queued", from.max(p.start), to.min(p.end));
                    }
                    Some(ms)
                }
                _ => None,
            };
            if queue_ms.is_none() && (t.claim.is_some() || m.phase != "cancelled") {
                l.partial = true
            }
            let until = live.then_some(l.end);
            t.trace(c, &w, rev, until, a)?;
            let setup = t
                .claim
                .zip(t.start.or(until))
                .map(|(s, e)| a.add("starting", s, e));
            let run = t
                .start
                .zip(t.complete.or(until))
                .map(|(s, e)| a.add("running", s, e));
            let finish = t
                .complete
                .zip(t.end.or(until))
                .map(|(s, e)| a.add("finishing", s, e));
            if t.claim.is_some()
                && (setup.is_none()
                    || (t.start.is_some() && run.is_none())
                    || (t.complete.is_some() && finish.is_none()))
            {
                l.partial = true;
            }
            if w.duty == "lead" {
                for q in &mut l.questions {
                    if q.source == "lead"
                        && q.rev == rev
                        && let Some((s, e)) = t
                            .complete
                            .zip(q.decision_at)
                            .filter(|(s, e)| q.asked_at <= *s && s <= e)
                    {
                        q.after_turn_ms = Some(e - s);
                    }
                }
            }
            let role = a.roles.entry(w.duty.clone()).or_default();
            role.turns += u64::from(t.start.is_some());
            role.retry_notices += t.notices.len() as u64;
            role.queued_ms += queue_ms.unwrap_or_default();
            role.setup_ms += setup.unwrap_or_default();
            role.run_ms += run.unwrap_or_default();
            role.finish_ms += finish.unwrap_or_default();
            a.timeline
                .push(json!({"work":key,"role":w.duty,"rev":rev,"eligibleAt":gate,
                "claimedAt":t.claim,"startedAt":t.start,"completedAt":t.complete,"endedAt":t.end,
                "queuedMs":queue_ms,"setupMs":setup,"runMs":run,"finishMs":finish,
                "retryNotices":t.notices.len(),"live":live}));
        }
    }
    Ok(())
}
