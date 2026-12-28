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
    match w.duty.as_str() {
        "controller" | "inspector" => {
            if n == 1 {
                return Ok(Some(call("context", "forge_mission_context", json!({}))));
            }
            let context = output("context").context("演练角色未收到真实任务书")?;
            ensure!(
                context["mission"] == w.mission && context["brief"]["originalRequest"].is_string(),
                "演练角色任务书不匹配"
            );
            let stage = text(&context["supervision"], "stage");
            req["supervisionStage"] = json!(stage);
            let preflight = context["supervision"]["repairPending"] == true;
            if preflight {
                req["repairReview"] = context["reviewFeedback"].clone();
                if context["verificationFeedback"].is_object() {
                    req["machineFailure"] = context["verificationFeedback"].clone();
                }
            }
            if n == 2 {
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
            let returned = output("verdict").is_some_and(|v| v["recorded"] == true);
            req["verdictResult"] = json!(returned);
            if returned || n > 1 {
                return Ok(Some(reply(if returned {
                    "本地复核演练结束，逐项结论以 forge_verdict 回执为准。"
                } else {
                    "未收到复核工具回执。"
                })));
            }
            let decision = lead.rev == 1 && lead.goal.starts_with("[lab-decision]");
            let rules = lead.release_rules.context("缺少演练复核标准")?;
            let found = PathBuf::from(&w.path).join("checkpoint-2.md").is_file();
            let checks: Vec<_> = rules.criteria.iter().map(|criterion| {
                if decision {
                    return json!({"criterion":criterion,"status":"blocked",
                        "actual":"演练需要主控确认是否采用第二轮编号 checkpoint-2.md，保留首轮记录。",
                        "evidence":"首轮检查记录已交回，演练目标要求先确认后续编号。"});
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

// Offline Responses fixture only. The independent test lives in the imported
// seed, not in the simulated edit, and is run by the ordinary host verifier.
// Like the checkpoint lab, edit a leaf of the sandbox workspace root.
// The independent integration test includes this very file from the seal.
const SAMPLE: &str = "order.rs";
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
                Err(error) if !verification::seeded(w) => return Err(error),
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
