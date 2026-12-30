//! Inspect sealed files before taking the writer lock. Re-evaluate admission
//! and bind the result to the same approval under the lock that records the claim.
//! An immutable queue ticket, never the last UI edit, determines FIFO order.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::Context;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
mod changes;
#[cfg(test)]
mod join_tests;
#[cfg(test)]
mod work_record_tests;

// Only new admissions advance the counter. In the queued lane at most 63 later
// tickets can pass a ready job, even at the largest priority gap (-2 to +2).
const TICKETS_PER_LEVEL: i128 = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    #[serde(rename = "id")]
    pub wait_for: String,
    #[serde(rename = "rev")]
    pub wait_rev: u64,
    #[serde(default, rename = "requiresRelease", skip_serializing_if = "is_false")]
    requires_release: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: String,
    rev: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub ticket: i64,
    pub priority: i64,
    pub held: bool,
    pub group: String,
    pub wait_for: String,
    pub wait_rev: u64,
    // Remember the requirement, never the approval. Old tickets omit this
    // field and still consult the parent's current records on every pass.
    #[serde(skip_serializing_if = "is_false")]
    pub wait_requires_release: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<Wait>,
    pub time_limit_ms: u64,
    pub memory_mib: u64,
    #[serde(rename = "archiveMiB")]
    pub archive_mib: u64,
}
fn is_false(value: &bool) -> bool {
    !*value
}

impl Policy {
    // Keep single waits in their original representation, including on edits.
    pub fn inputs(&self) -> Vec<Wait> {
        let mut inputs = self.waits.clone();
        if !self.wait_for.is_empty() {
            inputs.push(Wait {
                wait_for: self.wait_for.clone(),
                wait_rev: self.wait_rev,
                requires_release: self.wait_requires_release,
            });
        }
        inputs
    }

    pub fn targets(&self) -> Value {
        Value::Array(
            self.inputs()
                .iter()
                .map(|w| json!({"id":w.wait_for,"rev":w.wait_rev}))
                .collect(),
        )
    }

    fn set_inputs(&mut self, mut inputs: Vec<Wait>) {
        self.wait_for.clear();
        self.wait_rev = 0;
        self.wait_requires_release = false;
        if inputs.len() == 1 {
            let wait = inputs.pop().unwrap();
            self.wait_for = wait.wait_for;
            self.wait_rev = wait.wait_rev;
            self.wait_requires_release = wait.requires_release;
        }
        self.waits = inputs;
    }
}

fn requested(q: &Value) -> Result<Option<Vec<Target>>> {
    if let Some(value) = q.get("waits") {
        ensure!(
            q.get("waitFor").is_none() && q.get("waitRev").is_none(),
            "不能混用两种前置格式"
        );
        let items = value.as_array().context("waits 需要数组")?;
        return items
            .iter()
            .map(|item| {
                ensure!(item.is_object(), "每项前置需要工作编号和轮次");
                serde_json::from_value(item.clone()).context("每项前置只能填写 id 和 rev")
            })
            .collect::<Result<Vec<_>>>()
            .map(Some);
    }
    if let Some(value) = q.get("waitFor") {
        let key = value.as_str().context("等待目标需要工作编号")?;
        return Ok(Some(if key.is_empty() {
            Vec::new()
        } else {
            vec![Target {
                id: key.into(),
                rev: q["waitRev"].as_u64().context("缺少前置轮次")?,
            }]
        }));
    }
    ensure!(q.get("waitRev").is_none(), "缺少等待目标");
    Ok(None)
}

// Walk every queued branch. Visiting the same ancestor via two paths is
// legal. Only a back edge to the active path closes a cycle.
fn validate_graph(c: &Connection, child: &str, targets: &[Target]) -> Result<()> {
    let mut path = HashSet::from([child.to_owned()]);
    let mut done = HashSet::new();
    let mut stack: Vec<_> = targets.iter().map(|t| (t.id.clone(), false)).collect();
    while let Some((key, exiting)) = stack.pop() {
        if exiting {
            path.remove(&key);
            done.insert(key);
        } else if !done.contains(&key) {
            ensure!(path.insert(key.clone()), "循环等待 · {key}");
            let parent = store::load(c, &key)?;
            ensure!(parent.id == key, "前置工作编号不一致");
            stack.push((key, true));
            if parent.status == "queued" {
                stack.extend(
                    parent
                        .schedule
                        .inputs()
                        .into_iter()
                        .map(|w| (w.wait_for, false)),
                );
            }
        }
    }
    Ok(())
}

pub fn configure(c: &Connection, w: &mut Work, q: &Value, new: bool) -> Result<()> {
    ensure!(w.status == "queued", "只能调整尚未派发的工作");
    let mut p = w.schedule.clone();
    if let Some(expected) = q.get("expectedWaits") {
        ensure!(!new && *expected == p.targets(), "前置已被修改，请重新核对");
    }
    let targets = requested(q)?;
    if new {
        p.held = false;
        // Raw output retention always requires a new opt-in on follow.
        p.archive_mib = 0;
        p.set_inputs(Vec::new());
        // Seed once above all legacy tickets, then ignore unrelated output volume.
        p.ticket = c.query_row(
            "INSERT INTO dispatch_counter(id,ticket) VALUES(1,(SELECT coalesce(max(seq),0)+1 FROM events))
             ON CONFLICT(id) DO UPDATE SET ticket=ticket+1 RETURNING ticket",
            [], |r| r.get(0))?;
    }
    if let Some(v) = q.get("priority") {
        p.priority = v
            .as_i64()
            .filter(|n| (-2..=2).contains(n))
            .context("优先级应在 -2 至 2 之间")?;
    }
    if let Some(v) = q.get("held") {
        p.held = v.as_bool().context("请指定暂缓状态")?;
    }
    if let Some(v) = q.get("group") {
        p.group = v.as_str().context("独占组需要文本")?.trim().to_owned();
        ensure!(p.group.len() <= 128, "独占组过长");
    }
    if let Some(v) = q.get("archiveMiB") {
        p.archive_mib = v
            .as_u64()
            .filter(|&n| n <= forge_observer::archive::MAX_MIB)
            .context("归档预算应为 0 至 16384 MiB")?;
        ensure!(
            p.archive_mib == 0 || q["retainRaw"] == true,
            "请明确确认保留未脱敏的命令输出"
        );
    }
    if let Some(v) = q.get("timeLimitMs") {
        p.time_limit_ms = v
            .as_u64()
            .filter(|n| *n == 0 || (1000..=604800000).contains(n))
            .context("运行时限为 0 或 1 秒到 7 天")?;
    }
    if let Some(v) = q.get("memoryMiB") {
        p.memory_mib = v
            .as_u64()
            .filter(|n| *n == 0 || (256..=1048576).contains(n))
            .context("内存上限为 0 或 256 至 1048576 MiB")?;
    }
    if let Some(targets) = targets {
        let mut ids = HashSet::new();
        for t in &targets {
            ensure!(
                !t.id.trim().is_empty() && t.rev > 0,
                "前置需要编号和正整数轮次"
            );
            ensure!(t.id != w.id, "不能等待自身");
            ensure!(ids.insert(t.id.as_str()), "重复的前置工作 · {}", t.id);
        }
        validate_graph(c, &w.id, &targets)?;
        let parents = parents(c, &ids)?;
        let mut required = HashSet::new();
        if !new && !targets.is_empty() {
            let mut bound = p.inputs();
            bound.extend(targets.iter().map(|t| Wait {
                wait_for: t.id.clone(),
                wait_rev: t.rev,
                requires_release: false,
            }));
            remember(c, w, &bound, &mut required)?;
        }
        let mut inputs = Vec::new();
        for t in targets {
            let parent = parents
                .valid
                .get(&t.id)
                .context("前置工作不存在或记录损坏")?;
            ensure!(parent.rev == t.rev, "依赖轮次已变化 · {}", t.id);
            inputs.push(Wait {
                requires_release: parent.contract
                    || parent.missing_lead
                    || required.contains(&(t.id.clone(), t.rev)),
                wait_for: t.id,
                wait_rev: t.rev,
            });
        }
        p.set_inputs(inputs);
    }
    let mut event = json!(p);
    // An older host silently drops unknown fields on INSERT OR REPLACE.
    // Mark intentional transitions to zero or one wait in the same transaction
    // so protect_queued_waits can distinguish them from a lossy rewrite.
    if !w.schedule.waits.is_empty() && p.waits.is_empty() {
        event["waits"] = json!([]);
    }
    store::record(c, w, "dispatch.policy", event)?;
    w.schedule = p;
    if new {
        w.approved_inputs.clear();
    }
    Ok(())
}
struct Parent {
    status: String,
    rev: u64,
    contract: bool,
    missing_lead: bool,
    mission: String,
}

#[derive(Default)]
struct Parents {
    valid: HashMap<String, Parent>,
    invalid: HashMap<String, &'static str>,
}

type Rosters = HashMap<String, Option<mission::Roster>>;

#[derive(Clone, Copy)]
enum Gate {
    Ready,
    Verify,
    Blocked(&'static str),
}

struct Input {
    wait: Wait,
    status: String,
    current_rev: Option<u64>,
    managed: bool,
    gate: Gate,
}

impl Input {
    fn resolve(wait: Wait, parents: &Parents, rosters: &Rosters) -> Self {
        use Gate::*;
        let parent = parents.valid.get(&wait.wait_for);
        let gate = match parent {
            None => Blocked(
                parents
                    .invalid
                    .get(&wait.wait_for)
                    .copied()
                    .unwrap_or("stale"),
            ),
            Some(p) if p.rev != wait.wait_rev => Blocked("stale"),
            Some(p) => match p.status.as_str() {
                "released" if p.missing_lead => Blocked("invalid_release"),
                // Released contracts still require check_delivery, including
                // its approval, mission, and attachment checks.
                "released" if p.contract => Verify,
                _ if matches!(rosters.get(&p.mission), Some(None)) => Blocked("invalid_mission"),
                "done" if p.contract || p.missing_lead => Blocked("waiting"),
                "done" | "released" => Ready,
                "failed" | "unknown" | "stopped" => Blocked("blocked"),
                _ => Blocked("waiting"),
            },
        };
        Self {
            wait,
            status: parent.map_or_else(String::new, |p| p.status.clone()),
            current_rev: parent.map(|p| p.rev),
            managed: parent.is_some_and(|p| !p.mission.is_empty()),
            gate,
        }
    }
}

struct Candidate {
    work: Work,
    inputs: Vec<Input>,
    blocked: &'static str,
}

fn blocked(w: &Work, inputs: &[Input], paused: bool, busy: &HashSet<&str>) -> &'static str {
    let p = &w.schedule;
    if w.status != "queued" {
        return "";
    }
    if p.held {
        return "held";
    }
    for input in inputs {
        if let Gate::Blocked(reason) = input.gate {
            return reason;
        }
    }
    if !p.group.is_empty() && busy.contains(p.group.as_str()) {
        return "exclusive";
    }
    if paused {
        return "paused";
    }
    ""
}
fn rank(w: &Work) -> (bool, i128, i64, i64, &str) {
    let p = &w.schedule;
    let sealing = w.status == "sealing";
    let order = if sealing {
        // Preserve the existing release lane and its strict priority order.
        -i128::from(p.priority)
    } else {
        i128::from(p.ticket) - i128::from(p.priority.clamp(-2, 2)) * TICKETS_PER_LEVEL
    };
    (!sealing, order, p.ticket, w.created, &w.id)
}

// Resolve each distinct direct parent once. The two flags distinguish
// contracts requiring verification from a damaged lead identity.
const PARENTS: &str = "SELECT id,status,body,
    CASE
    WHEN NOT json_valid(body) THEN 0
    WHEN json_extract(body,'$.duty')='lead'
      OR coalesce(json_type(body,'$.releaseRules'),'null') <> 'null'
      OR coalesce(json_extract(body,'$.candidate_seq'),0) <> 0
      OR coalesce(json_extract(body,'$.approval_seq'),0) <> 0
      OR EXISTS(SELECT 1 FROM release_contracts WHERE work=works.id) THEN 1
    WHEN EXISTS(
        SELECT 1 FROM events e WHERE e.work=works.id
          AND e.rev=coalesce(json_extract(works.body,'$.rev'),0)
          AND e.kind IN ('release.staged','release.revoked','release.ready','release.combined')
          AND CASE
              WHEN e.kind IN ('release.staged','release.revoked') THEN 1
              WHEN json_valid(e.body) THEN coalesce(json_type(e.body,'$.clearance'),'null') <> 'null'
                  OR coalesce(json_type(e.body,'$.policy'),'null') <> 'null'
                  OR coalesce(json_type(e.body,'$.evidence.rulesSha256'),'null') <> 'null'
              ELSE 1 END) THEN 1
    WHEN EXISTS(
        SELECT 1 FROM events e WHERE e.work=works.id AND e.rev=1 AND e.kind='work.created'
          AND CASE WHEN json_valid(e.body)
              THEN coalesce(json_type(e.body,'$.releaseRules'),'null') <> 'null'
              ELSE 0 END) THEN 1
    ELSE EXISTS(
        SELECT 1 FROM ops o
        WHERE CASE WHEN json_valid(o.body)
            THEN json_extract(o.body,'$.cmd') IN ('approve_release','withdraw_release') END
          AND CAST(json_extract(o.body,'$.id') AS TEXT)=works.id
          AND json_extract(o.body,'$.rev')=coalesce(json_extract(works.body,'$.rev'),0))
    END,
    CASE
    WHEN NOT json_valid(body) THEN 0
    WHEN json_extract(body,'$.duty')='lead' THEN 0
    WHEN json_extract(body,'$.mission')<>''
      AND coalesce(json_extract(body,'$.duty'),'') NOT IN ('review','consult','controller','inspector','builder') THEN 1
    ELSE EXISTS(
        SELECT 1 FROM missions m WHERE json_valid(m.body)
          AND CAST(json_extract(m.body,'$.lead') AS TEXT)=works.id
        UNION ALL
        SELECT 1 FROM mission_ops o WHERE json_valid(o.body)
          AND CAST(json_extract(o.body,'$.lead') AS TEXT)=works.id
        UNION ALL
        SELECT 1 FROM mission_log l
        WHERE CASE WHEN json_valid(l.body) THEN json_extract(l.body,'$.event')='created' END
          AND CAST(json_extract(l.body,'$.data.lead') AS TEXT)=works.id
        UNION ALL
        SELECT 1 FROM works member
        WHERE CASE WHEN json_valid(member.body)
            THEN json_extract(member.body,'$.duty') IN ('review','consult')
             AND json_extract(member.body,'$.mission')<>'' END
          AND CAST(json_extract(member.body,'$.parent') AS TEXT)=works.id)
    END AS missing_lead
 FROM works WHERE id IN (SELECT value FROM json_each(?1))";

type Key = (String, u64);
impl Wait {
    fn key(&self) -> Key {
        (self.wait_for.clone(), self.wait_rev)
    }
}

// A rewrite can drop an unknown requirement flag. Only restore requirements
// from this exact ticket and revision. An event can never grant approval.
fn remember(c: &Connection, w: &Work, inputs: &[Wait], required: &mut HashSet<Key>) -> Result<()> {
    required.extend(inputs.iter().filter(|i| i.requires_release).map(Wait::key));
    if inputs.iter().all(|i| i.requires_release) {
        return Ok(());
    }
    let mut st = c.prepare_cached(
        "SELECT body FROM events WHERE work=? AND rev=? AND kind='dispatch.policy'
         AND CASE WHEN json_valid(body) THEN json_extract(body,'$.ticket')=?
             AND (json_type(body,'$.waitRequiresRelease')='true' OR json_type(body,'$.waits')='array') END",
    )?;
    let mut rows = st.query(rusqlite::params![w.id, w.rev, w.schedule.ticket])?;
    let active: HashSet<_> = inputs.iter().map(Wait::key).collect();
    while let Some(row) = rows.next()? {
        if let Ok(old) = serde_json::from_str::<Policy>(row.get_ref(0)?.as_str()?) {
            required.extend(
                old.inputs()
                    .iter()
                    .filter(|i| i.requires_release)
                    .map(Wait::key)
                    .filter(|k| active.contains(k)),
            );
        }
    }
    Ok(())
}

// One indexed batch, one typed decode per distinct parent, both when selecting
// and when confirming under the write lock. Never reuse an earlier verdict.
fn parents(c: &Connection, ids: &HashSet<&str>) -> Result<Parents> {
    let mut by_id = Parents::default();
    if !ids.is_empty() {
        let mut st = c.prepare_cached(PARENTS)?;
        let mut rows = st.query([serde_json::to_string(ids)?])?;
        while let Some(row) = rows.next()? {
            let contract = row.get::<_, bool>(3)?;
            let Some(work) = store::work_record(row)? else {
                // Preserve the existing invalid-release diagnosis for damaged
                // signed records. Ordinary records have no approval to check.
                let reason = if contract && matches!(row.get_ref(1)?.as_str(), Ok("released")) {
                    "invalid_release"
                } else {
                    "invalid_work"
                };
                by_id.invalid.insert(row.get(0)?, reason);
                continue;
            };
            by_id.valid.insert(
                work.id,
                Parent {
                    status: work.status,
                    rev: work.rev,
                    contract,
                    missing_lead: row.get(4)?,
                    mission: work.mission,
                },
            );
        }
    }
    Ok(by_id)
}

fn candidates(c: &Connection) -> Result<Vec<Candidate>> {
    scan_queue(c, &mut Vec::new())
}

fn scan_queue(c: &Connection, invalid: &mut Vec<String>) -> Result<Vec<Candidate>> {
    let (records, broken) = store::work_rows(
        c,
        "SELECT id,status,body FROM works WHERE status IN ('queued','sealing')",
    )?;
    invalid.extend(broken);
    let mut queue = Vec::new();
    let mut required = HashSet::new();
    let mut grouped = false;
    for w in records {
        let inputs = match w.status.as_str() {
            "queued" => {
                let inputs = w.schedule.inputs();
                remember(c, &w, &inputs, &mut required)?;
                grouped |= !w.schedule.group.is_empty();
                inputs
            }
            "sealing" => Vec::new(),
            _ => continue,
        };
        queue.push((w, inputs));
    }
    if queue.is_empty() {
        return Ok(Vec::new());
    }
    let paused = store::paused(c)?;
    let ids = queue
        .iter()
        .flat_map(|(_, waits)| waits.iter().map(|i| i.wait_for.as_str()))
        .collect();
    let mut by_id = parents(c, &ids)?;
    for (id, rev) in required {
        if let Some(p) = by_id.valid.get_mut(&id)
            && p.rev == rev
        {
            p.contract = true;
        }
    }
    // One lookup per distinct mission for this snapshot. A missing or
    // unreadable record blocks its members and their direct dependents.
    // A released contract already reads the mission through clearance.
    let mut rosters = Rosters::new();
    let pending = by_id
        .valid
        .values()
        .filter(|p| !(p.status == "released" && p.contract));
    for key in queue
        .iter()
        .map(|(w, _)| &w.mission)
        .chain(pending.map(|p| &p.mission))
    {
        if !key.is_empty() && !rosters.contains_key(key) {
            rosters.insert(key.clone(), mission::Roster::read(c, key)?);
        }
    }
    let (active, unknown) = if grouped {
        store::work_rows(
            c,
            "SELECT id,status,body FROM works
             WHERE status IN ('starting','running','stopping')",
        )?
    } else {
        Default::default()
    };
    let busy = active.iter().map(|w| w.schedule.group.as_str()).collect();
    Ok(queue
        .into_iter()
        .map(|(work, waits)| {
            let inputs: Vec<_> = waits
                .into_iter()
                .map(|wait| Input::resolve(wait, &by_id, &rosters))
                .collect();
            let blocked = match rosters.get(&work.mission) {
                Some(None) => "invalid_mission",
                Some(Some(roster)) if !roster.active(&work) => "mission",
                // An unreadable running ticket might still own a group.
                _ if !unknown.is_empty()
                    && !work.schedule.group.is_empty()
                    && work.status == "queued" =>
                {
                    "exclusive"
                }
                _ => blocked(&work, &inputs, paused, &busy),
            };
            Candidate {
                work,
                inputs,
                blocked,
            }
        })
        .collect())
}
// Each snapshot gets its own cache, including failures. No UI result or
// successful check from a previous engine pass is authority to claim.
enum Seal {
    InvalidApproval,
    Unavailable(String, PathBuf),
    // Repeated changes prevented a stable check through confirmation. This
    // input is ineligible for this pass and cannot veto unrelated claims.
    Unstable(String),
    InvalidFiles {
        binding: String,
        guards: Vec<changes::Changes>,
        attachment: bool,
    },
    Verified {
        binding: String,
        receipt: clearance::ApprovedInput,
        guards: Vec<changes::Changes>,
    },
}
type Checks = HashMap<Key, Seal>;

impl Seal {
    fn inspect(permit: Result<clearance::Dependency<'_>>) -> Self {
        let Ok(permit) = permit else {
            return Self::InvalidApproval;
        };
        // A just-completed repair can itself signal the directory while a
        // scan is running. Discard the whole scan and try once with fresh
        // handles. A stable mismatch stays cached for this entire pass.
        for attempt in 0..2 {
            let Ok(dirs) = permit.directories() else {
                // No validated versions directory. The small attachment
                // check runs again before a lower-ranked job can pass.
                return Self::InvalidFiles {
                    binding: permit.binding,
                    guards: Vec::new(),
                    attachment: true,
                };
            };
            let mut guards = Vec::with_capacity(dirs.len());
            for dir in dirs {
                match changes::Changes::arm(&dir) {
                    Ok(watch) => guards.push(watch),
                    Err(_) => return Self::Unavailable(permit.binding, dir),
                }
            }
            let attachment = permit.verify_attachment().is_err();
            let valid = !attachment && permit.verify_files().is_ok();
            #[cfg(test)]
            join_tests::during_scan();
            if !guards.iter().all(changes::Changes::unchanged) {
                if attempt == 0 {
                    continue;
                }
                // Drop the signalled handles. They would veto every
                // independent claim without telling us about any repair.
                return Self::Unstable(permit.binding);
            }
            if !valid {
                return Self::InvalidFiles {
                    binding: permit.binding,
                    guards,
                    attachment,
                };
            }
            return Self::Verified {
                receipt: permit.receipt(),
                binding: permit.binding,
                guards,
            };
        }
        unreachable!()
    }

    // Even a negative check may only suppress a higher-ranked job while
    // the same binding remains invalid. A changed approval needs a new scan.
    fn confirm(
        &self,
        current: Result<clearance::Dependency<'_>>,
        input: &Key,
        interruptions: &mut Interruptions,
    ) -> Option<bool> {
        match (self, current) {
            (Self::InvalidApproval, Err(_)) => Some(false),
            (Self::Unstable(key), Ok(now)) if *key == now.binding => Some(false),
            (Self::Unavailable(key, path), Ok(now)) if *key == now.binding => {
                if changes::Changes::arm(path).is_err() {
                    return Some(false);
                }
                interruptions.record(input, key, true);
                None
            }
            (
                Self::InvalidFiles {
                    binding,
                    attachment,
                    ..
                },
                Ok(now),
            ) if *binding == now.binding => {
                if !attachment || now.verify_attachment().is_err() {
                    return Some(false);
                }
                interruptions.record(input, binding, true);
                None
            }
            (
                Self::Verified {
                    binding, receipt, ..
                },
                Ok(now),
            ) if *binding == now.binding && *receipt == now.receipt() => {
                if now.verify_attachment().is_ok() {
                    return Some(true);
                }
                interruptions.record(input, binding, false);
                None
            }
            _ => None,
        }
    }
}

fn inspect<'db>(
    input: &Input,
    checked: &mut Checks,
    approval: impl FnOnce(&Wait) -> Result<clearance::Dependency<'db>>,
) -> &'static str {
    match input.gate {
        Gate::Blocked(why) => why,
        Gate::Ready => "",
        Gate::Verify => {
            let seal = checked
                .entry(input.wait.key())
                .or_insert_with(|| Seal::inspect(approval(&input.wait)));
            if matches!(seal, Seal::Verified { .. }) {
                ""
            } else {
                "invalid_release"
            }
        }
    }
}

fn assess<'db>(
    rows: Vec<Candidate>,
    checked: &mut Checks,
    mut approval: impl FnMut(&Wait) -> Result<clearance::Dependency<'db>>,
) -> impl Iterator<Item = (Work, &'static str)> {
    rows.into_iter().map(move |candidate| {
        let mut reason = candidate.blocked;
        for input in &candidate.inputs {
            if !reason.is_empty() {
                break;
            }
            reason = inspect(input, checked, &mut approval);
        }
        (candidate.work, reason)
    })
}

// The board reports all branches, including those masked by a hold or by
// another missing input. It never replaces a claim-time check.
fn queue_view(
    c: &Connection,
    invalid: &mut Vec<String>,
) -> Result<Vec<(Work, &'static str, Vec<Value>)>> {
    let mut checked = Checks::new();
    let mut rows = Vec::new();
    for candidate in scan_queue(c, invalid)? {
        let mut reason = candidate.blocked;
        let mut details = Vec::new();
        for input in candidate.inputs {
            let why = inspect(&input, &mut checked, |p| {
                clearance::dependency(c, &p.wait_for, p.wait_rev)
            });
            if reason.is_empty() {
                reason = why;
            }
            let wait = &input.wait;
            let detail = match (input.gate, checked.get(&wait.key())) {
                (Gate::Verify, Some(Seal::InvalidApproval)) => "invalid_approval",
                (Gate::Verify, Some(Seal::Unstable(_))) => "unstable_files",
                (
                    Gate::Verify,
                    Some(Seal::InvalidFiles {
                        attachment: true, ..
                    }),
                ) => "invalid_attachment",
                (Gate::Verify, Some(Seal::InvalidFiles { .. } | Seal::Unavailable(..))) => {
                    "invalid_files"
                }
                (Gate::Verify, Some(Seal::Verified { .. })) => "approved",
                (Gate::Blocked("invalid_release"), _) if input.current_rev.is_none() => {
                    "invalid_work"
                }
                (Gate::Blocked("invalid_release"), _) => "missing_lead",
                (Gate::Blocked("stale"), _) if input.current_rev.is_none() => "missing",
                (Gate::Blocked("waiting"), _)
                    if matches!(input.status.as_str(), "done" | "review") =>
                {
                    "awaiting_approval"
                }
                (Gate::Ready, _) => "completed",
                _ => why,
            };
            details.push(
                json!({"id":wait.wait_for,"rev":wait.wait_rev,"currentRev":input.current_rev,
                "status":input.status,"managed":input.managed,"ready":why.is_empty(),"blocked":why,"detail":detail}),
            );
        }
        rows.push((candidate.work, reason, details));
    }
    rows.sort_unstable_by(|(a, ar, _), (b, br, _)| {
        (!ar.is_empty(), rank(a)).cmp(&(!br.is_empty(), rank(b)))
    });
    Ok(rows)
}

#[cfg(test)]
fn ordered(c: &Connection) -> Result<Vec<(Work, &'static str)>> {
    Ok(queue_view(c, &mut Vec::new())?
        .into_iter()
        .map(|(w, reason, _)| (w, reason))
        .collect())
}

pub(crate) struct Selection {
    work: Work,
    checked: Checks,
}

fn ranked(c: &Connection) -> Result<Vec<Candidate>> {
    let mut queue = candidates(c)?;
    queue.retain(|row| row.blocked.is_empty());
    queue.sort_unstable_by(|a, b| rank(&a.work).cmp(&rank(&b.work)));
    Ok(queue)
}

// Stop at the best eligible work. A bad seal blocks only its own dependents.
// All tickets share one result per input, even if a scan had to restart.
pub(crate) fn preflight(c: &Connection) -> Result<Option<Selection>> {
    Interruptions::default().select(c)
}

fn choose(c: &Connection, rows: Vec<Candidate>, checked: &mut Checks) -> Option<Work> {
    let winner = assess(rows, checked, |p| {
        clearance::dependency(c, &p.wait_for, p.wait_rev)
    })
    .find(|(_, reason)| reason.is_empty());
    #[cfg(test)]
    join_tests::after_scan();
    winner.map(|(work, _)| work)
}

// A directory may signal after the scan. Different directories can take
// turns interrupting the same claim, including during fallback. Each binding
// advances independently for one next_on call. No success or handle survives.
#[derive(Clone, Copy, PartialEq)]
enum Interruption {
    Retry,
    CheckRepair,
    Defer,
}

#[derive(Default)]
pub(crate) struct Interruptions {
    changes: HashMap<(Key, String), Interruption>,
    remaining: Option<usize>,
    pub(crate) interrupted: bool,
}

impl Interruptions {
    fn record(&mut self, key: &Key, binding: &str, failed: bool) {
        use Interruption::*;
        let id = (key.clone(), binding.to_owned());
        let next = match self.changes.get(&id) {
            None => Retry,
            Some(Retry) if failed => CheckRepair,
            Some(Retry | CheckRepair) => Defer,
            Some(Defer) => return,
        };
        self.changes.insert(id, next);
        self.interrupted = true;
    }

    pub(crate) fn select(&mut self, c: &Connection) -> Result<Option<Selection>> {
        // The engine already holds a read transaction. Keep direct callers'
        // evidence binding and file audit on one snapshot as well.
        let _read = c
            .is_autocommit()
            .then(|| c.unchecked_transaction())
            .transpose()?;
        let rows = ranked(c)?;
        // Freeze the bound before any new tickets or approvals can appear.
        // Three transitions per input, plus the two normal attempts.
        let remaining = self.remaining.get_or_insert_with(|| {
            let inputs = rows
                .iter()
                .flat_map(|row| &row.inputs)
                .filter(|input| matches!(input.gate, Gate::Verify))
                .count();
            inputs.saturating_mul(3).saturating_add(2)
        });
        if *remaining == 0 {
            return Ok(None);
        }
        *remaining -= 1;
        self.interrupted = false;
        let mut checked = Checks::new();
        let mut damaged = Vec::new();
        for ((key, binding), state) in &self.changes {
            if *state == Interruption::Retry {
                continue;
            }
            let Ok(current) = clearance::dependency(c, &key.0, key.1) else {
                continue;
            };
            if current.binding != *binding {
                continue;
            }
            if *state == Interruption::CheckRepair {
                damaged.push((key.clone(), current));
            }
            checked.insert(key.clone(), Seal::Unstable(binding.clone()));
        }
        let mut winner = choose(c, rows, &mut checked);
        // Check for repairs last: checking an independent ticket can itself
        // take a long time. Only a fresh, guarded success restores eligibility.
        let mut repaired = false;
        for (key, current) in damaged {
            let fresh = Seal::inspect(Ok(current));
            if matches!(fresh, Seal::Verified { .. }) {
                checked.insert(key, fresh);
                repaired = true;
            }
        }
        if repaired {
            winner = choose(c, ranked(c)?, &mut checked);
        }
        Ok(winner.map(|work| Selection { work, checked }))
    }
}

impl Selection {
    #[cfg(test)]
    pub(crate) fn confirm(&self, c: &Connection) -> Result<Option<Work>> {
        self.confirm_with(c, &mut Interruptions::default())
    }

    // Re-evaluate rank, ordinary readiness and every approval under the
    // transaction that writes instance.claimed. Never mix two queue edits.
    pub(crate) fn confirm_with(
        &self,
        c: &Connection,
        interruptions: &mut Interruptions,
    ) -> Result<Option<Work>> {
        let mut confirmed = HashMap::new();
        let mut skipped = Vec::new();
        'ticket: for row in ranked(c)? {
            let mut receipts = Vec::new();
            let mut watches = Vec::new();
            for input in row.inputs {
                let key = input.wait.key();
                let prior = self.checked.get_key_value(&key);
                if matches!(input.gate, Gate::Ready) && prior.is_none() {
                    continue;
                }
                let (Gate::Verify, Some((pin, seal))) = (input.gate, prior) else {
                    return Ok(None);
                };
                let result = confirmed.entry(key).or_insert_with(|| {
                    // A disk-only repair to a skipped ticket invalidates the
                    // lower-ranked selection even if its approval is unchanged.
                    if let Seal::InvalidFiles {
                        guards, binding, ..
                    } = seal
                    {
                        skipped.push((pin, binding, guards, true));
                    }
                    seal.confirm(clearance::dependency(c, &pin.0, pin.1), pin, interruptions)
                });
                match *result {
                    None => return Ok(None),
                    Some(false) => continue 'ticket,
                    Some(true) => {
                        let Seal::Verified {
                            receipt,
                            guards,
                            binding,
                        } = seal
                        else {
                            return Ok(None);
                        };
                        receipts.push(receipt.clone());
                        watches.push((pin, binding, guards, false));
                    }
                }
            }
            let mut w = row.work;
            if w.id != self.work.id
                || w.rev != self.work.rev
                || w.status != self.work.status
                || w.schedule.ticket != self.work.schedule.ticket
                || w.schedule.inputs() != self.work.schedule.inputs()
            {
                return Ok(None);
            }
            // Only observe checks that actually affect this choice. The
            // successful prefix of a different, blocked job cannot veto it.
            let mut stable = true;
            for (pin, binding, guards, failed) in skipped.into_iter().chain(watches) {
                if !guards.iter().all(changes::Changes::unchanged) {
                    stable = false;
                    interruptions.record(pin, binding, failed);
                }
            }
            if !stable {
                return Ok(None);
            }
            if w.status == "queued" {
                w.approved_inputs = receipts;
            }
            return Ok(Some(w));
        }
        Ok(None)
    }
}
pub fn next(c: &Connection) -> Result<Option<Work>> {
    Ok(preflight(c)?.map(|selection| selection.work))
}
pub fn board(c: &Connection) -> Result<Value> {
    let mut invalid = Vec::new();
    let queue = queue_view(c, &mut invalid)?
        .into_iter()
        .map(|(w, reason, inputs)| {
            json!({
                "id":w.id,"rev":w.rev,"title":w.title,"schedule":w.schedule,
                "managed":!w.mission.is_empty(),"blocked":reason,"inputs":inputs
            })
        })
        .collect::<Vec<_>>();
    let (running, broken) = store::work_rows(
        c,
        "SELECT id,status,body FROM works WHERE status IN ('starting','running','stopping','publishing') ORDER BY updated DESC",
    )?;
    invalid.extend(broken);
    let active=running.into_iter().filter(|w|matches!(w.status.as_str(),"starting"|"running"|"stopping"|"publishing")).map(|w|json!({"id":w.id,"rev":w.rev,"title":w.title,"instance":w.instance,"status":w.status,"elapsedMs":now()-w.run_ms,"schedule":w.schedule})).collect::<Vec<_>>();
    let mut st =
        c.prepare("SELECT work,id,rev,source FROM notes WHERE state='open' ORDER BY rowid")?;
    let inbox=st.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"note":r.get::<_,String>(1)?,"rev":r.get::<_,u64>(2)?,"source":r.get::<_,String>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"health":pressure::latest(),"queue":queue,"active":active,"invalidWorks":invalid,"inbox":inbox,"pending":guard::pending(c,None)?,"paused":store::paused(c)?}),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn database() -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,updated INTEGER,body TEXT);
             CREATE INDEX by_status ON works(status,updated);
             CREATE TABLE settings(paused INTEGER);
             INSERT INTO settings VALUES(0);
             CREATE TABLE missions(id TEXT PRIMARY KEY,phase TEXT NOT NULL,body TEXT NOT NULL,updated INTEGER NOT NULL);
             CREATE TABLE mission_log(seq INTEGER PRIMARY KEY,mission TEXT NOT NULL,body TEXT NOT NULL);
             CREATE TABLE mission_ops(id TEXT PRIMARY KEY,signature TEXT NOT NULL,body TEXT NOT NULL);
             CREATE TABLE release_contracts(work TEXT PRIMARY KEY,policy TEXT NOT NULL);
             CREATE TABLE ops(id TEXT PRIMARY KEY,signature TEXT,body TEXT);
             CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
             CREATE INDEX by_kind ON events(work,rev,kind,seq);
             CREATE TABLE IF NOT EXISTS dispatch_counter (id INTEGER PRIMARY KEY CHECK(id=1),ticket INTEGER NOT NULL);
             CREATE TABLE notes(id TEXT,work TEXT,rev INTEGER,state TEXT,source TEXT,path TEXT,digest TEXT);
             CREATE TABLE commands(work TEXT,rev INTEGER,kind TEXT);
             CREATE TABLE tool_grants(work TEXT,rev INTEGER,instance TEXT,state TEXT,expires INTEGER,info TEXT,preview TEXT);",
        )?;
        c.execute_batch(store::RELEASE_RECEIPT_INDEX)?;
        c.execute_batch(store::MISSION_LEAD_INDEXES)?;
        Ok(c)
    }

    pub(crate) fn job(id: &str, ticket: i64, priority: i64) -> Work {
        Work {
            id: id.into(),
            status: "queued".into(),
            rev: 1,
            schedule: Policy {
                ticket,
                priority,
                ..Policy::default()
            },
            ..Work::default()
        }
    }

    // Use the managed run's temporary directory and an in-memory database.
    // Sign through the normal review and operation paths, including the receipt.
    pub(super) fn stage(c: &Connection, parent: &mut Work) -> Result<PathBuf> {
        clearance::bind(c, parent)?;
        stage_bound(c, parent)
    }

    pub(crate) fn stage_bound(c: &Connection, parent: &mut Work) -> Result<PathBuf> {
        let dir = env::temp_dir().join(id());
        fs::create_dir(&dir)?;
        let project = dir.join("project");
        fs::create_dir(&project)?;
        fs::write(project.join("result"), "good")?;
        fs::write(project.join("other"), "v1")?;
        let files = json!({"result":hash("good"),"other":hash("v1")});
        let digest = hash(files.to_string());
        let manifest = json!({"id":parent.id,"revision":parent.rev,"digest":digest,
            "files":files,"thread":parent.thread,"turn":parent.turn})
        .to_string();
        fs::write(dir.join("MANIFEST.json"), &manifest)?;
        parent.status = "review".into();
        parent.published = dir.display().to_string();
        parent.digest = digest.clone();
        let mut event = json!({"policy":parent.release_rules.as_ref().unwrap().fingerprint(),
            "path":dir,"combined":!parent.merge_token.is_empty(),"digest":digest,
            "manifest":hash(&manifest)});
        if !parent.merge_token.is_empty() {
            parent.digest = hash("different worker snapshot");
            event["copy"] = json!(parent.digest);
            event["token"] = json!(parent.merge_token);
        }
        store::record(c, parent, "release.staged", event)?;
        parent.candidate_seq = c.last_insert_rowid();
        store::save(c, parent)?;
        Ok(dir)
    }

    pub(super) fn sign(c: &Connection, parent: &mut Work) -> Result<String> {
        let op = id();
        let mut q = json!({"cmd":"approve_release","op":op,"id":parent.id,
            "rev":parent.rev,"seq":parent.candidate_seq,"confirm":true});
        let packet = clearance::review(c, &q)?;
        q["reviewBasis"] = packet["reviewBasis"].clone();
        if packet["structured"] == true {
            q["checks"] = json!([{"status":"pass","actual":"已核对","evidence":"本地报告"}]);
        } else {
            q["findings"] = json!(["已核对"]);
        }
        store::apply_inside(c, &q, Some(&packet), None)?;
        *parent = store::load(c, &parent.id)?;
        Ok(op)
    }

    pub(super) fn signed_parent(c: &Connection) -> Result<(Work, PathBuf, String)> {
        let mut parent = job("parent", 1, 0);
        parent.rev = 3;
        parent.release_rules = clearance::Rules::parse(&json!({"releaseRules":{
            "structured":true,"criteria":["审阅结果"],
            "files":[{"path":"result","present":true,"sha256":hash("good")}]
        }}))?;
        let dir = stage(c, &mut parent)?;
        let op = sign(c, &mut parent)?;
        Ok((parent, dir, op))
    }

    pub(crate) fn enqueue(c: &Connection, name: &str, parent: &Work, held: bool) -> Result<()> {
        let mut child = job(name, 0, 2);
        configure(
            c,
            &mut child,
            &json!({"waitFor":parent.id,"waitRev":parent.rev,"held":held}),
            true,
        )?;
        store::save(c, &mut child)
    }

    pub(crate) fn assert_unclaimed(c: &Connection, name: &str) -> Result<()> {
        let child = store::load(c, name)?;
        assert_eq!(child.status, "queued");
        assert!(child.instance.is_empty());
        let count: i64 = c.query_row(
            "SELECT count(*) FROM events WHERE work=? AND kind='instance.claimed'",
            [name],
            |r| r.get(0),
        )?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    fn shared_seal_is_checked_once_per_pass_including_failures() -> Result<()> {
        let c = database()?;
        let (parent, dir, _) = signed_parent(&c)?;
        for i in 0..64 {
            enqueue(&c, &format!("child-{i}"), &parent, false)?;
        }
        for (bytes, expected) in [("v1", ""), ("v2", "invalid_release"), ("v1", "")] {
            fs::write(dir.join("project").join("other"), bytes)?;
            let mut count = 0;
            let rows = assess(candidates(&c)?, &mut Checks::new(), |p| {
                count += 1;
                clearance::dependency(&c, &p.wait_for, p.wait_rev)
            })
            .collect::<Vec<_>>();
            assert_eq!(count, 1);
            assert_eq!(rows.len(), 64);
            assert!(rows.iter().all(|(_, reason)| *reason == expected));
        }
        Ok(())
    }

    #[test]
    fn resumed_dependents_skip_a_changed_seal_then_claim_after_repair() -> Result<()> {
        let mut c = database()?;
        let (parent, dir, _) = signed_parent(&c)?;
        enqueue(&c, "first", &parent, true)?;
        let path = dir.join("project").join("other");
        // Same length, outside the explicit file rule. No DB change to the parent.
        fs::write(&path, "v2")?;
        check_queue(&c, &[("first", "held")])?;
        store::apply_inside(
            &c,
            &json!({"cmd":"schedule","id":"first","rev":1,"op":id(),"held":false}),
            None,
            None,
        )?;
        enqueue(&c, "second", &parent, false)?;
        store::save(&c, &mut job("fallback", 50, -2))?;
        check_queue(
            &c,
            &[
                ("fallback", ""),
                ("first", "invalid_release"),
                ("second", "invalid_release"),
            ],
        )?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "fallback");
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "first")?;
        assert_unclaimed(&c, "second")?;
        fs::write(&path, "v1")?;
        check_queue(&c, &[("first", ""), ("second", "")])?;
        let claimed = engine::next_on(&mut c)?.unwrap();
        assert_eq!(claimed.id, "first");
        assert_eq!(claimed.status, "starting");
        assert!(!claimed.instance.is_empty());
        assert_eq!(store::load(&c, "parent")?.approval_seq, parent.approval_seq);
        fs::remove_file(&path)?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "second")
    }

    #[test]
    fn manifest_bytes_and_complete_project_are_required_on_each_claim() -> Result<()> {
        let mut c = database()?;
        let (parent, dir, _) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        check_queue(&c, &[("child", "")])?;
        let path = dir.join("MANIFEST.json");
        let original = fs::read_to_string(&path)?;
        for changed in [format!("{original} "), "broken".into()] {
            fs::write(&path, changed)?;
            check_queue(&c, &[("child", "invalid_release")])?;
            assert!(engine::next_on(&mut c)?.is_none());
        }
        fs::remove_file(&path)?;
        assert!(engine::next_on(&mut c)?.is_none());
        fs::write(&path, original)?;
        let extra = dir.join("project").join("extra");
        fs::write(&extra, "unexpected")?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")?;
        fs::remove_file(extra)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
        Ok(())
    }

    #[test]
    fn missing_or_changed_approval_records_never_authorize_a_claim() -> Result<()> {
        let mut c = database()?;
        let (parent, _, _) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        for change in [
            "DELETE FROM release_contracts",
            "UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq') WHERE id='parent'",
            "UPDATE works SET body=json_set(body,'$.releaseRules.structured',0) WHERE id='parent'",
            "UPDATE works SET body=json_set(body,'$.approval_seq',0) WHERE id='parent'",
            "DELETE FROM events WHERE kind='release.staged'",
            "DELETE FROM events WHERE kind='release.ready'",
            "UPDATE events SET body=json_set(body,'$.clearance.checks[0].evidence','replacement') WHERE kind='release.ready'",
            "UPDATE ops SET body=json_set(body,'$.approval',0)",
            "DELETE FROM ops",
            "UPDATE works SET body=json_set(body,'$.reply','changed') WHERE id='parent'",
            "INSERT INTO notes VALUES('n','parent',3,'open','test','','')",
        ] {
            // Snapshot the original rows so each fault is tested in isolation.
            let snapshot = c.transaction()?;
            snapshot.execute(change, [])?;
            check_queue(&snapshot, &[("child", "invalid_release")])?;
            assert_unclaimed(&snapshot, "child")?;
            snapshot.rollback()?;
            check_queue(&c, &[("child", "")])?;
        }
        c.execute("DELETE FROM ops", [])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    // Model a queue written by the previous host. Keep the receipt, event
    // and mission tests independent of the new downstream safeguard.
    pub(crate) fn legacy_tickets(c: &Connection) -> Result<()> {
        c.execute_batch(
            "UPDATE works SET body=json_remove(body,'$.schedule.waitRequiresRelease')
             WHERE status='queued';
             UPDATE events SET body=json_remove(body,'$.waitRequiresRelease')
             WHERE kind='dispatch.policy';",
        )?;
        Ok(())
    }

    fn lose_contract_and_pointers(c: &Connection) -> Result<()> {
        c.execute_batch(
            "DELETE FROM release_contracts WHERE work='parent';
             UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq')
             WHERE id='parent';",
        )?;
        legacy_tickets(c)
    }

    #[test]
    fn looking_up_a_legacy_parent_does_not_scan_mission_history() -> Result<()> {
        let c = database()?;
        // An unrelated parent must exercise every reverse lookup.
        let mut parent = job("legacy", 1, 0);
        parent.status = "released".into();
        store::save(&c, &mut parent)?;
        for n in 0..32 {
            let key = format!("lead-{n}");
            let body = json!({"lead":key}).to_string();
            c.execute(
                "INSERT INTO missions VALUES(?1,'delivered',?2,0)",
                [&key, &body],
            )?;
            c.execute("INSERT INTO mission_ops VALUES(?1,'sig',?2)", [&key, &body])?;
            c.execute(
                "INSERT INTO mission_log(mission,body) VALUES(?,?)",
                [
                    &key,
                    &json!({"event":"created","data":{"lead":key}}).to_string(),
                ],
            )?;
            let mut member = job(&format!("review-{n}"), n, 0);
            member.parent = key;
            member.mission = id();
            member.duty = "review".into();
            member.status = "done".into();
            store::save(&c, &mut member)?;
        }
        let mut st = c.prepare(PARENTS)?;
        let flags = st.query_row([json!([parent.id]).to_string()], |r| {
            Ok((r.get::<_, bool>(3)?, r.get::<_, bool>(4)?))
        })?;
        assert_eq!(flags, (false, false));
        assert_eq!(st.get_status(rusqlite::StatementStatus::FullscanStep), 0);
        Ok(())
    }

    #[test]
    fn binding_keeps_the_requirement_after_all_parent_records_are_lost() -> Result<()> {
        let mut c = database()?;
        let (parent, _, _) = signed_parent(&c)?;
        enqueue(&c, "older", &parent, false)?;
        legacy_tickets(&c)?;
        enqueue(&c, "child", &parent, true)?;
        let mut child = store::load(&c, "child")?;
        assert!(child.schedule.wait_requires_release);
        c.execute_batch(
            "DELETE FROM release_contracts;
             DELETE FROM events WHERE work='parent';
             DELETE FROM ops;
             UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq')
             WHERE id='parent';",
        )?;
        check_queue(&c, &[("older", "invalid_release"), ("child", "held")])?;
        // The same binding survives even a rewrite that drops unknown fields.
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE works SET body=json_remove(body,'$.schedule.waitRequiresRelease')
             WHERE id='child'",
            [],
        )?;
        check_queue(&tx, &[("older", "invalid_release"), ("child", "held")])?;
        tx.rollback()?;
        configure(
            &c,
            &mut child,
            &json!({"waitFor":parent.id,"waitRev":parent.rev,"held":false}),
            false,
        )?;
        store::save(&c, &mut child)?;
        check_queue(
            &c,
            &[("older", "invalid_release"), ("child", "invalid_release")],
        )?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "older")?;
        assert_unclaimed(&c, "child")?;
        let mut older = store::load(&c, "older")?;
        configure(&c, &mut older, &json!({"held":true}), false)?;
        store::save(&c, &mut older)?;
        let mut other = job("legacy", 3, 0);
        other.status = "done".into();
        store::save(&c, &mut other)?;
        configure(
            &c,
            &mut child,
            &json!({"waitFor":other.id,"waitRev":1}),
            false,
        )?;
        assert!(!child.schedule.wait_requires_release);
        store::save(&c, &mut child)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
        Ok(())
    }

    #[test]
    fn only_the_current_ticket_and_exact_wait_can_recover_a_lost_requirement() -> Result<()> {
        let mut c = database()?;
        let (parent, _, _) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        c.execute_batch(
            "DELETE FROM release_contracts;
             DELETE FROM ops;
             DELETE FROM events WHERE work='parent';
             UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq',
                 '$.schedule.waitRequiresRelease');",
        )?;
        for edit in [
            "work='different'",
            "rev=rev+1",
            "body=json_set(body,'$.ticket',json_extract(body,'$.ticket')+1)",
            "body=json_set(body,'$.waitFor','different')",
            "body=json_set(body,'$.waitRev',2)",
        ] {
            let tx = c.transaction()?;
            tx.execute(
                &format!("UPDATE events SET {edit} WHERE kind='dispatch.policy'"),
                [],
            )?;
            check_queue(&tx, &[("child", "")])?;
            tx.rollback()?;
        }
        check_queue(&c, &[("child", "invalid_release")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    #[test]
    fn approval_receipt_alone_blocks_a_resumed_child_but_not_independent_work() -> Result<()> {
        let mut c = database()?;
        let (parent, dir, op) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, true)?;
        let file = dir.join("project").join("other");
        fs::write(&file, "v2")?;
        lose_contract_and_pointers(&c)?;
        c.execute("DELETE FROM events WHERE work=?", [&parent.id])?;
        let raw: String = c.query_row("SELECT body FROM ops WHERE id=?", [&op], |r| r.get(0))?;
        let receipt: Value = serde_json::from_str(&raw)?;
        assert_eq!(receipt["cmd"], "approve_release");
        assert_eq!(receipt["id"], parent.id);
        assert_eq!(receipt["rev"], parent.rev);
        assert!(receipt["checksSha256"].is_string());
        check_queue(&c, &[("child", "held")])?;
        store::apply_inside(
            &c,
            &json!({"cmd":"schedule","id":"child","rev":1,"op":id(),"held":false}),
            None,
            None,
        )?;
        store::save(&c, &mut job("fallback", 50, -2))?;
        let view = board(&c)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "fallback");
        assert_eq!(view["queue"][1]["id"], "child");
        assert_eq!(view["queue"][1]["blocked"], "invalid_release");
        assert_unclaimed(&c, "child")?;
        // Restoring the bytes alone cannot replace missing approval records.
        fs::write(file, "v1")?;
        check_queue(&c, &[("child", "invalid_release")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    #[test]
    fn receipt_lookup_is_scoped_to_work_revision_and_operation() -> Result<()> {
        let mut c = database()?;
        // Exercise an upgrade with existing receipts, including malformed data.
        c.execute_batch("DROP INDEX release_receipt_by_work")?;
        let (parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        lose_contract_and_pointers(&c)?;
        c.execute("DELETE FROM events WHERE work=?", [&parent.id])?;
        c.execute("INSERT INTO ops(id,body) VALUES('broken','{')", [])?;
        c.execute_batch(store::RELEASE_RECEIPT_INDEX)?;
        c.execute_batch(store::RELEASE_RECEIPT_INDEX)?;
        for edit in [
            "json_set(body,'$.id','another')",
            "json_set(body,'$.rev',2)",
            "json_set(body,'$.cmd','schedule')",
        ] {
            let tx = c.transaction()?;
            tx.execute(&format!("UPDATE ops SET body={edit} WHERE id=?"), [&op])?;
            check_queue(&tx, &[("child", "")])?;
            tx.rollback()?;
        }
        check_queue(&c, &[("child", "invalid_release")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    #[test]
    fn receipt_restored_between_selection_and_claim_forces_recheck() -> Result<()> {
        let mut c = database()?;
        let (parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        lose_contract_and_pointers(&c)?;
        c.execute("DELETE FROM events WHERE work=?", [&parent.id])?;
        let tx = c.transaction()?;
        tx.execute("DELETE FROM ops WHERE id=?", [&op])?;
        let selected = preflight(&tx)?.unwrap();
        assert_eq!(selected.work.id, "child");
        tx.rollback()?;
        assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    #[test]
    fn lost_contract_and_pointers_cannot_downgrade_a_resumed_dependency() -> Result<()> {
        let mut c = database()?;
        let (mut parent, dir, _) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, true)?;
        let path = dir.join("project").join("other");
        fs::write(&path, "v2")?;
        lose_contract_and_pointers(&c)?;
        check_queue(&c, &[("child", "held")])?;
        store::apply_inside(
            &c,
            &json!({"cmd":"schedule","id":"child","rev":1,"op":id(),"held":false}),
            None,
            None,
        )?;
        store::save(&c, &mut job("fallback", 50, -2))?;
        let view = board(&c)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "fallback");
        assert_eq!(view["queue"][1]["id"], "child");
        assert_eq!(view["queue"][1]["blocked"], "invalid_release");
        fs::write(path, "v1")?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")?;
        clearance::bind(&c, &parent)?;
        store::save(&c, &mut parent)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
        Ok(())
    }

    #[test]
    fn either_staging_or_approval_identifies_a_contract_on_its_own() -> Result<()> {
        let mut c = database()?;
        let (parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        lose_contract_and_pointers(&c)?;
        // Exercise each event independently of the receipt fallback.
        c.execute("DELETE FROM ops WHERE id=?", [&op])?;
        for removed in ["release.staged", "release.ready"] {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM events WHERE kind=?", [removed])?;
            check_queue(&tx, &[("child", "invalid_release")])?;
            tx.rollback()?;
        }
        // A bound evidence record can still identify the contract.
        c.execute("DELETE FROM events WHERE work='parent'", [])?;
        let tx = c.transaction()?;
        store::record(
            &tx,
            &parent,
            "release.ready",
            json!({"evidence":{"rulesSha256":parent.release_rules.as_ref().unwrap().fingerprint()}}),
        )?;
        check_queue(&tx, &[("child", "invalid_release")])?;
        tx.rollback()?;
        // The immutable rules in work.created apply to follow-up revisions too.
        let initial = job("parent", 1, 0);
        store::record(
            &c,
            &initial,
            "work.created",
            json!({"releaseRules":parent.release_rules}),
        )?;
        check_queue(&c, &[("child", "invalid_release")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")?;
        Ok(())
    }

    #[test]
    fn ordinary_release_and_unrelated_events_do_not_require_signoff() -> Result<()> {
        let mut c = database()?;
        let mut parent = job("legacy", 1, 0);
        store::record(&c, &parent, "work.created", json!({"releaseRules":null}))?;
        store::record(&c, &parent, "release.staged", json!({}))?;
        parent.rev += 1;
        parent.status = "released".into();
        store::save(&c, &mut parent)?;
        store::record(&c, &parent, "release.ready", json!({"digest":hash("old")}))?;
        let mut other = job("other", 2, 0);
        other.rev = parent.rev;
        store::record(&c, &other, "release.staged", json!({}))?;
        enqueue(&c, "child", &parent, false)?;
        check_queue(&c, &[("child", "")])?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
        Ok(())
    }

    #[test]
    fn new_approval_invalidates_a_lower_priority_selection() -> Result<()> {
        let mut c = database()?;
        let (mut parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "high", &parent, false)?;
        store::save(&c, &mut job("low", 50, -2))?;
        c.execute("DELETE FROM ops WHERE id=?", [&op])?;
        let choice = preflight(&c)?.unwrap();
        assert_eq!(choice.work.id, "low");
        clearance::revoke(&c, &mut parent, "withdrawn")?;
        store::save(&c, &mut parent)?;
        assert_ne!(sign(&c, &mut parent)?, op);
        check_queue(&c, &[("high", ""), ("low", "")])?;
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "high");
        assert_unclaimed(&c, "low")
    }

    #[test]
    fn restoring_a_missing_receipt_also_restores_priority() -> Result<()> {
        let mut c = database()?;
        let (parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "high", &parent, false)?;
        store::save(&c, &mut job("low", 50, -2))?;
        let tx = c.transaction()?;
        tx.execute("DELETE FROM ops WHERE id=?", [&op])?;
        let choice = preflight(&tx)?.unwrap();
        assert_eq!(choice.work.id, "low");
        tx.rollback()?;
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "high");
        assert_unclaimed(&c, "low")
    }

    #[test]
    fn a_failed_file_check_does_not_cover_a_reapproved_seal() -> Result<()> {
        let mut c = database()?;
        let (mut parent, dir, _) = signed_parent(&c)?;
        enqueue(&c, "high", &parent, false)?;
        store::save(&c, &mut job("low", 50, -2))?;
        let path = dir.join("project").join("other");
        fs::write(&path, "v2")?;
        let choice = preflight(&c)?.unwrap();
        assert_eq!(choice.work.id, "low");
        clearance::revoke(&c, &mut parent, "withdrawn")?;
        store::save(&c, &mut parent)?;
        fs::write(path, "v1")?;
        sign(&c, &mut parent)?;
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "high");
        assert_unclaimed(&c, "low")
    }

    #[test]
    fn claim_rechecks_approval_and_queue_after_the_read_phase() -> Result<()> {
        let mut c = database()?;
        let (mut parent, _, op) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        let choice = preflight(&c)?.unwrap();
        c.execute("UPDATE settings SET paused=1", [])?;
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        c.execute("UPDATE settings SET paused=0", [])?;
        let choice = preflight(&c)?.unwrap();
        clearance::revoke(&c, &mut parent, "withdrawn")?;
        store::save(&c, &mut parent)?;
        check_queue(&c, &[("child", "waiting")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        let new_op = sign(&c, &mut parent)?;
        assert_ne!(new_op, op);
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        let choice = preflight(&c)?.unwrap();
        c.execute("DELETE FROM ops WHERE id=?", [new_op])?;
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        assert_unclaimed(&c, "child")
    }

    #[test]
    fn new_higher_rank_and_exclusive_group_win_over_a_prechecked_ticket() -> Result<()> {
        let mut c = database()?;
        let (parent, _, _) = signed_parent(&c)?;
        enqueue(&c, "child", &parent, false)?;
        let mut child = store::load(&c, "child")?;
        child.schedule.group = "shared".into();
        store::save(&c, &mut child)?;
        let checked = preflight(&c)?.unwrap();
        let mut earlier = job("earlier", 1, 2);
        earlier.schedule.group = child.schedule.group.clone();
        store::save(&c, &mut earlier)?;
        assert!(store::tx_on(&mut c, |db| checked.confirm(db))?.is_none());
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "earlier");
        check_queue(&c, &[("child", "exclusive")])?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "child")
    }

    pub(crate) fn check_queue(c: &Connection, expected: &[(&str, &str)]) -> Result<()> {
        let view = board(c)?;
        let rows = view["queue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| (w["id"].as_str().unwrap(), w["blocked"].as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
        let winner = next(c)?;
        assert_eq!(
            winner.as_ref().map(|w| w.id.as_str()),
            expected
                .iter()
                .find(|(_, why)| why.is_empty())
                .map(|(id, _)| *id)
        );
        Ok(())
    }

    #[test]
    fn continuous_high_priority_arrivals_have_a_cutoff() -> Result<()> {
        let c = database()?;
        let mut low = job("low", 1, -2);
        low.guard.review_all = true;
        store::save(&c, &mut low)?;
        for gap in 1..64 {
            let mut high = job(&format!("high-{gap}"), 1 + gap, 2);
            store::save(&c, &mut high)?;
            assert_eq!(next(&c)?.unwrap().id, high.id);
            high.status = "done".into();
            store::save(&c, &mut high)?;
        }
        store::save(&c, &mut job("new", 65, 2))?;
        check_queue(&c, &[("low", ""), ("new", "")])?;
        assert!(next(&c)?.unwrap().guard.review_all);
        Ok(())
    }

    #[test]
    fn edits_keep_fifo_and_follow_gets_a_new_ticket() -> Result<()> {
        let c = database()?;
        check_queue(&c, &[])?;
        let mut first = job("z", 0, 0);
        let mut second = job("a", 0, 0);
        configure(&c, &mut first, &json!({}), true)?;
        store::save(&c, &mut first)?;
        let ticket = first.schedule.ticket;
        for _ in 0..100 {
            store::record(&c, &first, "item/agentMessage/delta", json!({}))?;
        }
        configure(&c, &mut second, &json!({}), true)?;
        store::save(&c, &mut second)?;
        assert_eq!(second.schedule.ticket, ticket + 1);
        configure(&c, &mut first, &json!({"held":true, "priority":2}), false)?;
        store::save(&c, &mut first)?;
        check_queue(&c, &[("a", ""), ("z", "held")])?;
        configure(&c, &mut first, &json!({"held":false, "priority":0}), false)?;
        store::save(&c, &mut first)?;
        assert_eq!(first.schedule.ticket, ticket);
        check_queue(&c, &[("z", ""), ("a", "")])?;
        first.rev += 1;
        configure(&c, &mut first, &json!({}), true)?;
        store::save(&c, &mut first)?;
        assert!(first.schedule.ticket > second.schedule.ticket);
        check_queue(&c, &[("a", ""), ("z", "")])
    }

    #[test]
    fn legacy_ties_use_created_then_id() -> Result<()> {
        let mut old: Work =
            serde_json::from_value(json!({"id":"z","status":"queued","created":1}))?;
        let mut later = job("a", 0, 0);
        later.created = 2;
        assert!(rank(&old) < rank(&later));
        old.created = 2;
        assert!(rank(&later) < rank(&old));
        assert!(rank(&job("old", i64::MAX - 1, -2)) < rank(&job("new", i64::MAX, -2)));
        Ok(())
    }

    #[test]
    fn dependencies_require_a_successful_pinned_revision() -> Result<()> {
        let c = database()?;
        let mut child = job("child", 1, 2);
        child.schedule.wait_for = "parent".into();
        child.schedule.wait_rev = 3;
        store::save(&c, &mut child)?;
        check_queue(&c, &[("child", "stale")])?;
        let mut parent = job("parent", 2, 0);
        parent.rev = 3;
        parent.schedule.held = true;
        store::save(&c, &mut parent)?;
        check_queue(&c, &[("child", "waiting"), ("parent", "held")])?;
        for (status, rev, reason) in [
            ("running", 3, "waiting"),
            ("failed", 3, "blocked"),
            ("unknown", 3, "blocked"),
            ("stopped", 3, "blocked"),
            ("done", 3, ""),
            ("released", 3, ""),
            ("done", 4, "stale"),
        ] {
            parent.status = status.into();
            parent.rev = rev;
            store::save(&c, &mut parent)?;
            check_queue(&c, &[("child", reason)])?;
        }
        Ok(())
    }

    #[test]
    fn frozen_parent_stays_blocked_until_signoff() -> Result<()> {
        let c = database()?;
        let mut child = job("child", 1, 0);
        child.schedule.wait_for = "parent".into();
        child.schedule.wait_rev = 1;
        store::save(&c, &mut child)?;
        let mut parent = job("parent", 2, 0);
        parent.release_rules =
            clearance::Rules::parse(&json!({"releaseRules":{"criteria":["核查合并后内容"]}}))?;
        for (status, reason) in [
            ("done", "waiting"),
            ("review", "waiting"),
            ("released", ""),
            ("review", "waiting"),
        ] {
            match status {
                "done" => parent.status = status.into(),
                "review" if parent.status == "done" => {
                    parent.merge_token = hash("combined");
                    stage(&c, &mut parent)?;
                }
                "released" => {
                    sign(&c, &mut parent)?;
                }
                "review" => clearance::revoke(&c, &mut parent, "withdrawn")?,
                _ => unreachable!(),
            }
            assert_eq!(parent.status, status);
            store::save(&c, &mut parent)?;
            check_queue(&c, &[("child", reason)])?;
            assert_eq!(next(&c)?.is_some(), reason.is_empty());
        }
        Ok(())
    }
    #[test]
    fn exclusive_pause_and_sealing_keep_their_precedence() -> Result<()> {
        let c = database()?;
        let mut queued = job("old", 1, -2);
        queued.schedule.group = "shared".into();
        store::save(&c, &mut queued)?;
        let mut active = job("active", 100, 2);
        active.schedule.group = "shared".into();
        for status in ["starting", "running", "stopping"] {
            active.status = status.into();
            store::save(&c, &mut active)?;
            check_queue(&c, &[("old", "exclusive")])?;
        }
        c.execute("UPDATE settings SET paused=1", [])?;
        check_queue(&c, &[("old", "exclusive")])?;
        active.status = "publishing".into();
        store::save(&c, &mut active)?;
        check_queue(&c, &[("old", "paused")])?;
        let mut seal = job("seal", 200, -2);
        seal.status = "sealing".into();
        store::save(&c, &mut seal)?;
        check_queue(&c, &[("seal", ""), ("old", "paused")])?;
        c.execute("UPDATE settings SET paused=0", [])?;
        check_queue(&c, &[("seal", ""), ("old", "")])
    }

    #[test]
    fn wide_and_shared_dependencies() -> Result<()> {
        let c = database()?;
        for i in 0..1024 {
            let mut parent = job(&format!("p{i}"), 0, 0);
            parent.status = "done".into();
            store::save(&c, &mut parent)?;
            let mut child = job(&format!("c{i}"), i + 1, 0);
            child.schedule.wait_for = parent.id;
            child.schedule.wait_rev = 1;
            store::save(&c, &mut child)?;
        }
        let mut other = job("other", 0, 2);
        other.schedule.wait_for = "p0".into();
        other.schedule.wait_rev = 2;
        store::save(&c, &mut other)?;
        let rows = ordered(&c)?;
        assert_eq!(rows.len(), 1025);
        assert!(rows[..1024].iter().all(|(_, reason)| reason.is_empty()));
        assert_eq!(rows[1024].1, "stale");
        assert_eq!(next(&c)?.unwrap().id, "c0");
        Ok(())
    }
}
