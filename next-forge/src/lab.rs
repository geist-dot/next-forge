//! A local Responses fixture. Only a loopback port, an isolated CLI home and synthetic tool requests.
use crate::*;
use anyhow::bail;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use store::{Work, db, record};
mod verification;

pub struct Lab(Arc<AtomicBool>);
impl Drop for Lab {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub fn configure(cmd: &mut Command, w: &Work, dev: &str) -> Result<Lab> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let profile = w.dir().join("user");
    let home = profile.join(".codex");
    let sys = env::var("SystemRoot")?;
    for p in ["", "app", "local", "tmp", ".codex"] {
        fs::create_dir_all(profile.join(p))?;
    }
    let path = env::join_paths([
        PathBuf::from(&sys).join("System32"),
        PathBuf::from(&sys),
        PathBuf::from(&sys).join("System32/WindowsPowerShell/v1.0"),
    ])?;
    cmd.env_clear()
        .env("PATH", path)
        .env("SystemRoot", &sys)
        .env("WINDIR", &sys)
        .env("COMSPEC", format!(r"{sys}\System32\cmd.exe"))
        .env("USERPROFILE", &profile)
        .env("HOME", &profile)
        .env("APPDATA", profile.join("app"))
        .env("LOCALAPPDATA", profile.join("local"))
        .env("TEMP", profile.join("tmp"))
        .env("TMP", profile.join("tmp"))
        .env("CODEX_HOME", &home)
        .env("CODEX_DISABLE_TELEMETRY", "1")
        .env("CODEX_DISABLE_UPDATE_CHECK", "1")
        .env("NO_PROXY", "127.0.0.1,localhost");
    for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(k, "http://127.0.0.1:1");
    }
    let segment = id();
    fs::write(
        home.join("config.toml"),
        format!(
            r#"model_provider="fixture"
check_for_update_on_startup=false
cli_auth_credentials_store="file"
[windows]
sandbox="unelevated"
[analytics]
enabled=false
[feedback]
enabled=false
[model_providers.fixture]
name="Forge local fixture"
base_url="http://127.0.0.1:{port}/{segment}/v1"
wire_api="responses"
"#
        ),
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let dev = dev.to_owned();
    let w = w.clone();
    thread::spawn(move || {
        let requests = Arc::new(AtomicUsize::new(0));
        while !flag.load(Ordering::Acquire) {
            if let Ok((s, _)) = listener.accept() {
                let requests = requests.clone();
                let (w, dev, seg) = (w.clone(), dev.clone(), segment.clone());
                thread::spawn(move || {
                    let _ = serve(s, &w, &dev, &seg, &requests);
                });
            } else {
                thread::sleep(Duration::from_millis(15))
            }
        }
    });
    Ok(Lab(stop))
}

// A mission uses the real dynamic tool path in the isolated Codex process.
// Only the choice of the next Responses item is scripted by the lab.
fn mission_item(
    c: &rusqlite::Connection,
    w: &Work,
    input: &[Value],
    marker: &str,
    n: usize,
    req: &mut Value,
) -> Result<Option<Value>> {
    let call = |suffix: &str, name: &str, args: Value| {
        json!({"type":"function_call","name":name,"id":format!("fc{n}"),
               "call_id":format!("{marker}_{suffix}"),"status":"completed","arguments":args.to_string()})
    };
    let reply = |body: &str| {
        json!({"id":format!("msg{n}"),"type":"message","role":"assistant",
               "content":[{"type":"output_text","text":body}]})
    };
    // Responses may encode a dynamic tool result as text or input_text items.
    // Match a positive receipt from this work and revision, never its prompt.
    let output = |suffix: &str| -> Option<Value> {
        let id = format!("{marker}_{suffix}");
        let item = input.iter().find(|item| {
            text(item, "type") == "function_call_output" && text(item, "call_id") == id
        })?;
        let value = &item["output"];
        let body = value.as_str().or_else(|| {
            value
                .as_array()?
                .iter()
                .find_map(|item| item["text"].as_str())
        })?;
        serde_json::from_str(body).ok()
    };
    let team = w.profile.starts_with("[NEXT-FORGE:team:");
    if team && w.duty == "builder" {
        if n == 1 {
            return Ok(Some(call("context", "forge_mission_context", json!({}))));
        }
        let mut ctx = output("context").context("缺少团队任务书")?;
        ensure!(
            ctx["mission"] == w.mission && ctx["brief"]["structure"] == "team",
            "团队不匹配"
        );
        if ctx["entryCheck"]["phase"] == "initial" {
            ensure!(
                [
                    "team",
                    "assignments",
                    "assignment",
                    "history",
                    "reviewFeedback",
                    "observations",
                    "contributions",
                    "teamReceipts",
                    "audit"
                ]
                .iter()
                .all(|k| ctx.get(*k).is_none())
                    && ctx["entryCheck"].get("role").is_none(),
                "首读收到旧意见或预设岗位"
            );
            if n == 2 {
                req["entryPhase"] = json!("initial");
                return Ok(Some(call(
                    "first",
                    "forge_first_check",
                    json!({"status":"clear",
                    "evidence":"原要求是留下可核验的记录，未指定必须由哪个对话制作。",
                    "check":"核对现有记录、遗漏和实际重复劳动。"}),
                )));
            }
            ensure!(
                output("first").is_some_and(|v| v["recorded"] == true),
                "缺少独立首查回执"
            );
            if n == 3 {
                return Ok(Some(call("compare", "forge_mission_context", json!({}))));
            }
            ctx = output("compare").context("缺少团队交接材料")?;
            ensure!(ctx["entryCheck"]["phase"] == "compare", "初判后未开放交接");
        }
        if ctx["entryCheck"]["phase"] == "compare" {
            if let Some(audit) = output("audit") {
                ensure!(audit["recorded"] == true, "团队审计未登记");
                req["auditReceipt"] = json!(true);
                return Ok(Some(reply("审计已登记，本轮结束，未执行其他岗位工作。")));
            }
            let goal = text(&ctx, "goal");
            let marked = |s: &str| goal.contains(&format!("[team:{s}]"));
            let corrected = !text(&ctx["entryCheck"], "correction").trim().is_empty();
            let outcome = if corrected {
                "clear"
            } else {
                ["local", "route", "power", "insufficient"]
                    .into_iter()
                    .find(|s| marked(s))
                    .unwrap_or("clear")
            };
            let need = ["inspect", "coordinate", "merge", "wait"]
                .into_iter()
                .find(|s| marked(s))
                .unwrap_or("build");
            let (evidence, action) = match outcome {
                "local" => (
                    "第二份记录内部编号和文件名不符。",
                    "修复该记录，复查相邻编号。",
                ),
                "route" => (
                    "当前两条线重复制作同一记录，遗漏连续性核查。",
                    "合并重复分支并独立核对连续编号。",
                ),
                "power" => (
                    "两份指令分别要求保留和替换同一记录。",
                    "暂停争议修改，由实际控制者确认有效指令。",
                ),
                "insufficient" => ("缺少可读取的文件内容。", "取得原始文件并核对实际编号。"),
                _ if corrected => (
                    "已对照本次复核证据，原问题已排除。",
                    "保留原约定，复查记录。",
                ),
                _ => (
                    "原始目标与当前记录核查方向一致。",
                    "按缺项分工，保护已有记录。",
                ),
            };
            req["entryPhase"] = json!("compare");
            req["auditOutcome"] = json!(outcome);
            return Ok(Some(call(
                "audit",
                "forge_route_audit",
                json!({
                "outcome":outcome,"need":need,"evidence":evidence,"action":action}),
            )));
        }
        let seat = text(&ctx["assignment"], "seat");
        let role = text(&ctx["assignment"], "role");
        req["teamDuty"] = json!(role);
        if let Some(v) = output("report") {
            ensure!(v["recorded"] == true, "未取得岗位回执");
            req["teamReceipt"] = json!(true);
            return Ok(Some(reply("已按当前分工提交回执。")));
        }
        let report = match role {
            "builder" => call(
                "report",
                "forge_contribution",
                json!({"file":format!("team-{seat}.md"),
                "content":team_record(seat),"verification":"重新打开协作记录，核对文件名与正文标注的席位。"}),
            ),
            "inspector" => call(
                "report",
                "forge_inspection",
                json!({"status":"clear","evidence":"记录按席位命名，当前分工无重复文件。","advice":""}),
            ),
            "lead" | "controller" => call(
                "report",
                "forge_direction",
                json!({"plan":"保留分项记录，由 A 在原副本集成。",
                "verification":"逐份打开核对席位和内容。","reason":"同一文件只保留一个提交来源。"}),
            ),
            _ => bail!("演练未收到有效分工"),
        };
        return Ok(Some(report));
    }
    match w.duty.as_str() {
        "controller" | "inspector" | "builder" => {
            if n == 1 {
                return Ok(Some(call("context", "forge_mission_context", json!({}))));
            }
            let mut context = output("context").context("演练角色未收到真实任务书")?;
            ensure!(
                context["mission"] == w.mission && context["brief"]["originalRequest"].is_string(),
                "演练角色任务书不匹配"
            );
            // New adaptive seats must actually use both context reads, not
            // synthesize the handoff or inherit an earlier turn's opinion.
            let entering = context["entryCheck"]["phase"] == "initial";
            if entering {
                ensure!(
                    context["entryCheck"]["role"] == w.duty
                        && [
                            "supervision",
                            "reviewFeedback",
                            "verificationFeedback",
                            "history",
                            "contribution",
                            "controllerAnswer"
                        ]
                        .iter()
                        .all(|key| context.get(*key).is_none()),
                    "首读混入旧意见或身份不匹配"
                );
                if n == 2 {
                    req["entryPhase"] = json!("initial");
                    return Ok(Some(call(
                        "first",
                        "forge_first_check",
                        json!({"status":"clear","evidence":"原要求按编号保留检查记录，未见要求删除旧记录。",
                               "check":"核对每个编号的实际文件，不能只看最后一份。"}),
                    )));
                }
                ensure!(
                    output("first").is_some_and(|v| v["recorded"] == true),
                    "缺少首次独立判断回执"
                );
                if n == 3 {
                    req["entryPhase"] = json!("recorded");
                    return Ok(Some(call("compare", "forge_mission_context", json!({}))));
                }
                context = output("compare").context("缺少交接材料")?;
                ensure!(
                    context["mission"] == w.mission
                        && context["entryCheck"]["phase"] == "compare"
                        && context["supervision"].is_object(),
                    "交接材料不匹配"
                );
                req["entryPhase"] = json!("compare");
                if n == 4 {
                    return Ok(Some(call(
                        "audit",
                        "forge_route_audit",
                        json!({"outcome":"clear",
                            "evidence":"旧方案与原始要求都保留已有编号，补缺不需要更换验收标准。",
                            "action":"按退修依据查漏补缺，逐份核对记录及实际编号。"}),
                    )));
                }
                ensure!(
                    output("audit").is_some_and(|v| v["recorded"] == true),
                    "缺少路线审计回执"
                );
                req["entryPhase"] = json!("audited");
            }
            let stage = text(&context["supervision"], "stage");
            req["supervisionStage"] = json!(stage);
            let preflight = context["supervision"]["repairPending"] == true;
            if preflight {
                req["repairReview"] = context["reviewFeedback"].clone();
                if context["verificationFeedback"].is_object() {
                    req["machineFailure"] = context["verificationFeedback"].clone();
                }
            }
            if n == (if entering { 5 } else { 2 }) {
                let item = if w.duty == "inspector" {
                    let early = stage == "inspecting";
                    let risk = preflight
                        && context["brief"]["structure"] == "small"
                        && env::var("NEXT_FORGE_LAB_REPAIR").as_deref() == Ok("1");
                    if risk && context["verificationFeedback"].is_object() {
                        return Ok(Some(call(
                            "report",
                            "forge_inspection",
                            json!({
                                "status":"risk","evidence":context["verificationFeedback"]["facts"],
                                "advice":"不要只修单个样例。按各项金额求和，保留空订单为零的行为。"
                            }),
                        )));
                    }
                    call(
                        "report",
                        "forge_inspection",
                        json!({
                            "status":if early || risk {"risk"}else{"clear"},
                            "evidence":if risk {"只查第二份文件存在，无法证明第一份记录仍保留"}else if early{"草案只检查文件名"}else{"演练中没有其他已知偏离"},
                            "advice":if risk {"保留首轮记录，核对两份内容"}else if early{"补充实际打开并核对文件内容"}else{""}
                        }),
                    )
                } else if w.duty == "builder" {
                    ensure!(stage == "contributing", "协作施工阶段不匹配");
                    call(
                        "report",
                        "forge_contribution",
                        json!({"file":THIRD_FILE,"content":THIRD_BODY,"verification":THIRD_CHECK}),
                    )
                } else if entering {
                    call(
                        "report",
                        "forge_direction",
                        json!({"plan":"按原定编号补交缺项并保留已有记录",
                               "verification":"逐份打开记录，核对文件名和内部编号",
                               "reason":"对照退修反馈，只检查一份记录无法排除中间缺项"}),
                    )
                } else {
                    let corrected = context["supervision"]["finding"]["status"] == "risk";
                    call(
                        "report",
                        "forge_direction",
                        json!({"plan":"交付可打开的检查记录",
                        "verification":if corrected {"打开文件并核对实际内容"}else{"检查文件名"},
                        "reason":if corrected {"按独立意见补验"}else{"演练初稿"}}),
                    )
                };
                return Ok(Some(item));
            }
            let ok = output("report").is_some_and(|v| v["recorded"] == true);
            req["supervisionReceipt"] = json!(ok);
            return Ok(Some(reply(if ok {
                "已提交本轮判断"
            } else {
                "未收到提交回执"
            })));
        }
        "consult" => Ok(Some(reply(
            "本地核对演练。原需求没有要求联机挂起，建议以桌面演示实际入口为准，不将联机挂起列为前置条件。",
        ))),
        "review" => {
            let lead = store::load(c, &w.parent)?;
            if verification::seeded(&lead) {
                if n == 1 {
                    return Ok(Some(call("context", "forge_mission_context", json!({}))));
                }
                let context = output("context").context("演练未收到复验上下文")?;
                let proof = &context["verification"];
                req["verification"] = proof.clone();
                if n > 2 {
                    let ok = output("verdict").is_some_and(|v| v["recorded"] == true);
                    req["verdictResult"] = json!(ok);
                    return Ok(Some(reply(if ok {
                        "已逐项提交"
                    } else {
                        "未能提交"
                    })));
                }
                let source = fs::read_to_string(PathBuf::from(&w.path).join(SAMPLE))?;
                let actual = source.trim() == SUM
                    && proof["mission"] == w.mission
                    && proof["digest"] == lead.digest
                    && proof["seq"] == lead.candidate_seq
                    && proof["receipt"]["suite"]["cleanup"] == "done"
                    && proof["receipt"]["state"] == "passed";
                let checks=context["criteria"].as_array().context("缺少复核标准")?.iter().map(|criterion|
                    json!({"criterion":criterion,"status":if actual{"pass"}else{"fail"},
                        "actual":source.trim(),"evidence":format!("{SAMPLE} SHA256 {}；受管运行 {}",hash(&source),text(&proof["receipt"],"run"))})
                ).collect::<Vec<_>>();
                return Ok(Some(call(
                    "verdict",
                    "forge_verdict",
                    json!({"checks":checks}),
                )));
            }
            if team && n == 1 {
                return Ok(Some(call("context", "forge_mission_context", json!({}))));
            }
            if team && n == 2 {
                let ctx = output("context").context("独立终审必须先读取本版材料")?;
                ensure!(
                    ctx["sealed"]["digest"] == lead.digest
                        && ctx["sealed"]["seq"] == lead.candidate_seq
                        && ctx.get("team").is_none()
                        && ctx.get("reviewFeedback").is_none(),
                    "终审材料与当前候选不一致"
                );
                req["reviewedCandidate"] = ctx["sealed"].clone();
            }
            let returned = output("verdict").is_some_and(|v| v["recorded"] == true);
            req["verdictResult"] = json!(returned);
            if returned || n > if team { 2 } else { 1 } {
                return Ok(Some(reply(if returned {
                    "本地复核演练结束，逐项结论以 forge_verdict 回执为准。"
                } else {
                    "未收到复核工具回执。"
                })));
            }
            let decision = lead.rev == 1 && lead.goal.starts_with("[lab-decision]");
            let rules = lead.release_rules.context("缺少演练复核标准")?;
            if team && !lead.goal.starts_with("[lab-") {
                let file = format!("checkpoint-{}.md", lead.rev);
                let body =
                    fs::read_to_string(PathBuf::from(&w.path).join(&file)).unwrap_or_default();
                let pass = body.contains(&format!("核验 {}", lead.rev));
                let checks:Vec<_>=rules.criteria.iter().map(|criterion|json!({"criterion":criterion,
                    "status":if pass{"pass"}else{"fail"},"actual":if pass{"本轮记录可读取且编号一致"}else{"本轮记录缺少对应编号"},
                    "evidence":format!("{file} SHA256 {}",hash(&body))})).collect();
                return Ok(Some(call(
                    "verdict",
                    "forge_verdict",
                    json!({"checks":checks}),
                )));
            }
            // Explicit lab cases ask for one or three numbered records. The
            // default fixture still checks exactly checkpoint-2.md.
            let target = if lead.goal.starts_with("[lab-checkpoint-1]") {
                1
            } else if lead.goal.starts_with("[lab-checkpoint-3]") {
                3
            } else {
                2
            };
            let present: Vec<_> = (1..=target)
                .filter(|i| {
                    PathBuf::from(&w.path)
                        .join(format!("checkpoint-{i}.md"))
                        .is_file()
                })
                .collect();
            let found = present.contains(&target);
            let checks: Vec<_> = rules.criteria.iter().map(|criterion| {
                if decision {
                    return json!({"criterion":criterion,"status":"blocked",
                        "actual":"演练需要主控确认是否采用第二轮编号 checkpoint-2.md，保留首轮记录。",
                        "evidence":"首轮检查记录已交回，演练目标要求先确认后续编号。"});
                }
                if target != 2 {
                    return json!({"criterion":criterion,"status":if present.len() == target {"pass"} else {"fail"},
                        "actual":format!("约定连续保留 1 至 {target} 轮记录，本版实际编号为 {present:?}"),
                        "evidence":format!("逐项检查演练副本根目录的 checkpoint-1.md 至 checkpoint-{target}.md")});
                }
                json!({"criterion":criterion,"status":if found {"pass"} else {"fail"},
                    "actual":if found {"演练副本已有第二轮核验记录"} else {"缺少第二轮核验记录，请补充"},
                    "evidence":"演练副本根目录的 checkpoint-2.md 文件存在性检查"})
            }).collect();
            Ok(Some(call(
                "verdict",
                "forge_verdict",
                json!({"checks":checks}),
            )))
        }
        "lead" => {
            let context = output("context")
                .filter(|v| v["missionContext"] == true && v["mission"] == w.mission);
            req["missionContextResult"] = json!(context.is_some());
            if let Some(ctx) = &context
                && ctx["verificationFeedback"].is_object()
            {
                req["machineFailure"] = ctx["verificationFeedback"].clone();
            }
            req["consultResult"] = json!(
                context
                    .as_ref()
                    .is_some_and(|v| v["consult"]["status"] == "done")
            );
            req["submissionResult"] = json!(
                context
                    .as_ref()
                    .is_some_and(|v| v["submission"].is_object())
            );
            let delegated = output("delegate").is_some_and(|v| v["delegated"] == true);
            req["delegateResult"] = json!(delegated);
            if n == 1 {
                return Ok(Some(call("context", "forge_mission_context", json!({}))));
            }
            if team && !verification::seeded(w) && !w.goal.starts_with("[lab-question]") {
                let mut ctx = context.as_ref().context("集成者未取得团队状态")?;
                let mut latest = output("latest");
                // A team notice can interrupt a Responses stream before the tool
                // is executed. Advance the offline script only on receipts for
                // this work/revision, never on the number of HTTP requests.
                let observed = |suffix: &str| {
                    let call_id = format!("{marker}_{suffix}");
                    input.iter().any(|item| {
                        item["call_id"] == call_id && text(item, "type").ends_with("output")
                    })
                };
                ensure!(n <= 24, "演练超过本轮允许的请求数");
                let accepted;
                let initial_accept = ctx["team"]["mustAccept"] == true;
                if initial_accept
                    || latest
                        .as_ref()
                        .is_some_and(|v| v["team"]["mustAccept"] == true)
                {
                    if !observed("accept") {
                        return Ok(Some(call(
                            "accept",
                            "forge_team_accept",
                            json!({
                                "reason":"已核对团队提出的分工及待集成材料，沿用原约定。",
                                "nextAction":"重读已生效分工，逐份核对并集成独立记录。"
                            }),
                        )));
                    }
                    req["teamAccept"] = output("accept").context("未取得 A 接权回执")?;
                    if !observed("accepted") {
                        return Ok(Some(call("accepted", "forge_mission_context", json!({}))));
                    }
                    accepted = output("accepted").context("接权后未重读当前分工")?;
                    ensure!(
                        accepted["mission"] == w.mission && accepted["team"]["mustAccept"] != true,
                        "接权后的团队不匹配或仍待确认"
                    );
                    if initial_accept {
                        ctx = &accepted;
                    } else {
                        latest = Some(accepted);
                    }
                }
                let status = &ctx["team"];
                req["teamVersion"] = status["version"].clone();
                let independent = status["policyVersion"] == 2;
                if status["stage"] == "correcting" {
                    if independent {
                        // A correction is a real edit in the isolated lab copy.
                        // The original auditor still has to recheck it before assignment.
                        let initial = !observed("correction");
                        let changes = team_patch(w, ctx, initial)?;
                        if initial {
                            ensure!(!changes.is_empty(), "演练纠偏缺少本轮修改");
                            return Ok(Some(
                                json!({"type":"custom_tool_call","name":"apply_patch",
                                "status":"completed","call_id":format!("{marker}_correction"),
                                "id":format!("ctc{n}"),
                                "input":format!("*** Begin Patch\n{changes}*** End Patch")}),
                            ));
                        }
                        ensure!(changes.is_empty(), "未核实本轮纠偏记录");
                    }
                    req["teamCorrected"] = json!(true);
                    return Ok(Some(reply(
                        "本地纠偏演练已复核反例及相邻正常样本，保留原有记录，等待独立复核。",
                    )));
                }
                if !observed("request")
                    && !observed("plan")
                    && ((w.rev == 1 && w.goal.contains("[team:request]"))
                        || (!independent && status["due"] == true))
                {
                    return Ok(Some(call(
                        "request",
                        "forge_team_request",
                        json!({
                        "reason":"需要独立核对当前分工和重复劳动",
                        "evidence":"演练发现两份检查计划同时指向同一份核验记录，需核实是否重复。"}),
                    )));
                }
                if observed("request") {
                    let v = output("request").context("缺少团队线索回执")?;
                    if independent {
                        ensure!(
                            v["recorded"] == true && v["hired"] == false,
                            "上报线索不应派人"
                        );
                        req["teamRequest"] = v;
                        // A recorded fact does not suspend the current assignment.
                        // Continue through the normal plan, patch and verification.
                    } else {
                        req["teamRequest"] = v;
                        return Ok(Some(reply("已申请独立核对，等待本轮重评。")));
                    }
                }
                if status["stage"] != "working" {
                    return Ok(Some(reply("先保留现有证据，本轮不启用未生效分工。")));
                }
                if !observed("plan") {
                    return Ok(Some(call(
                        "plan",
                        "forge_publish_plan",
                        json!({"plan":"核对当前分工、记录及证据，按文件名和席位验证后交付。"}),
                    )));
                }
                ensure!(
                    output("plan")
                        .is_some_and(|v| v["published"] == true && v["revision"] == w.rev),
                    "未取得本轮计划回执"
                );
                if observed("patch") && !observed("latest") {
                    return Ok(Some(call("latest", "forge_mission_context", json!({}))));
                }
                if observed("latest") {
                    ensure!(
                        latest.as_ref().is_some_and(|v| v["mission"] == w.mission),
                        "交付前未读取当前团队材料"
                    );
                }
                let ctx = latest.as_ref().unwrap_or(ctx);
                if ctx["team"]["stage"] != "working" {
                    return Ok(Some(reply("分工正在变更，保留现有材料。")));
                }
                req["teamVersion"] = ctx["team"]["version"].clone();
                let patch_id = format!("{marker}_patch");
                if !observed("patch") || !observed("integrate") {
                    let changes = team_patch(w, ctx, !observed("patch"))?;
                    if !changes.is_empty() {
                        let id = if !observed("patch") {
                            patch_id.clone()
                        } else {
                            format!("{marker}_integrate")
                        };
                        return Ok(Some(json!({"type":"custom_tool_call","name":"apply_patch",
                            "status":"completed","call_id":id,"id":format!("ctc{n}"),
                            "input":format!("*** Begin Patch\n{changes}*** End Patch")})));
                    }
                }
                ensure!(
                    input
                        .iter()
                        .any(|v| v["call_id"] == patch_id && text(v, "type").ends_with("output"))
                        && team_patch(w, ctx, false)?.is_empty(),
                    "集成文件缺少补丁回执或未核实"
                );
                req["teamVerified"] = json!(true);
                return Ok(Some(reply("已核对当前分工和各份实际记录。")));
            }
            // A retains the only writable copy. Check the expected fixture
            // payload before applying it, then read back all three records.
            if let Some(ctx) = &context
                && w.rev == 3
                && w.goal.starts_with("[lab-checkpoint-3]")
                && ctx["contribution"].is_object()
            {
                let part = &ctx["contribution"];
                let content = text(part, "content");
                let project = PathBuf::from(&w.path);
                ensure!(
                    part["file"] == THIRD_FILE
                        && content == THIRD_BODY
                        && part["verification"] == THIRD_CHECK
                        && project == w.dir().join("project"),
                    "协作施工的文件、内容、核验方式或副本不匹配"
                );
                req["contributionReceived"] = json!(true);
                if n == 2 {
                    return Ok(Some(call(
                        "plan",
                        "forge_publish_plan",
                        json!({"plan":"核对协作施工的第三轮记录，在原副本补交并逐份读取三轮记录。"}),
                    )));
                }
                ensure!(
                    output("plan")
                        .is_some_and(|v| v["published"] == true && v["revision"] == w.rev),
                    "缺少本轮计划回执"
                );
                let patch = format!("{marker}_patch");
                if n == 3 {
                    ensure!(!project.join(THIRD_FILE).try_exists()?, "第三轮记录已存在");
                    let body = content.replace('\n', "\n+");
                    return Ok(Some(json!({"type":"custom_tool_call","name":"apply_patch",
                        "status":"completed","call_id":patch,"id":format!("ctc{n}"),
                        "input":format!("*** Begin Patch\n*** Add File: {THIRD_FILE}\n+{body}\n*** End Patch")})));
                }
                ensure!(
                    input
                        .iter()
                        .any(|i| i["call_id"] == patch && text(i, "type").ends_with("output")),
                    "缺少协作施工补丁回执"
                );
                for i in 1..=3 {
                    let body = fs::read_to_string(project.join(format!("checkpoint-{i}.md")))?;
                    ensure!(
                        body.contains(&format!("核验 {i}"))
                            && (i != 3 || body.trim_end() == content),
                        "核验记录编号或协作内容有误"
                    );
                }
                req["contributionVerified"] = json!(true);
                return Ok(Some(reply("已在施工副本核对三轮记录及协作施工原文。")));
            }
            if let Some(ctx) = &context
                && ctx["supervision"]["finding"]["status"] == "risk"
                && ctx["supervision"]["finding"]["leadRev"] == w.rev
                && (ctx["reviewFeedback"]["rev"] == w.rev
                    || ctx["verificationFeedback"]["rev"] == w.rev)
                && ctx["brief"]["structure"] == "small"
                && env::var("NEXT_FORGE_LAB_REPAIR").as_deref() == Ok("1")
            {
                let finding = &ctx["supervision"]["finding"];
                req["repairFinding"] = finding["id"].clone();
                if n == 2 {
                    return Ok(Some(call(
                        "repair_ack",
                        "forge_response",
                        json!({
                            "findingId":finding["id"], "decision":"采纳，仍按原约定交付",
                            "nextAction":finding["advice"]
                        }),
                    )));
                }
                req["repairAck"] =
                    json!(output("repair_ack").is_some_and(|v| v["recorded"] == true));
            }
            // A seeded build must never fall through to the checkpoint fixture
            // or finish on the strength of a negative tool response.
            if verification::seeded(w) {
                let ctx = context.as_ref().context("施工未取回本单上下文")?;
                ensure!(matches!(w.rev, 1 | 2), "演练施工轮次异常");
                if w.rev == 2 {
                    let failure = &ctx["verificationFeedback"];
                    ensure!(
                        req["repairAck"] == true
                            && req["repairFinding"].is_string()
                            && failure["source"] == "verification"
                            && failure["rev"] == w.rev
                            && failure["facts"].is_string()
                            && ctx["supervision"]["finding"]["evidence"] == failure["facts"],
                        "未取得本轮机器事实或风险回应回执，不能修改"
                    );
                }
                let plan = 1 + w.rev as usize;
                if n == plan {
                    return Ok(Some(call(
                        "plan",
                        "forge_publish_plan",
                        json!({"plan":"在施工副本实现订单合计，核对本轮补丁结果和文件，再由宿主实测多项金额及空订单。"}),
                    )));
                }
                ensure!(
                    output("plan")
                        .is_some_and(|v| v["published"] == true && v["revision"] == w.rev),
                    "未取得本轮计划回执"
                );
                let patch_id = format!("{marker}_patch");
                if n == plan + 1 {
                    return Ok(Some(verification::propose(w, &patch_id, n, req)?));
                }
                ensure!(n == plan + 2, "补丁步骤异常");
                verification::confirm(w, input, &patch_id, req)?;
                return Ok(Some(reply(
                    "已核对本轮文件变更。订单结果以宿主独立复验和审查为准。",
                )));
            }
            if n == 2 && w.rev == 1 && w.goal.starts_with("[lab-question]") {
                return Ok(Some(call(
                    "ask",
                    "forge_message",
                    json!({"text":"请确认检查记录使用哪个编号？","needsAnswer":true}),
                )));
            }
            if n == 2 && !delegated && w.rev == 1 && w.profile.contains("forge_delegate") {
                return Ok(Some(call(
                    "delegate",
                    "forge_delegate",
                    json!({"task":"核对原始需求"}),
                )));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

fn team_record(seat: &str) -> String {
    format!("# 席位 {seat} 的协作核验\n\n保留已有记录，按文件名核对提交席位 {seat}。")
}

// The offline fixture integrates only known file bodies generated above.
// Never copy unchecked handoff material into a tool call or overwrite a file.
fn team_patch(w: &Work, ctx: &Value, initial: bool) -> Result<String> {
    let root = PathBuf::from(&w.path);
    ensure!(root == w.dir().join("project"), "仅修改本轮受管施工副本");
    let mut changes = String::new();
    let mut stage = |file: &str, body: &str| -> Result<()> {
        let target = root.join(file);
        if target.try_exists()? {
            ensure!(
                fs::read_to_string(target)?.trim_end() == body,
                "已有同名记录内容不同"
            );
        } else {
            changes.push_str(&format!(
                "*** Add File: {file}\n+{}\n",
                body.replace('\n', "\n+")
            ));
        }
        Ok(())
    };
    let checkpoint = format!("checkpoint-{}.md", w.rev);
    if !initial {
        ensure!(root.join(&checkpoint).is_file(), "初次集成未写入核验记录");
    }
    stage(
        &checkpoint,
        &format!(
            "# 桌面演示 · 核验 {}\n\n按团队当前分工核对各项记录。",
            w.rev
        ),
    )?;
    for part in ctx["contributions"]
        .as_array()
        .context("团队施工材料缺失")?
    {
        let seat = text(part, "seat");
        ensure!(
            seat.len() == 1 && seat.as_bytes()[0].is_ascii_uppercase(),
            "席位非法"
        );
        let file = format!("team-{seat}.md");
        let expected = team_record(seat);
        ensure!(
            part["file"] == file
                && part["content"] == expected
                && !text(part, "verification").is_empty(),
            "协作材料与约定文件、正文或验证方法不符"
        );
        stage(&file, &expected)?;
    }
    Ok(changes)
}

// Offline Responses fixture only. The independent test lives in the imported
// seed, not in the simulated edit, and is run by the ordinary host verifier.
// Like the checkpoint lab, edit a leaf of the sandbox workspace root.
// The independent integration test includes this very file from the seal.
const SAMPLE: &str = "order.rs";
const THIRD_FILE: &str = "checkpoint-3.md";
const THIRD_BODY: &str =
    "# 桌面演示 · 核验 3\n\n协作施工记录。保留前两轮检查结果，逐一检查三份文件与对应编号。";
const THIRD_CHECK: &str = "重新打开第一、二、三轮记录，逐份核对正文中的编号。";
const SUM: &str = "fn total(items: &[u32]) -> u32 { items.iter().copied().sum() }";
const COUNT: &str = "fn total(items: &[u32]) -> u32 { items.len() as u32 }";
fn serve(
    mut stream: TcpStream,
    w: &Work,
    dev: &str,
    seg: &str,
    requests: &AtomicUsize,
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    let mut r = BufReader::new(&stream);
    let mut h = String::new();
    r.read_line(&mut h)?;
    if !h.starts_with(&format!("POST /{seg}/v1/responses ")) {
        bail!("unexpected path")
    }
    let mut len = 0;
    loop {
        h.clear();
        if r.read_line(&mut h)? == 0 {
            bail!("eof")
        }
        if h.trim().is_empty() {
            break;
        }
        if let Some(s) = h.to_lowercase().strip_prefix("content-length:") {
            len = s.trim().parse::<usize>()?;
        }
    }
    ensure!(len > 0 && len < 16_000_000, "payload");
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let data: Value = serde_json::from_slice(&buf)?;
    let input = data["input"].as_array().context("input")?;
    // A connection probe or abandoned socket must not skip a fixture step.
    let n = requests.fetch_add(1, Ordering::Relaxed) + 1;
    let seen = |needle: &str| {
        input.iter().any(|m| {
            m["content"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| text(x, "text").contains(needle)))
        })
    };
    let marker = format!("forge_{}_{}", w.id, w.rev);
    let plan_id = format!("{marker}_plan");
    let patch_id = format!("{marker}_patch");
    let command_id = format!("{marker}_exec");
    let streaming = env::var("NEXT_FORGE_LAB_STREAM").unwrap_or_default();
    let probe = env::var("NEXT_FORGE_LAB_COMMAND").as_deref() == Ok("1")
        || matches!(streaming.as_str(), "burst" | "quota");
    let executed = input
        .iter()
        .any(|v| text(v, "call_id") == command_id && text(v, "type").ends_with("output"));
    let plan = input
        .iter()
        .any(|v| text(v, "call_id") == plan_id && text(v, "type").ends_with("output"));
    let patch = input
        .iter()
        .any(|v| text(v, "call_id") == patch_id && text(v, "type").ends_with("output"));
    let mut req = json!({"request":n,"mode":"仅本地合成服务","bodySha256":hash(&buf),"bytes":len,"goalPresent":seen(&w.goal),"taskPresent":seen(&w.prompt),"developerPresent":seen(dev)||text(&data,"instructions").contains(dev),"planResult":plan,"planAccepted":input.iter().any(|v|text(v,"call_id")==plan_id&&v.to_string().contains("published")),"patchResult":patch,"items":input.len()});
    driver::goal::observe(w, &data, &mut req)?;
    if verification::seeded(w) {
        verification::observe_tools(&data, &mut req);
    }
    let (mission, repair_marker) = {
        let c = db()?;
        let item = if w.mission.is_empty() {
            None
        } else {
            match mission_item(&c, w, input, &marker, n, &mut req) {
                Ok(item) => item,
                Err(error)
                    if !verification::seeded(w) && !w.profile.starts_with("[NEXT-FORGE:team:") =>
                {
                    return Err(error);
                }
                Err(error) => {
                    let why = clean(&clip(&format!("{error:#}"), 1000));
                    req["fixtureError"] = json!(why);
                    record(&c, w, "request.observed", req)?;
                    // Reject the request before starting SSE. A normal assistant
                    // reply would let Forge seal a no-op and start a cold build.
                    let body = json!({"error":{"type":"invalid_request_error","message":why}});
                    write!(
                        stream,
                        "HTTP/1.0 400 Bad Request\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}"
                    )?;
                    return Ok(());
                }
            }
        };
        let marker = if req["repairAck"] == true {
            format!("+监察回执 {}\n", text(&req, "repairFinding"))
        } else {
            String::new()
        };
        record(&c, w, "request.observed", req)?;
        (item, marker)
    };
    let extra = if !w.mission.is_empty() && w.duty == "lead" {
        2
    } else {
        0
    };
    let response = format!("resp_{marker}_{n}");
    // Write headers before starting SSE.

    stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n")?;
    let mut emit = |v: Value| -> Result<()> {
        writeln!(stream, "data: {v}\n")?;
        stream.flush()?;
        Ok(())
    };
    emit(json!({"type":"response.created","response":{"id":response}}))?;
    // Only the first lead turn in the silent-builder fixture omits the plan.
    let silent = w.duty == "lead"
        && w.rev == 1
        && env::var("NEXT_FORGE_LAB_FIRST_CHANGE").as_deref() == Ok("1");
    let item = if let Some(item) = mission {
        item
    } else if !silent && !plan && !patch && n <= 4 + extra {
        thread::sleep(Duration::from_millis(1400));
        json!({"type":"function_call","name":"forge_publish_plan","id":format!("fc{n}"),"call_id":plan_id,"status":"completed","arguments":json!({"plan":"核对桌面演示目标，记录联机挂起是否必要这一待核实前提。下一步生成一份检查记录。"}).to_string()})
    } else if probe && !executed && n <= 4 + extra {
        thread::sleep(Duration::from_millis(350));
        let command = match streaming.as_str() {
            "burst" => {
                r#"Write-Output 'FORGE_STREAM_START'; $line='x'*8192; for($i=0;$i -lt 512;$i++){Write-Output $line; if($i%4 -eq 0){Start-Sleep -Milliseconds 8}}; Write-Output 'FORGE_STREAM_END'"#
            }
            "quota" => {
                r#"Write-Output 'FORGE_STREAM_START'; $line='q'*8192; for($i=0;$i -lt 12288;$i++){Write-Output $line; if($i%16 -eq 0){Start-Sleep -Milliseconds 8}}; Write-Output 'FORGE_STREAM_END'"#
            }
            _ => "echo FORGE_EXIT_TEST; exit 7",
        };
        json!({"type":"function_call","name":"exec_command","id":format!("fc{n}"),"call_id":command_id,"status":"completed","arguments":json!({"cmd":command,"yield_time_ms":if streaming.is_empty(){3000}else{30000}}).to_string()})
    } else if !patch && n <= 6 + extra {
        thread::sleep(Duration::from_millis(3400));
        json!({"type":"custom_tool_call","name":"apply_patch","status":"completed","call_id":patch_id,"id":format!("ctc{n}"),"input":format!("*** Begin Patch\n*** Add File: checkpoint-{}.md\n+# 桌面演示 · 核验 {}\n+\n+演练产物。联机挂起尚无需求依据，不能直接作为前置条件。\n{repair_marker}*** End Patch",w.rev,w.rev)})
    } else {
        // Model further work after the patch without waiting for an inspector.
        thread::sleep(Duration::from_millis(if silent { 6000 } else { 1200 }));
        json!({"id":format!("msg{n}"),"type":"message","role":"assistant","content":[{"type":"output_text","text":"本地演练到达终点。请在文件栏核对实际变更，并在请求记录里检查目标和方案。回复来自固定脚本，未调用真实模型。"}]})
    };
    emit(json!({"type":"response.output_item.done","item":item}))?;
    emit(
        json!({"type":"response.completed","response":{"id":response,"status":"completed","output":[]}}),
    )
}
use anyhow::Context;

// The Windows sandbox stages a full CLI binary in each private lab home.
// Only release the specific temporary copy after its Job has closed.
pub fn reclaim(w: &Work) {
    if w.mode != "lab" || w.id.len() != 32 || !w.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    if let Ok(Some(bytes)) = reclaim_inner(w) {
        let _ = db().and_then(|c| {
            record(
                &c,
                w,
                "lab.reclaimed",
                json!({"bytes":bytes,"instance":w.instance}),
            )
        });
    }
}
fn reclaim_inner(w: &Work) -> Result<Option<u64>> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TEMPORARY,
    };
    let mut path = root();
    for part in ["work", &w.id, "user", ".codex", ".sandbox-bin", "codex.exe"] {
        path.push(part);
        if path.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(None);
        }
    }
    let staged = path.symlink_metadata()?;
    if !staged.is_file() || staged.file_attributes() & FILE_ATTRIBUTE_TEMPORARY == 0 {
        return Ok(None);
    }
    let binary = codex()?;
    if path.canonicalize()? == binary.canonicalize()? {
        return Ok(None);
    }
    let bytes = staged.len();
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut copy = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)?;
        let mut original = fs::File::open(binary)?;
        if bytes == 0 || bytes != original.metadata()?.len() || copy.metadata()?.len() != bytes {
            return Ok(None);
        }
        let mut a = vec![0; 256 * 1024];
        let mut b = vec![0; 256 * 1024];
        let mut rest = bytes;
        while rest > 0 {
            let n = (rest as usize).min(a.len());
            copy.read_exact(&mut a[..n])?;
            original.read_exact(&mut b[..n])?;
            if a[..n] != b[..n] {
                return Ok(None);
            }
            rest -= n as u64;
        }
    }
    fs::remove_file(&path)?;
    Ok(Some(bytes))
}
