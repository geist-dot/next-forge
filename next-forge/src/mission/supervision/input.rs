//! Material delivered on the first authorized inspection read and its public status.
use super::*;

// Missing on older missions: the inspector might already have seen the input.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) enum InspectionInput {
    #[default]
    Fixed,
    Scheduled,
    Unread(u64),
    Read {
        at: i64,
        previous: Value,
    },
}

// Keep totals in the same transaction as the corresponding log entry. A
// mission may outlive the 100 events returned to the board by status().
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct InspectionCounts {
    pub(super) scheduled: u64,
    merged: u64,
    pub(super) superseded: u64,
    partial: bool,
}

impl InspectionCounts {
    pub(super) fn legacy() -> Self {
        Self {
            partial: true,
            ..Self::default()
        }
    }

    fn summary(&self) -> String {
        let prefix = if self.partial { "升级后" } else { "" };
        format!(
            "{prefix}安排监察 {} 轮，首读合并 {} 轮，进度变化重查 {} 轮",
            self.scheduled, self.merged, self.superseded
        )
    }
}

pub(super) fn changed_fields(old: &Value, new: &Value) -> Vec<&'static str> {
    ["plan", "progress", "publicMessage", "firstFileChange"]
        .into_iter()
        .filter(|&k| old[k] != new[k])
        .collect()
}

impl State {
    pub(in crate::mission) fn bind_input(&mut self, phase: &str, epoch: u64) {
        // Held missions are not yet authorized. Only bind once, so pause,
        // reassignment or a replaced attachment cannot reopen an old check.
        if phase == "working" && matches!(self.input, InspectionInput::Scheduled) {
            self.input = InspectionInput::Unread(epoch);
        }
    }

    fn can_merge(&self, epoch: u64, lead: &Work) -> bool {
        matches!(self.input, InspectionInput::Unread(bound) if bound == epoch)
            && !self.repair_pending
            && self.receipt.is_null()
            && !self.pending()
            && self.rev == lead.rev
            && matches!(lead.status.as_str(), "running" | "done")
    }

    pub(super) fn present_input(&self, m: &Mission, lead: &Work, view: &mut Value) {
        if self.inspection_counts.scheduled > 0 {
            view["supervision"]["inspectionCounts"] = json!(self.inspection_counts);
            view["supervision"]["inspectionSummary"] = json!(self.inspection_counts.summary());
        }
        // Status is a pure snapshot. Never consume the inspector's read by
        // polling the board and never label a submitted receipt as accepted.
        if m.phase != "working" || self.stage != "checking" || self.repair_pending {
            return;
        }
        let inspector = &view["inspector"];
        let work_status = text(inspector, "status");
        let reported = !self.receipt.is_null();
        let (read, merged) = match &self.input {
            InspectionInput::Read { at, previous } => (Some(*at), !previous.is_null()),
            _ => (None, false),
        };
        let (state, label) = match work_status {
            "queued" => ("queued", "本轮监察排队中"),
            "starting" => ("starting", "正在启动本轮监察"),
            "running" if reported => ("reported", "已提交监察回执，等待本轮结束"),
            "running" if merged => ("checking", "已合并首读前的进度，等待监察结论"),
            "running" if read.is_some() => ("checking", "已读取材料，等待监察结论"),
            "running" if matches!(self.input, InspectionInput::Unread(_)) => {
                ("awaitingRead", "等待监察者首次读取材料")
            }
            "running" => ("checking", "本轮监察进行中"),
            "done" if reported => ("finishing", "本轮监察已结束，等待核对回执"),
            "done" => ("missingReport", "本轮监察已结束，未收到回执"),
            _ => ("interrupted", "本轮监察未正常结束，请核对工作状态"),
        };
        let mut summary = label.to_owned();
        let fields = changed_fields(&self.observations, &self.observation(lead));
        let pending = !fields.is_empty() && matches!(lead.status.as_str(), "running" | "done");
        if pending
            && self.can_merge(m.epoch, lead)
            && matches!(work_status, "queued" | "starting" | "running")
        {
            summary.push_str("，已有新进度待一并核查");
        } else if pending
            && matches!(
                state,
                "checking" | "reported" | "finishing" | "awaitingRead"
            )
        {
            summary.push_str("，进度已变，结论生效前将核对是否需要重查");
        }
        view["supervision"]["inspectionProgress"] = json!({
            "work":self.inspector,"rev":inspector["rev"],"leadRev":self.rev,
            "state":state,"readAt":read,"merged":merged,"changedFields":fields,"summary":summary
        });
    }
}

// The work, mission, observation, audit event and returned context share the
// tool transaction. A failed read rolls back. Repeated reads stay pinned even
// if the first read saw no changes. Never refresh on a report.
pub(in crate::mission) fn first_read(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
) -> Result<()> {
    let Some(s) = &mut m.supervision else {
        return Ok(());
    };
    let InspectionInput::Unread(_) = s.input else {
        return Ok(());
    };
    ensure!(
        m.phase == "working"
            && s.stage == "checking"
            && w.duty == "inspector"
            && w.mission == m.id
            && w.id == s.inspector
            && w.parent == lead.id
            && lead.duty == "lead"
            && lead.id == m.lead
            && lead.mission == m.id
            && s.rev == lead.rev
            && s.observations["lead"] == lead.id
            && s.observations["rev"] == lead.rev,
        "监察材料与本轮施工不匹配"
    );
    let eligible = s.can_merge(m.epoch, lead);
    let at = now();
    s.input = InspectionInput::Read {
        at,
        previous: Value::Null,
    };
    if !eligible {
        return Ok(());
    }
    let latest = s.observation(lead);
    if latest == s.observations {
        return Ok(());
    }
    // Keep displaced evidence for this inspector only. A later correction
    // must not make the problem that triggered this check disappear.
    let mut previous = json!({});
    let fields = changed_fields(&s.observations, &latest);
    for &key in &fields {
        let old = &s.observations[key];
        if !old.is_null() && old != "" {
            previous[key] = old.clone();
        }
    }
    let audit = json!({"work":w.id,"rev":w.rev,"leadRev":lead.rev,"fields":fields,
        "readAt":at,"observationSha256":hash(latest.to_string())});
    s.observations = latest;
    s.input = InspectionInput::Read { at, previous };
    s.inspection_counts.merged += 1;
    log(c, m, "supervision.merged", audit)
}
