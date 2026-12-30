//! A read-only member keeps the same transport across jobs. Authorize the
//! actual operation from this team's assignment and the current turn only.
use super::*;
pub(in crate::mission) mod questions;

fn brief(m: &Mission, t: &Team) -> Value {
    json!({"originalRequest":t.original,"userReason":t.reason,"actualController":m.owner,
           "structure":"team","goalSha256":t.goal})
}

fn role(t: &Team, i: usize) -> Result<&str> {
    if t.stage == "handoff" {
        return t
            .proposal
            .get(i)
            .map(String::as_str)
            .context("缺少待交接分工");
    }
    Ok(&t.members[i].role)
}

fn current_receipts(t: &Team) -> Vec<&Value> {
    t.members
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            !t.pending.contains(i)
                && p.role != "retired"
                && p.receipt.is_object()
                && p.receipt["work"] == p.work
                && p.receipt["role"] == p.role
        })
        .map(|(_, p)| &p.receipt)
        .collect()
}

pub(in crate::mission) fn lead_context(
    c: &Connection,
    m: &mut Mission,
    lead: &Work,
    v: &mut Value,
) -> Result<()> {
    ensure!(lead.id == m.lead && lead.duty == "lead", "非当前集成对话");
    let status = super::status(c, m, lead)?;
    let t = m.team.as_ref().context("没有团队")?;
    v["brief"] = brief(m, t);
    v["team"] = status;
    // Keep the full evidence trail visible to the controller, without resending
    // potentially hundreds of raw intervals on every builder context read.
    if t.v2
        && let Some(clock) = v["team"]["timing"].as_object_mut()
    {
        for key in ["members", "intervals", "idle", "waits"] {
            clock.remove(key);
        }
    }
    v["changeScope"] = json!(lead.change_scope);
    let receipts = current_receipts(t);
    v["contributions"] = json!(
        receipts
            .iter()
            .filter(|r| r["role"] == "builder")
            .collect::<Vec<_>>()
    );
    v["risks"] = json!(
        receipts
            .iter()
            .filter(|r| r["status"] == "risk")
            .collect::<Vec<_>>()
    );
    v["teamReceipts"] = json!(receipts);
    v["teamInstruction"] = json!(if v["team"]["mustAccept"] == true {
        "需由 A 核对拟接手的调度、未决事项与有效指令。确认后用 forge_team_accept 记录接手依据及下一步，重新读取分工。在生效前不行使新权限。"
    } else if t.stage == "correcting" {
        "当前仅允许复现并修正审计指出的问题，保护其余分支。核对反例与相邻正常样本，留下可复查证据后结束本轮，等待独立复核。不得申请新成员或自行解除阻塞。"
    } else if t.stage == "working" && t.v2 {
        "核对当前分工、所有回执、授权范围、反例和正常样本。只有 A 可在原副本集成。按实际要求完成剩余工作。平台负责增员、复核和到点审计，施工者只能报事实线索。"
    } else if t.stage == "working" {
        "核对现行分工和指令。只有 A 可在原副本集成。先验证贡献路径、正文、证据及影响，保护既有文件，核对风险和正常对照。到点或异常时先查原因，有独立审计价值才用 forge_team_request 提交原因和证据，不能指定新岗位。仅等待不请求增援。"
    } else {
        "正在审计、纠偏或交接。当前材料仅供核对，未生效的指令不得作为授权。不得自行定岗、解除阻塞、提交或交付。"
    });
    // The host increments the version when the batch becomes effective.
    // Reading an in-progress handoff cannot acknowledge that later version.
    let t = m.team.as_mut().unwrap();
    if t.stage == "working" || v["team"]["mustAccept"] == true {
        t.read_version = t.version;
    }
    Ok(())
}

fn identity(m: &Mission, t: &Team, i: usize, w: &Work, lead: &Work, job: &str) -> Value {
    json!({"mission":m.id,"version":t.version,"epoch":m.epoch,"work":w.id,"rev":w.rev,
        "seat":t.members[i].seat,"role":job,"leadRev":lead.rev,
        "thread":w.thread,"turn":w.turn,"instance":w.instance})
}

fn material(
    c: &Connection,
    m: &Mission,
    t: &Team,
    i: usize,
    w: &Work,
    lead: &Work,
    job: &str,
    phase: &str,
) -> Result<Value> {
    let mut v = json!({"missionContext":true,"mission":m.id,"goal":lead.goal,
        "criteria":lead.release_rules.as_ref().context("缺少验收要求")?.criteria,
        "changeScope":lead.change_scope,"brief":brief(m,t),"owner":m.owner,
        "epoch":m.epoch,"teamVersion":t.version,"leadRev":lead.rev});
    // Deliberately return from an allowlist before constructing ANY roster,
    // role proposal, review feedback, diagnosis or prior plan.
    if phase == "initial" {
        let mut facts = supervision::clockwork::audit_facts(c, m, lead)?;
        if t.v2 {
            facts["activeMs"] = json!(t.active_ms(c, m, now())?);
        }
        facts["leadStatus"] = json!(lead.status);
        facts["candidate"] = json!(lead.candidate_seq);
        facts["digest"] = json!(lead.digest);
        v["goal"] = json!(t.original);
        v["entryCheck"] = json!({"phase":"initial",
            "facts":facts,
            "instruction":"独立核对原始要求、当前目录的成果与一手事实。针对施工者可能忽略的相邻入口或边界找可复现的具体反例，区别真正的偏差与尚未完成的工作。先用 forge_first_check 提交 status、evidence、check。说明证据缺口，不预设解决办法。随后重读 forge_mission_context。"});
        return Ok(v);
    }
    let mut assignments = Vec::new();
    for (pos, p) in t.members.iter().enumerate() {
        let role = role(t, pos)?;
        assignments.push(json!({"seat":p.seat,"role":role,"work":p.work,
            "reservedFile":p.receipt.get("file")}));
    }
    v["assignments"] = json!(assignments);
    v["teamReceipts"] = json!(current_receipts(t));
    v["observations"] = json!({"plan":lead.plan,"publicMessage":clip(&lead.reply,4096)});
    if m.repair_feedback["rev"] == lead.rev {
        v["reviewFeedback"] = m.repair_feedback.clone();
    }
    if phase == "compare" {
        v["entryCheck"] = json!({"phase":"compare","initial":t.members[i].first,"correction":t.correction,
            "instruction":"独立核对旧路线、实际成果与纠偏证据。用 forge_route_audit 提交 outcome、evidence、action、need。给出原反例和正常对照。已做部分的局部缺陷选 local，根本假设错误选 route，单纯未完成不算错误。若已修复或方向正确选 clear。按待办实际情况填写 need，有独立文件可交付选 build 并指出文件和边界，需分项检查选 inspect，无剩余可独立工作选 wait。不得预定岗位。提交后结束本轮。"});
        v["history"] = json!(history(c, m, 12)?);
        if t.v2 && w.profile.contains("[team-load-v2]") {
            v["entryCheck"]["remainingInstruction"] = json!(
                "明确有可独立验证的剩余工作时，请附 remaining。file 是可独立交付的单个授权文件，verification 写明可执行的验收方法。checks 只计下一阶段必须完成的分项检查，covered 计原班届时有能力覆盖的数量，含已经排期且确能完成的核查。待写的条目数不能直接充当检查缺口，尚未开始也不等于原班无力检查。请在 evidence 说明缺口依据。确有可核对依据时可同时给 soloMs、splitMs，分别是原班和分工含交接后的预计剩余关键路径毫秒。无依据请省略估时。岗位由平台决定。"
            );
        }
    } else {
        v["assignment"] = json!({"seat":t.members[i].seat,"role":job,"stage":t.stage,
        "instructions":match job {
            "builder"=>"按分工完成一个独立文件，使用 forge_contribution 提交授权内相对路径、完整正文和验证方式。避开其他人的路径，交由 A 验证集成。",
            "inspector"=>"按分工核查具体反例和相邻正常用法，用 forge_inspection 提交依据及必要修正。",
            "lead"=>"施工兼主控。用 forge_direction 提交具体实现、协调方案、验证方式和依据。只读，交由 A 集成。",
            "controller"=>"用 forge_direction 提交分工、验证方式和依据。交接生效前无权取代已有主控。",
            _=>bail!("未知职责")
        }});
        v["audit"] = t.audit.clone();
        if t.v2
            && t.audit["work"] == w.id
            && job == "builder"
            && t.audit["remaining"]["file"].is_string()
        {
            v["assignment"]["file"] = t.audit["remaining"]["file"].clone();
            v["assignment"]["verification"] = t.audit["remaining"]["verification"].clone();
        }
        if t.v2
            && job == "inspector"
            && t.stage == "handoff"
            && t.audit["work"] == w.id
            && t.members[i].role == "auditor"
            && t.audit["remaining"].is_object()
        {
            let need = &t.audit["remaining"];
            v["assignment"]["coverage"] = json!({"required":need["checks"],"coveredByOthers":need["covered"],
                "focusFile":need["file"],"verification":need["verification"]});
            v["assignment"]["instructions"] = json!(
                "只读监察。按 coverage 中的检查范围和验收方法核对首项实际缺口、反例和相邻正常样本。focusFile 是核查对象，不授予写权。用 forge_inspection 区分已验证的证据和仍待验证的项目。目标尚未形成时核对可验证的前置条件，不得将缺失的材料报为已覆盖。"
            );
        }
    }
    verification::feedback(c, m, w, &mut v)?;
    Ok(v)
}

fn on_read(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
    i: usize,
    job: &str,
    phase: &str,
    id: &Value,
) -> Result<Value> {
    if phase == "initial"
        && let Some(previous) = last_read(c, w)?
        && previous["identity"] == *id
        && previous["phase"] == "initial"
    {
        ensure!(previous["blind"].is_object(), "首读记录不完整");
        return Ok(previous["blind"].clone());
    }
    let v = material(c, m, m.team.as_ref().unwrap(), i, w, lead, job, phase)?;
    let mut v = v;
    if let Some(digest) = super::lock::snapshot(c, w)? {
        v["currentCopy"] = json!({"digest":digest,"readOnly":true,"revision":w.rev});
        if phase == "compare"
            && let Some(proof) = verification::entry_record(c, m, w, lead, &digest)?
        {
            v["entryCheck"]["platformReplay"] = proof;
        }
    }
    let p = &mut m.team.as_mut().unwrap().members[i];
    p.read = true;
    if phase == "compare" {
        p.compared = true;
    }
    // A boolean alone cannot attest that this specific turn saw the material.
    let mut proof = json!({"identity":id,"phase":phase});
    if phase == "initial" {
        proof["blind"] = v.clone();
    }
    store::record(c, w, "team.material", proof)?;
    Ok(v)
}

fn last_read(c: &Connection, w: &Work) -> Result<Option<Value>> {
    let body:Option<String>=c.query_row(
        "SELECT body FROM events WHERE work=? AND rev=? AND kind='team.material' ORDER BY seq DESC LIMIT 1",
        params![w.id,w.rev],|r|r.get(0)).optional()?;
    Ok(body.as_deref().map(serde_json::from_str).transpose()?)
}

fn require_read(c: &Connection, w: &Work, id: &Value, phase: &str) -> Result<()> {
    let last = last_read(c, w)?.context("请先读取本轮任务")?;
    ensure!(
        last["identity"] == *id && last["phase"] == phase,
        "请先读取当前版本及阶段的材料"
    );
    Ok(())
}

fn fields(args: &Value, n: usize) -> Result<()> {
    ensure!(
        args.as_object().is_some_and(|v| v.len() == n),
        "回执字段不匹配"
    );
    Ok(())
}

fn duty_receipt(t: &Team, lead: &Work, job: &str, name: &str, args: &Value) -> Result<Value> {
    match (job, name) {
        ("builder", "forge_contribution") => {
            fields(args, 3)?;
            let file = crate::scope::relative(&required(args, "file", 1024)?)
                .context("需要项目内相对路径")?;
            ensure!(crate::scope::permits(lead, &file), "协作成果超出授权范围");
            ensure!(
                !t.members.iter().any(|p| p.receipt["file"]
                    .as_str()
                    .is_some_and(|f| f.to_lowercase() == file.to_lowercase())),
                "此文件已由其他成员交回，请保留原回执并重新协调分工"
            );
            let content = args["content"]
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.len() <= 32768)
                .context("文件正文应为 1 至 32768 字节")?;
            Ok(
                json!({"file":file,"content":content,"verification":required(args,"verification",4096)?}),
            )
        }
        ("inspector", "forge_inspection") => {
            fields(args, 3)?;
            let status = required(args, "status", 16)?;
            ensure!(matches!(status.as_str(), "clear" | "risk"), "无效监察结论");
            let advice = args["advice"].as_str().context("缺少建议")?;
            ensure!(
                advice.len() <= 4096 && (status == "clear" || !advice.trim().is_empty()),
                "风险须给出具体修正"
            );
            Ok(json!({"status":status,"evidence":required(args,"evidence",4096)?,"advice":advice}))
        }
        ("controller" | "lead", "forge_direction") => {
            fields(args, 3)?;
            Ok(
                json!({"plan":required(args,"plan",8192)?,"verification":required(args,"verification",4096)?,"reason":required(args,"reason",4096)?}),
            )
        }
        _ => bail!("当前成员不得提交其他职责的回执"),
    }
}

pub(in crate::mission) fn tool(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
    name: &str,
    args: &Value,
) -> Result<Value> {
    ensure!(
        m.phase == "working"
            && w.duty == "builder"
            && w.parent == m.lead
            && lead.id == m.lead
            && w.mission == m.id
            && !w.thread.is_empty()
            && !w.turn.is_empty()
            && !w.instance.is_empty(),
        "团队对话身份或阶段已失效"
    );
    let t = m.team.as_ref().context("没有团队")?;
    let i = t
        .members
        .iter()
        .position(|p| p.work == w.id)
        .context("对话未登记")?;
    let p = &t.members[i];
    let job = role(t, i)?.to_owned();
    let is_audit = job == "auditor";
    let phase = if is_audit {
        ensure!(t.stage == "audit" && t.audit.is_null(), "本轮审计已关闭");
        if p.first.is_null() {
            "initial"
        } else {
            let first = &p.first;
            // Explicit retry and independent re-check keep the original
            // assessment on this thread. Each follow must read again and
            // issue a fresh audit under its own live claim.
            let follow = first["rev"].as_u64().is_some_and(|r| r < w.rev)
                && (t.retry_stage == "audit" || !t.correction.trim().is_empty());
            let corrected = follow
                && !t.correction.trim().is_empty()
                && t.audit_rev == lead.rev
                && first["leadRev"].as_u64().is_some_and(|r| r < lead.rev);
            ensure!(
                first["work"] == w.id
                    && first["thread"] == w.thread
                    && first["mission"] == m.id
                    && (first["leadRev"] == lead.rev || corrected)
                    && first["seat"] == p.seat
                    && (first["identity"] == identity(m, t, i, w, lead, &job) || follow),
                "初判与本轮身份不符，请重新核对"
            );
            "compare"
        }
    } else {
        ensure!(
            (matches!(t.stage.as_str(), "working" | "handoff" | "internal")
                || (t.v2 && t.stage == "audit" && t.pending.contains(&i)))
                && job != "retired"
                && p.receipt.is_null(),
            "不是可提交的在岗成员或已经交回成果"
        );
        "duty"
    };
    let id = identity(m, t, i, w, lead, &job);
    if name == "forge_mission_context" {
        fields(args, 0)?;
        return on_read(c, m, w, lead, i, &job, phase, &id);
    }
    ensure!(p.read, "请先读取本轮任务");
    require_read(c, w, &id, phase)?;
    let (event, mut record) = match phase {
        "initial" => {
            ensure!(name == "forge_first_check", "先提交独立初判");
            fields(args, 3)?;
            let status = required(args, "status", 16)?;
            ensure!(matches!(status.as_str(), "clear" | "risk"), "无效初判");
            (
                "team.first",
                json!({"status":status,"evidence":required(args,"evidence",4096)?,"check":required(args,"check",4096)?}),
            )
        }
        "compare" => {
            ensure!(
                name == "forge_route_audit" && p.compared,
                "重读材料后只能提交路线审计"
            );
            let remaining = if t.v2 && args.get("remaining").is_some() {
                fields(args, 5)?;
                policy::remaining(&args["remaining"], lead, t)?
            } else {
                fields(args, 4)?;
                Value::Null
            };
            let outcome = required(args, "outcome", 32)?;
            let need = required(args, "need", 32)?;
            ensure!(
                matches!(
                    outcome.as_str(),
                    "clear" | "local" | "route" | "power" | "insufficient"
                ) && matches!(
                    need.as_str(),
                    "build" | "inspect" | "coordinate" | "merge" | "wait"
                ),
                "无效审计结论或需求"
            );
            let mut result = json!({"outcome":outcome,"need":need,"evidence":required(args,"evidence",4096)?,"action":required(args,"action",4096)?});
            if remaining.is_object() {
                result["remaining"] = remaining;
            }
            ("team.audit", result)
        }
        _ => {
            let receipt = duty_receipt(t, lead, &job, name, args)?;
            if t.v2
                && job == "builder"
                && t.audit["work"] == w.id
                && t.audit["remaining"]["file"].is_string()
            {
                ensure!(
                    receipt["file"] == t.audit["remaining"]["file"],
                    "首次履职须交回本轮评估的独立文件"
                );
            }
            ("team.receipt", receipt)
        }
    };
    record
        .as_object_mut()
        .unwrap()
        .extend(id.as_object().unwrap().clone());
    record["identity"] = id;
    if let Some(digest) = super::lock::snapshot(c, w)? {
        record["snapshot"] = json!(digest);
    }
    record["at"] = json!(now());
    let t = m.team.as_mut().unwrap();
    match phase {
        "initial" => t.members[i].first = record.clone(),
        "compare" => t.audit = record.clone(),
        _ => t.members[i].receipt = record.clone(),
    }
    log(c, m, event, record)?;
    Ok(json!({"recorded":true,"next":if phase=="initial" {"forge_mission_context"}else{"end"}}))
}
