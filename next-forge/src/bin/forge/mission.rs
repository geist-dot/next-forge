//! Trusted local mission console and a separate, narrowly scoped MCP endpoint.
use anyhow::{Context, Result, bail, ensure};
use next_forge::{call, clean, clip, id, text};
use serde_json::{Value, json};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::Path;

const HELP: &str = r#"NEXT Forge  ·  自主工作

  forge mission                         引导交办或打开看板
  forge mission lab                     离线演练，使用固定回复
  forge mission lab --structure small   演练主控亲自施工、过程监察和独立终审
  forge mission new                     引导创建真实副本工作
  forge mission new 项目目录 "目标" --criterion "可验证的要求" --confirm
  forge mission list                    最近委托
  forge mission status ID               查进度、决定版、成果和下一步
  forge mission watch ID                观察到需要处理或已交还，Ctrl+C 只退出观察
  forge mission start|pause|resume|cancel ID
  forge mission reverify ID --seq 候选号 --attempt 尝试号 --epoch 决定版 --confirm [--op 操作号]
                                        仅对已停止、缺有效凭据的同版重验
  forge mission retry-supervision ID --epoch 决定版 --confirm [--op 操作号]
                                        仅重试未交回执而阻塞的监察或派工
  forge mission rework ID "改向或退修说明" --epoch 决定版
                                        解除提问超限停止时必须指定已核对的决定版
  forge mission extend ID 次数 --seq 候选号 --epoch 决定版 --confirm [--op 操作号]
                                        复核未过且次数耗尽时追加，并按原报告立即返工一次
  forge mission post ID "普通消息"       记入收件箱
  forge mission answer ID "决定内容" --epoch 决定版
                                        答复施工提问，不计返工
  forge mission advise ID "修复方向" --seq 候选号 --epoch 决定版
                                        答复复核求助，立即使用一次剩余返工
  forge mission submit ID 本机文本文件   导入反重力的交付
  forge mission check-copy ID            计量失败时仅供本机核查当前副本，不派工
  forge mission confirm-copy ID "核查依据" --epoch 决定版 --check 核查码 --confirm
                                        确认已独立核对原成果，仍须主控另行决定
  forge mission pickup ID               查看封存候选路径和验收条件
  forge mission approve ID              逐项引导验收
  forge mission approve ID 候选编号 检查数组.json --confirm
  forge mission bind ID                 本机签发外部凭证，标准输出含密钥
  forge mission handoff ID --confirm    暂缓或暂停时移交外部主控，须重新绑定
  forge mission revoke ID               撤回外部权限并暂停

新建选项
  --verification forge-offline-v1       已安装受信方案的 Windows Forge 工程，全套离线复验并强制独立审查
  --structure small  主控亲自施工        --structure full  主控拟定派工，负责人施工
  两种结构都包含独立监察与终审，不兼容 --solo。small 不支持 --consult。
  每次委托为每个必需角色新建至少一个独立对话。终审先预留，候选封存后才启动。
  返工后另开终审对话。用 forge mission --json status ID 查看 participants 中的对话编号。
  省略 --structure 沿用原有流程。由实际控制者选择，系统不会自动判断。
  指定结构后可附 --original-request "用户原话" 和 --user-reason "理由"。
  长文本可用 --original-request-file 或 --user-reason-file 指定 UTF-8 文件。
  未附原话时以委托目标作为对照，标明来源。
  --external  反重力主导     --peer  要求反重力另交一份文本成果
  --held      暂不启动       --solo  关闭独立复核，仍须最终验收
  --consult   允许负责人按需调起一次只读协查，可能读取原项目
  --decision  仅限 lab，演练首轮复核主动求助
  --fixes N   返工上限（默认 2，累计最多 5）    --op 操作号   重试用相同操作号和参数
真实任务可重复指定 --criterion 条件、--tree 相对目录、--file 相对文件，可选 --model 名称。
真实任务使用本机 Codex 额度。交还候选不会写回原工程。
自动化可用 forge mission --json status ID。追加必须指定 --epoch、--seq 和 --confirm。
变更时可指定 --op 操作号。使用原决定版和原参数重试只返回原回执。
反重力通过 forge mission-mcp ID 接入，须单独配置进程环境 FORGE_MISSION_TOKEN。"#;

fn ask(label: &str) -> Result<String> {
    eprint!("{label}  ");
    io::stderr().flush()?;
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "输入已结束，未提交");
    Ok(line.trim().to_string())
}

fn required(label: &str) -> Result<String> {
    let v = ask(label)?;
    ensure!(!v.is_empty(), "输入为空，未提交");
    Ok(v)
}

fn wizard() -> Result<Vec<String>> {
    let mut args = vec![
        "new".into(),
        required("本机项目目录")?,
        required("要完成什么")?,
    ];
    args.extend(["--criterion".into(), required("第一项验收要求")?]);
    loop {
        let c = ask("补充验收要求，留空结束")?;
        if c.is_empty() {
            break;
        }
        args.extend(["--criterion".into(), c]);
    }
    match ask("谁负责整体决定？1 Codex 本机（默认）  2 反重力")?.as_str() {
        "1" | "" => (),
        "2" => args.push("--external".into()),
        _ => bail!("未知选项，未提交"),
    }
    // Keep the original input sequence for scripts piping answers into the wizard.
    let structure = if io::stdin().is_terminal() {
        match ask("工作结构？1 主控亲自施工  2 主控派工（均有监察和终审）  留空沿用原流程")?
            .as_str()
        {
            "1" => "small",
            "2" => "full",
            "" => "",
            _ => bail!("未知选项，未提交"),
        }
    } else {
        ""
    };
    if !structure.is_empty() {
        args.extend(["--structure".into(), structure.into()]);
        for (label, flag) in [
            (
                "用户原话文件，留空以委托目标作对照",
                "--original-request-file",
            ),
            ("用户理由文件，留空略过", "--user-reason-file"),
        ] {
            let path = ask(label)?;
            if !path.is_empty() {
                args.extend([flag.into(), path]);
            }
        }
    }
    for (label, flag) in [
        ("要等反重力提交一份文本成果吗？", "--peer"),
        ("要暂缓启动吗？", "--held"),
        ("要跳过独立复核吗？", "--solo"),
        (
            "允许负责人按需另派一次只读协查，读取原工程吗？",
            "--consult",
        ),
    ] {
        if (flag == "--solo" && !structure.is_empty())
            || (flag == "--consult" && structure == "small")
        {
            continue;
        }
        match ask(&format!("{label} [y/N]"))?
            .to_ascii_lowercase()
            .as_str()
        {
            "y" | "yes" | "是" => args.push(flag.into()),
            "n" | "no" | "否" | "" => (),
            _ => bail!("未知选项，未提交"),
        }
    }
    eprintln!(
        "将在项目副本中工作，允许修改副本内纳入的文件。需要限制范围请改用 --tree 或 --file。"
    );
    eprintln!("项目 {}  目标 {}", args[1], args[2]);
    ensure!(
        ask("将使用本机 Codex 账号和额度。输入「确认」授权本次真实任务，其他输入取消")? == "确认",
        "未提交"
    );
    args.push("--confirm".into());
    Ok(args)
}

fn read_document(path: &str) -> Result<String> {
    // Extended Windows paths disable Win32 slash translation. Accept a
    // portable file suffix appended to an extended project directory.
    let normalized;
    let path = if path.starts_with(r"\\?\") {
        normalized = path.replace('/', r"\");
        &normalized[..]
    } else {
        path
    };
    let mut body = String::new();
    let f = std::fs::File::open(path).context("不能打开本机文件")?;
    ensure!(f.metadata()?.is_file(), "需要普通文本文件");
    f.take(131_073)
        .read_to_string(&mut body)
        .context("需要 UTF-8 文本")?;
    ensure!(body.len() <= 131_072, "文本不能超过 128 KiB");
    Ok(body.trim_start_matches('\u{feff}').to_owned())
}

fn status(mid: &str) -> Result<Value> {
    call(&json!({"cmd":"mission","action":"status","id":mid}))
}

type Args = std::vec::IntoIter<String>;

fn take(args: &mut Args, what: &str) -> Result<String> {
    args.next()
        .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
        .with_context(|| format!("请提供{what}，用 forge mission help 查看语法"))
}

fn create(lab: bool, args: &mut Args) -> Result<Value> {
    let mut q = json!({"cmd":"mission_new","op":id(),"owner":"codex","peer":false,"review":true,"held":false,"maxFixes":2});
    if lab {
        q["mode"] = json!("lab");
    } else {
        let path = std::path::absolute(take(args, "项目目录")?)?;
        ensure!(path.is_dir(), "项目目录不存在");
        q["mode"] = json!("copy");
        q["project"] = json!(path);
        q["prompt"] = json!(take(args, "目标")?);
    }
    let mut criteria = Vec::new();
    let mut trees = Vec::new();
    let mut files = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--verification" if !lab => {
                let plan = take(args, "复验方案")?;
                ensure!(
                    q.get("verification").is_none() && plan == "forge-offline-v1",
                    "请只指定一次 --verification forge-offline-v1"
                );
                q["verification"] = json!(plan);
            }
            "--structure" => {
                ensure!(q.get("structure").is_none(), "请只指定一次 --structure");
                let structure = take(args, "工作结构")?;
                ensure!(
                    matches!(structure.as_str(), "small" | "full"),
                    "--structure 仅支持 small 或 full"
                );
                q["structure"] = json!(structure);
            }
            "--original-request"
            | "--original-request-file"
            | "--user-reason"
            | "--user-reason-file" => {
                let (key, label) = if a.starts_with("--original-request") {
                    ("originalRequest", "用户原话")
                } else {
                    ("userReason", "用户理由")
                };
                ensure!(q.get(key).is_none(), "请只指定一次{label}");
                let body = if a.ends_with("-file") {
                    read_document(&take(args, "文本文件路径")?)?
                } else {
                    take(args, label)?
                };
                ensure!(!body.trim().is_empty(), "{label}不能为空");
                q[key] = json!(body);
            }
            "--external" => q["owner"] = json!("external"),
            "--peer" => q["peer"] = json!(true),
            "--solo" => q["review"] = json!(false),
            "--consult" => q["allowConsult"] = json!(true),
            "--decision" if lab => q["prompt"] = json!("[lab-decision] 演练核验记录的编号裁决"),
            "--held" => q["held"] = json!(true),
            "--fixes" => q["maxFixes"] = json!(take(args, "返工上限")?.parse::<u64>()?),
            "--op" => q["op"] = json!(take(args, "操作号")?),
            "--model" if !lab => q["model"] = json!(take(args, "模型名")?),
            "--criterion" if !lab => criteria.push(take(args, "验收条件")?),
            "--file" if !lab => files.push(take(args, "文件")?),
            "--tree" if !lab => trees.push(take(args, "目录")?),
            "--confirm" if !lab => q["confirm"] = json!(true),
            _ => bail!("不支持的交办参数，详见 forge mission help"),
        }
    }
    if q.get("structure").is_some() {
        ensure!(q["review"] == true, "指定工作结构后不能使用 --solo");
        ensure!(
            q["structure"] != "small" || q["allowConsult"] != true,
            "主控亲自施工时不能使用 --consult"
        );
    } else {
        ensure!(
            q.get("originalRequest").is_none() && q.get("userReason").is_none(),
            "保存用户原话和理由时请指定 --structure small 或 full"
        );
    }
    if !lab {
        ensure!(
            q.get("verification").is_none() || q["review"] == true,
            "指定复验不能使用 --solo"
        );
        ensure!(
            !criteria.is_empty(),
            "请用 --criterion 指定至少一项验收要求"
        );
        ensure!(
            q["confirm"] == true,
            "真实任务将使用本机账号和额度。确认后再加 --confirm"
        );
        q["releaseRules"] = json!({"criteria":criteria});
        if !trees.is_empty() || !files.is_empty() {
            q["changeScope"] = json!({"trees":trees,"files":files});
        }
    }
    Ok(q)
}

fn approve(q: &mut Value, args: &mut Args, raw: bool) -> Result<()> {
    if args.len() > 0 {
        q["seq"] = json!(take(args, "候选编号")?.parse::<u64>()?);
        q["checks"] = serde_json::from_str(&read_document(&take(args, "验收记录文件")?)?)
            .context("验收记录需要 JSON 数组")?;
        ensure!(
            args.next().as_deref() == Some("--confirm"),
            "请核对候选和逐项证据后再加 --confirm"
        );
    } else {
        ensure!(!raw, "自动验收需要指定候选编号、检查数组文件和 --confirm");
        let current = status(text(q, "id"))?;
        ensure!(current["phase"] == "ready", "此委托尚未进入验收");
        let c = &current["candidate"];
        let criteria = c["criteria"]
            .as_array()
            .filter(|s| !s.is_empty())
            .context("没有验收条件")?;
        q["seq"] = c["seq"].clone();
        q["epoch"] = current["epoch"].clone();
        eprintln!("{}", board(&current));
        let mut checks = vec![];
        for (i, criterion) in criteria.iter().enumerate() {
            eprintln!(
                "第 {} 项  {}",
                i + 1,
                criterion.as_str().context("验收条件格式无效")?
            );
            ensure!(
                ask("实测通过请输入「通过」，其他输入终止验收")? == "通过",
                "未批准，可用 rework 退修"
            );
            checks.push(json!({"criterion":criterion,"status":"pass","actual":required("实际结果")?,"evidence":required("证据位置及说明")?}));
        }
        ensure!(
            ask("全部检查完成。输入「交还」批准这一候选，其他输入取消")? == "交还",
            "未批准"
        );
        q["checks"] = json!(checks);
    }
    q["confirm"] = json!(true);
    Ok(())
}

fn change(action: &str, mid: &str, args: &mut Args, raw: bool) -> Result<Value> {
    change_with_status(action, mid, args, raw, status)
}

fn change_with_status(
    action: &str,
    mid: &str,
    args: &mut Args,
    raw: bool,
    status: impl FnOnce(&str) -> Result<Value>,
) -> Result<Value> {
    let mut q = json!({"cmd":"mission","action":action,"id":mid,"op":id()});
    match action {
        "extend" => {
            let n = take(args, "追加次数")?
                .parse::<u64>()
                .context("追加次数须为正整数")?;
            ensure!((1..=5).contains(&n), "追加次数须为 1 至 5，累计上限为 5");
            q["add"] = json!(n);
        }
        "post" | "rework" | "answer" | "advise" | "confirm-copy" => {
            q["text"] = json!(take(args, "说明")?)
        }
        "submit" => {
            let path = take(args, "文本文件路径")?;
            q["name"] = json!(
                Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("需要文件名")?
            );
            q["text"] = json!(read_document(&path)?);
        }
        "approve" => approve(&mut q, args, raw)?,
        "bind" | "handoff" | "revoke" | "start" | "pause" | "resume" | "cancel"
        | "retry-supervision" | "reverify" => (),
        _ => bail!("未知操作，请运行 forge mission help"),
    }
    let mut seen = std::collections::HashSet::new();
    while let Some(flag) = args.next() {
        ensure!(
            !matches!(
                action,
                "extend"
                    | "advise"
                    | "answer"
                    | "rework"
                    | "confirm-copy"
                    | "retry-supervision"
                    | "reverify"
            ) || seen.insert(flag.clone()),
            "请勿重复指定参数 {flag}"
        );
        match flag.as_str() {
            "--op" => q["op"] = json!(take(args, "操作号")?),
            "--epoch" => q["epoch"] = json!(take(args, "决定版")?.parse::<u64>()?),
            "--attempt" if action == "reverify" => q["attempt"] = json!(take(args, "尝试号")?),
            "--seq" if matches!(action, "extend" | "advise" | "reverify") => {
                q["seq"] = json!(take(args, "候选号")?.parse::<u64>()?)
            }
            "--check" if action == "confirm-copy" => q["check"] = json!(take(args, "核查码")?),
            "--confirm"
                if matches!(
                    action,
                    "handoff" | "extend" | "confirm-copy" | "retry-supervision" | "reverify"
                ) =>
            {
                q["confirm"] = json!(true)
            }
            _ => bail!("多余的命令参数，详见 forge mission help"),
        }
    }
    if action == "reverify" {
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0)
                && q["seq"].as_u64().is_some_and(|n| n > 0)
                && text(&q, "attempt").len() == 32
                && q["confirm"] == true,
            "请指定 --epoch --seq --attempt 和 --confirm"
        );
    } else if action == "retry-supervision" {
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0) && q["confirm"] == true,
            "请核对未交回执的阻塞事项，再指定 --epoch 决定版 --confirm"
        );
    } else if action == "confirm-copy" {
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0)
                && text(&q, "check").len() == 64
                && q["confirm"] == true,
            "请独立核验原成果，再指定 check-copy 返回的 --epoch 决定版 --check 核查码 --confirm"
        );
    } else if action == "extend" {
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0)
                && q["seq"].as_u64().is_some_and(|n| n > 0)
                && q["confirm"] == true,
            "请先用 status 核对复核意见，再指定 --seq 候选号 --epoch 决定版 --confirm"
        );
    } else if matches!(action, "advise" | "answer") {
        ensure!(
            valid(&schema(action)["properties"]["epoch"], &q["epoch"])
                && (action != "advise" || q["seq"].as_u64().is_some_and(|n| n > 0)),
            "请核对 status 的求助后指定 --epoch 决定版，复核求助还需 --seq 候选号"
        );
    } else if q.get("epoch").is_none() {
        // Preserve ordinary rework scripts. Never upgrade an unpinned note
        // to a decision on a stop the caller may not have seen.
        let current = status(mid)?;
        ensure!(
            action != "rework" || current["questionStop"].is_null(),
            "请先用 status 核对当前提问超限事项，再指定 --epoch 决定版"
        );
        q["epoch"] = current["epoch"].clone();
    }
    if action == "rework" {
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0),
            "请指定有效的 --epoch 决定版"
        );
    }
    if action == "approve" {
        ensure!(
            valid(&schema(action)["properties"]["checks"], &q["checks"]),
            "请按原顺序填写每项 criterion、status（pass）、actual 和 evidence，失败或未验时不要批准"
        );
    }
    Ok(q)
}

fn mode(v: &Value) -> &str {
    match text(v, "mode") {
        "lab" => "本地演练",
        "copy" => "真实副本",
        _ => "委托",
    }
}

fn phase(v: &Value) -> &str {
    match text(v, "phase") {
        "blocked" if v["help"]["blocker"].is_object() => "求助待核查",
        "blocked" if v["help"]["canAnswer"] == true => "待主控答复",
        "blocked" if v["needsAnswer"] == true => "有求助，请查状态",
        "held" => "暂缓启动",
        "working" => "施工中",
        "waiting_peer" => "等待反重力交付",
        "verifying" => "独立复验",
        "reviewing" => "复核中",
        "ready" => "待整体验收",
        "delivered" => "已交还（未写回）",
        "blocked" => "有阻塞",
        "paused" => "已暂停",
        "cancelled" => "已取消",
        s => s,
    }
}

fn line(v: &Value, key: &str, limit: usize) -> String {
    let s = clean(text(v, key)).replace(char::is_control, " ");
    clip(&s, limit)
}

fn structure_label(v: &Value) -> &'static str {
    match text(v, "structure") {
        "small" => "小任务，主控亲自施工",
        "full" => "完整任务，主控派工",
        _ => "",
    }
}

fn supervision_lines(v: &Value, lines: &mut Vec<String>) {
    let structure = structure_label(v);
    if structure.is_empty() {
        return;
    }
    let state = &v["supervision"];
    let stage = match text(state, "stage") {
        "planning" => "拟定派工",
        "inspecting" => "独立监察",
        "dispatching" => "安排施工",
        "working" => "施工中",
        "checking" if state["repairPending"] == true => "返工前监察",
        "responding" if state["repairPending"] == true => "主控核对返工范围",
        "checking" => "核查中",
        "responding" => "主控处理监察意见",
        "blocked" => "有阻塞",
        "finished" => "已结束",
        _ => "待核对",
    };
    lines.push(format!("结构  {structure}    过程阶段  {stage}"));
    if let Some(roles) = v["roleRequirements"].as_array() {
        let coverage = if v["rolesCovered"] == true {
            "各必需角色均已启动"
        } else {
            "仍有必需角色待启动"
        };
        lines.push(format!("角色对话  {coverage}"));
        for role in roles {
            lines.push(format!(
                "    {}  至少 {}  已安排 {}  已启动 {}",
                line(role, "label", 80),
                role["minimum"],
                role["assigned"],
                role["started"]
            ));
        }
    }
    for (key, label) in [("finding", "监察意见"), ("decision", "主控决定")] {
        if !state[key].is_null() && state[key] != "" {
            let body = if state[key].is_string() {
                line(state, key, 600)
            } else {
                clip(&clean(&state[key].to_string()), 600)
            };
            lines.push(format!("{label}  {body}"));
        }
    }
}

fn board(v: &Value) -> String {
    let mid = text(v, "id");
    let mut lines = vec![format!(
        "{}  ·  {}  ·  {}  ·  决定版 {}",
        mid,
        mode(v),
        phase(v),
        v["epoch"]
    )];
    let owner = if v["owner"] == "external" {
        "反重力"
    } else {
        "Codex 本机"
    };
    let review = if v["review"] == true {
        "独立复核"
    } else {
        "直接交还验收"
    };
    lines.push(format!(
        "主导  {owner}    {review}    已返工 {} / {}",
        v["fixes"], v["maxFixes"]
    ));
    supervision_lines(v, &mut lines);
    if v["verification"].is_object() {
        lines.push(line(&v["verification"], "summary", 3000));
    }
    for (key, title) in [("goal", "目标"), ("reason", "提示")] {
        if !text(v, key).is_empty() {
            lines.push(format!("{title}  {}", line(v, key, 1200)));
        }
    }
    let small = v["structure"] == "small";
    for (key, title) in [
        ("controller", "Forge 主控"),
        ("lead", if small { "主控兼施工" } else { "执行" }),
        ("inspector", "过程监察"),
        ("consult", "协查"),
        ("reviewer", "复核"),
    ] {
        let w = &v[key];
        if !w.is_object() || (key == "controller" && small && v["lead"]["id"] == w["id"]) {
            continue;
        }
        lines.push(format!(
            "{title}  {}  第 {} 轮  {}",
            text(w, "id"),
            w["rev"],
            text(w, "status")
        ));
        for field in ["plan", "reply", "error"] {
            if !text(w, field).is_empty() {
                lines.push(format!("      {}", line(w, field, 480)));
            }
        }
    }
    if v["peer"] == true {
        let s = &v["submission"];
        if s.is_object() {
            lines.push(format!(
                "反重力交付  {}  {}",
                line(s, "name", 256),
                line(s, "path", 2048)
            ));
        } else {
            lines.push(format!(
                "反重力尚未交付  forge mission submit {mid} 文本文件"
            ));
        }
    }
    if let Some(events) = v["history"].as_array() {
        for event in &events[events.len().saturating_sub(3)..] {
            if event["event"] == "fixes_extended" {
                let data = &event["data"];
                lines.push(format!(
                    "记录  {} 追加 {} 次，返工上限 {} → {}，原候选 #{}",
                    if data["by"] == "external" {
                        "外部主控"
                    } else {
                        "本机"
                    },
                    data["add"],
                    data["previousMax"],
                    data["maxFixes"],
                    data["seq"]
                ));
                continue;
            }
            lines.push(format!(
                "记录  {}  {}",
                line(event, "event", 80),
                line(&event["data"], "text", 350)
            ));
        }
    }
    let help = &v["help"];
    if help.is_object() {
        lines.push(format!(
            "求助 #{}  剩余返工 {} 次  答复将用 {} 次  详情见 --json status 的 help、reviewDecisions 和 checks",
            help["id"], help["remaining"], help["cost"]
        ));
        if help["blocker"].is_object() {
            lines.push(line(&help["blocker"], "reason", 512));
        }
    }
    if let Some(decisions) = v["reviewDecisions"].as_array() {
        for d in decisions {
            let action = match text(d, "action") {
                "repair" => "自主返工",
                "ask" => "向主控求助",
                "exhausted" => "预算耗尽",
                "stop" => "提问已达上限",
                _ => "待核对",
            };
            lines.push(format!(
                "历史决策  第 {} 轮  候选 #{}  未通过项 {}  {action}  {}  {}",
                d["rev"],
                d["seq"],
                d["unresolved"],
                line(d, "reason", 360),
                line(d, "attempt", 360)
            ));
        }
    }
    let c = &v["candidate"];
    let extension = &v["extension"];
    if c.is_object()
        && (matches!(text(v, "phase"), "ready" | "delivered")
            || extension.is_object()
            || help["kind"] == "review")
    {
        if extension.is_object() {
            lines.push(format!(
                "未通过的候选 #{}  ·  最多可追加 {} 次",
                c["seq"], extension["maxAdd"]
            ));
        } else {
            lines.push(format!(
                "候选 {}  {}\n摘要  {}",
                c["seq"],
                line(c, "path", 4096),
                text(c, "digest")
            ));
        }
        if let Some(criteria) = c["criteria"].as_array() {
            for (i, criterion) in criteria.iter().enumerate() {
                let item =
                    clean(criterion.as_str().unwrap_or_default()).replace(char::is_control, " ");
                lines.push(format!("  {}. {item}", i + 1));
            }
        }
        if let Some(rows) = v["checks"].as_array() {
            for (index, row) in rows.iter().enumerate() {
                lines.push(format!(
                    "核验 {}  {}  {}  依据  {}",
                    index + 1,
                    line(row, "status", 24),
                    line(row, "actual", 320),
                    line(row, "evidence", 320)
                ));
            }
        }
    }
    let next = match text(v, "phase") {
        "held" => format!("forge mission start {mid}"),
        "paused" => format!("核对阻塞与交还后用 forge mission resume {mid}"),
        "ready" => format!("核对封存文件后用 forge mission approve {mid}，不通过用 rework 退修"),
        "blocked" if v["supervision"]["canRetry"] == true => format!(
            "核对缺失回执后重试  forge mission retry-supervision {mid} --epoch {} --confirm",
            v["epoch"]
        ),
        "blocked" if help["blocker"].is_object() => {
            "本机核查后重新查询 status，原问题仍保留。".into()
        }
        "blocked" if help["canAnswer"] == true && help["kind"] == "review" => format!(
            "答复并使用一次返工  forge mission advise {mid} \"修复方向\" --seq {} --epoch {}",
            help["seq"], v["epoch"]
        ),
        "blocked" if help["canAnswer"] == true => format!(
            "forge mission answer {mid} \"决定内容\" --epoch {}",
            v["epoch"]
        ),
        "blocked" if v["reworkBlocker"].is_object() => line(&v["reworkBlocker"], "reason", 512),
        "blocked"
            if v["questionStop"].is_object() && v["fixes"].as_u64() < v["maxFixes"].as_u64() =>
        {
            format!(
                "核对超限事项后可退修一次  forge mission rework {mid} \"退修说明\" --epoch {}",
                v["epoch"]
            )
        }
        "blocked" if extension["maxAdd"] == 0 => "返工已达总上限 5 次，不能再追加。".into(),
        "blocked" if extension.is_object() => format!(
            "核对后可按原复核意见立即返工一次  forge mission extend {mid} 次数 --seq {} --epoch {} --confirm",
            extension["seq"], v["epoch"]
        ),
        "working" | "reviewing" | "verifying" => format!("forge mission watch {mid}"),
        "blocked" => format!("核查阻塞原因和原始记录  forge mission --json status {mid}"),
        _ => String::new(),
    };
    if !next.is_empty() {
        lines.push(format!("下一步  {next}"));
    }
    lines.join("\n")
}

fn display(mid: &str, action: &str, raw: bool) -> Result<()> {
    let mut previous = String::new();
    loop {
        let v = if action == "pickup" {
            call(&json!({"cmd":"mission","action":"pickup","id":mid}))?
        } else {
            status(mid)?
        };
        let out = if action == "pickup" {
            ensure!(
                matches!(text(&v, "phase"), "ready" | "delivered") && v["candidate"].is_object(),
                "没有可取的当前封存候选"
            );
            if raw {
                v["candidate"].to_string()
            } else {
                board(&v)
            }
        } else if raw {
            v.to_string()
        } else {
            board(&v)
        };
        if out != previous {
            println!("{out}");
            io::stdout().flush()?;
            previous = out;
        }
        if action != "watch" || !matches!(text(&v, "phase"), "working" | "reviewing" | "verifying")
        {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

pub fn cli(mut argv: Vec<String>) -> Result<()> {
    let raw = argv.first().is_some_and(|s| s == "--json");
    if raw {
        argv.remove(0);
    }
    if argv.is_empty() && !raw {
        eprintln!("NEXT Forge  ·  1 离线演练    2 交办真实工作    3 委托列表    4 查看进度");
        argv = match ask("选择一项，留空查看帮助")?.as_str() {
            "1" => vec!["lab".into()],
            "2" => vec!["new".into()],
            "3" => vec!["list".into()],
            "4" => vec!["status".into(), required("委托编号")?],
            _ => vec!["help".into()],
        };
    }
    if !raw && argv == ["new"] {
        argv = wizard()?;
    }
    let mut args = argv.into_iter();
    let action = args.next().unwrap_or_default();
    let req = match action.as_str() {
        "help" | "--help" | "-h" | "" => {
            println!("{HELP}");
            return Ok(());
        }
        "lab" | "new" => create(action == "lab", &mut args)?,
        "check-copy" => {
            let mid = take(&mut args, "委托编号")?;
            ensure!(args.len() == 0, "请只提供委托编号");
            let proof = call(&json!({"cmd":"mission","action":"check-copy","id":mid}))?;
            if !raw {
                println!(
                    "请对照可信记录核实原成果。核查码只标识当前扫描结果，无法核实时保持停止。"
                );
            }
            println!("{proof}");
            return Ok(());
        }
        "list" => {
            ensure!(args.len() == 0, "list 不需要其他参数");
            let data = call(&json!({"cmd":"mission","action":"list"}))?;
            if raw {
                println!("{data}");
                return Ok(());
            }
            let items = data.as_array().context("委托列表响应无效")?;
            if items.is_empty() {
                println!("暂无委托。用 forge mission lab 做一次离线演练。");
            }
            for v in items {
                let structure = structure_label(v);
                let suffix = if structure.is_empty() {
                    String::new()
                } else {
                    format!("  {structure}")
                };
                println!(
                    "{}  {}  {}{suffix}  {}",
                    text(v, "id"),
                    mode(v),
                    phase(v),
                    line(v, "goal", 100)
                );
            }
            return Ok(());
        }
        "status" | "watch" | "pickup" => {
            let mid = take(&mut args, "委托编号")?;
            ensure!(args.len() == 0, "请只提供委托编号");
            return display(&mid, &action, raw);
        }
        _ => change(&action, &take(&mut args, "委托编号")?, &mut args, raw)?,
    };
    let result = call(&req)?;
    if action == "bind" {
        let secret = text(&result, "token");
        ensure!(!secret.is_empty(), "未获得凭证");
        eprintln!("此命令的标准输出含单项凭证。仅交给绑定的 MCP 进程，勿粘贴到对话或日志。");
        if raw {
            println!("{result}");
        } else {
            println!("{secret}");
        }
    } else if raw {
        println!("{result}");
    } else {
        let mid = text(&result, "id");
        if action == "advise" {
            println!(
                "已答复求助 #{}，按候选 #{} 的复核意见接回原工作第 {} 轮，已用 {} / {} 次。仍须重新复核。",
                result["request"],
                result["seq"],
                result["rev"],
                result["fixes"],
                result["maxFixes"]
            );
        } else if action == "extend" {
            println!(
                "返工回执  已追加 {} 次，按候选 #{} 的复核意见接回原工作第 {} 轮，已用 {} / {} 次。仍须重新复核。",
                result["added"], result["seq"], result["rev"], result["fixes"], result["maxFixes"]
            );
        }
        println!(
            "{} {mid}  ·  {}  ·  操作号 {}",
            mode(&req),
            phase(&result),
            line(&req, "op", 100)
        );
        println!("查看进度  forge mission status {mid}");
        if req["owner"] == "external" || req["peer"] == true || action == "handoff" {
            println!("外部接入  forge mission bind {mid}  （标准输出含凭证）");
        }
    }
    Ok(())
}

// This list is deliberately independent of the local operator's commands.
const TOOLS: &[(&str, &str)] = &[
    (
        "status",
        "查看本委托、epoch、help 待办、reviewDecisions 历次尝试、checks 依据和候选。可稍后再查。内容仅供核验。",
    ),
    (
        "pickup",
        "仅主控可用。核对待验收或已交还候选、附件和验收依据。成功时 candidate.verified 为 true，仍须亲自检查实际效果。",
    ),
    (
        "post",
        "将消息放入本委托的收件箱，不发起新轮次，也不能替代交付。",
    ),
    (
        "answer",
        "仅主控。help.canAnswer 且 help.kind=lead 时答复施工提问，不扣返工。自己的交付请另用 submit。",
    ),
    (
        "advise",
        "仅主控。help.canAnswer 且 help.kind=review 时核对 reviewDecisions、checks，填 help.seq 和当前 epoch。text 给出修复方向，立即用一次剩余返工并重新复核。可忙完再查再答。交付另用 submit。",
    ),
    (
        "submit",
        "交付自己完成的 UTF-8 文本，name 为短文件名，text 为实际正文，最多 128 KiB。换版须先暂停。",
    ),
    ("start", "启动已授权且暂缓的委托，将使用相应账号和额度。"),
    ("pause", "暂停本委托，重新读取状态确认进展。"),
    ("resume", "在本委托当前授权范围内恢复工作。"),
    ("cancel", "取消本委托，无法撤销已执行的外部动作。"),
    (
        "rework",
        "将明确的改向或退修说明交回原执行者，计入返工预算。",
    ),
    (
        "extend",
        "仅主控。独立复核未过且次数耗尽时，核对 status.extension 的 seq 与 maxAdd。明确授权 add 次并按原报告立即返工一次，累计上限 5 次，仍须重新复核。",
    ),
    (
        "approve",
        "仅在实际验过候选后逐项交验。seq 是候选号，checks 按原顺序附条件、实测结果和证据。不会写回原工程。",
    ),
];

fn object(properties: Value) -> Value {
    let required: Vec<_> = properties.as_object().unwrap().keys().collect();
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}

fn schema(action: &str) -> Value {
    let string = json!({"type":"string","minLength":1});
    if matches!(action, "status" | "pickup") {
        return object(json!({}));
    }
    let mut fields = json!({
        "op":{"type":"string","minLength":1,"description":"本次操作的唯一编号。仅重试相同请求时复用。"},
        "epoch":{"type":"integer","minimum":1,"description":"最近一次 status 返回的决定版。"}
    });
    match action {
        "post" | "rework" | "answer" => fields["text"] = string,
        "advise" => {
            fields["seq"] = json!({"type":"integer","minimum":1});
            fields["text"] = string;
        }
        "submit" => {
            fields["name"] = string.clone();
            fields["text"] = string;
        }
        "extend" => {
            fields["add"] = json!({"type":"integer","minimum":1,"maximum":5});
            fields["seq"] = json!({"type":"integer","minimum":1});
            fields["confirm"] = json!({"type":"boolean","enum":[true]});
        }
        "approve" => {
            fields["seq"] = json!({"type":"integer","minimum":1});
            fields["confirm"] = json!({"type":"boolean","enum":[true]});
            let row = object(
                json!({"criterion":string,"status":{"type":"string","enum":["pass"]},"actual":string,"evidence":string}),
            );
            fields["checks"] = json!({"type":"array","minItems":1,"maxItems":16,"items":row});
        }
        _ => (),
    }
    object(fields)
}

// Each schema here is a closed record with all members required. Use the
// advertised shape to reject nested extras as well as cmd, id, token, etc.
fn valid(spec: &Value, v: &Value) -> bool {
    if let Some(allowed) = spec["enum"].as_array() {
        return allowed.contains(v);
    }
    match text(spec, "type") {
        "object" => v.as_object().is_some_and(|map| {
            let props = spec["properties"].as_object().unwrap();
            props.len() == map.len()
                && props
                    .iter()
                    .all(|(k, s)| map.get(k).is_some_and(|x| valid(s, x)))
        }),
        "string" => v.as_str().is_some_and(|s| !s.trim().is_empty()),
        "integer" => v
            .as_u64()
            .is_some_and(|n| n > 0 && spec["maximum"].as_u64().is_none_or(|max| n <= max)),
        "array" => v.as_array().is_some_and(|a| {
            (1..=16).contains(&a.len()) && a.iter().all(|x| valid(&spec["items"], x))
        }),
        _ => false,
    }
}

fn request(mid: &str, token: &str, params: &Value) -> Result<Value> {
    ensure!(!token.trim().is_empty(), "未绑定外部凭证");
    let action = text(params, "name")
        .strip_prefix("forge_mission_")
        .filter(|name| TOOLS.iter().any(|(key, _)| key == name))
        .context("未知工具")?;
    let mut q = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    ensure!(
        valid(&schema(action), &q),
        "工具参数不符合约定，请核对必填字段和当前版本"
    );
    q["cmd"] = json!("mission");
    q["action"] = json!(action);
    q["id"] = json!(mid);
    q["token"] = json!(token);
    Ok(q)
}

fn remove_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|k, _| {
                let key = k.to_ascii_lowercase();
                !key.ends_with("token")
                    && !matches!(
                        key.as_str(),
                        "authorization" | "password" | "apikey" | "api_key"
                    )
            });
            for v in map.values_mut() {
                remove_secrets(v);
            }
        }
        Value::Array(rows) => rows.iter_mut().for_each(remove_secrets),
        Value::String(s) => *s = clean(s),
        _ => (),
    }
}

fn response(result: Result<Value>, token: &str) -> Value {
    let failed = result.is_err();
    let data = match result {
        Ok(mut v) => {
            remove_secrets(&mut v);
            v.to_string()
        }
        Err(e) => clean(&e.to_string()),
    };
    json!({"isError":failed,"content":[{"type":"text","text":data.replace(token,"[已隐藏]")}]})
}

fn offered(state: &Value, action: &str) -> bool {
    match action {
        "post" | "status" => true,
        "submit" => state["peer"] == true,
        _ => state["owner"] == "external",
    }
}

fn tools(state: &Value) -> Value {
    let entries:Vec<_>=TOOLS.iter().filter(|(action,_)|offered(state,action)).map(|(action,description)|{
        json!({"name":format!("forge_mission_{action}"),"description":description,"inputSchema":schema(action)})
    }).collect();
    json!({"tools":entries})
}

pub fn serve(mid: &str) -> Result<()> {
    let token = std::env::var("FORGE_MISSION_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .context("需要 FORGE_MISSION_TOKEN")?;
    let status_request = request(mid, &token, &json!({"name":"forge_mission_status"}))?;
    let state =
        call(&status_request).map_err(|_| anyhow::anyhow!("委托或凭证无效，请核对本机绑定"))?;
    let mut initialized = false;
    for line in io::stdin().lock().lines() {
        let req: Value = match serde_json::from_str(line?.trim_start_matches('\u{feff}')) {
            Ok(v) => v,
            Err(_) => {
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}})
                );
                io::stdout().flush()?;
                continue;
            }
        };
        let rid = &req["id"];
        if !rid.is_string() && !rid.is_number() {
            continue;
        }
        let params = &req["params"];
        let mut msg = json!({"jsonrpc":"2.0","id":rid});
        match text(&req, "method") {
            "initialize" if !initialized => {
                initialized = true;
                let version = match text(params, "protocolVersion") {
                    v @ ("2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05") => v,
                    _ => "2025-06-18",
                };
                msg["result"] = json!({"serverInfo":{"name":"next-forge-mission","version":env!("CARGO_PKG_VERSION")},"protocolVersion":version,"capabilities":{"tools":{}}});
            }
            "ping" => msg["result"] = json!({}),
            "tools/list" if initialized => msg["result"] = tools(&state),
            "tools/call" if initialized => {
                let result = request(mid, &token, params).and_then(|q| {
                    ensure!(offered(&state, text(&q, "action")), "此凭证未开放该工具");
                    call(&q)
                });
                msg["result"] = response(result, &token);
            }
            _ => {
                msg["error"] =
                    json!({"code":-32601,"message":"Unsupported method or not initialized"})
            }
        }
        println!("{msg}");
        io::stdout().flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Args {
        values
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn structure_and_original_request_are_explicit_and_independent_of_owner() -> Result<()> {
        let legacy = create(true, &mut args(&["--solo", "--consult"]))?;
        for key in ["structure", "originalRequest", "userReason"] {
            assert!(legacy.get(key).is_none());
        }
        let small = create(
            true,
            &mut args(&["--external", "--structure", "small", "--held", "--peer"]),
        )?;
        assert_eq!(small["structure"], "small");
        assert_eq!(small["owner"], "external");
        assert!(small["review"] == true && small["held"] == true && small["peer"] == true);
        // The server distinguishes the original commission from explicit user wording.
        assert!(small.get("originalRequest").is_none());
        let original = "  原始要求\r\n保留两处入口。  ";
        let full = create(
            false,
            &mut args(&[
                ".",
                "实施说明",
                "--criterion",
                "两处入口都可用",
                "--confirm",
                "--original-request",
                original,
                "--user-reason",
                "用于联验",
                "--structure",
                "full",
                "--consult",
            ]),
        )?;
        assert_eq!(full["structure"], "full");
        assert_eq!(full["owner"], "codex");
        assert_eq!(full["prompt"], "实施说明");
        assert_eq!(full["originalRequest"], original);
        assert_eq!(full["userReason"], "用于联验");
        assert!(full["review"] == true && full["allowConsult"] == true);
        Ok(())
    }

    #[test]
    fn verification_requires_one_choice_and_a_pinned_retry() -> Result<()> {
        let mut base = vec![
            ".",
            "交付",
            "--criterion",
            "测试",
            "--confirm",
            "--verification",
            "forge-offline-v1",
        ];
        assert_eq!(
            create(false, &mut args(&base))?["verification"],
            "forge-offline-v1"
        );
        base.push("--solo");
        assert!(create(false, &mut args(&base)).is_err());
        base.pop();
        base.extend(["--verification", "forge-offline-v1"]);
        assert!(create(false, &mut args(&base)).is_err());
        let attempt = id();
        for tail in [
            &["--seq", "1", "--confirm"][..],
            &["--epoch", "2", "--attempt", &attempt, "--confirm"],
        ] {
            assert!(
                change_with_status("reverify", "m", &mut args(tail), true, |_| panic!()).is_err()
            );
        }
        let q = change_with_status(
            "reverify",
            "m",
            &mut args(&[
                "--seq",
                "1",
                "--epoch",
                "2",
                "--attempt",
                &attempt,
                "--confirm",
            ]),
            true,
            |_| panic!(),
        )?;
        assert_eq!(q["attempt"], attempt);
        assert!(
            board(&json!({"verification":{"summary":"独立复验 · 不可验证"}}))
                .contains("独立复验 · 不可验证")
        );
        Ok(())
    }

    #[test]
    fn structure_accepts_text_files_and_rejects_ambiguous_or_incompatible_flags() -> Result<()> {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let doc = create(
            true,
            &mut args(&[
                "--structure",
                "small",
                "--original-request-file",
                file,
                "--user-reason-file",
                file,
            ]),
        )?;
        assert_eq!(doc["originalRequest"], include_str!("../../../Cargo.toml"));
        assert_eq!(doc["userReason"], doc["originalRequest"]);
        for invalid in [
            vec!["--structure", "auto"],
            vec!["--structure", "full", "--structure", "small"],
            vec!["--structure", "full", "--solo"],
            vec!["--solo", "--structure", "small"],
            vec!["--consult", "--structure", "small"],
            vec!["--original-request", "无结构"],
            vec!["--user-reason", "无结构"],
            vec!["--structure", "small", "--user-reason", "  "],
            vec![
                "--structure",
                "full",
                "--original-request",
                "一",
                "--original-request-file",
                file,
            ],
            vec![
                "--structure",
                "full",
                "--user-reason-file",
                file,
                "--user-reason",
                "二",
            ],
        ] {
            assert!(create(true, &mut args(&invalid)).is_err(), "{invalid:?}");
        }
        Ok(())
    }

    #[test]
    fn mission_board_distinguishes_dual_role_from_separate_dispatch() {
        let mut v = json!({
            "id":"m", "phase":"blocked", "epoch":3, "structure":"small", "review":true,
            "controller":{"id":"abc","rev":1,"status":"done"},
            "lead":{"id":"abc","rev":1,"status":"done"},
            "inspector":{"id":"ins","rev":2,"status":"failed"},
            "supervision":{"stage":"blocked","decision":"核对原要求","finding":"缺少联验","canRetry":true}
        });
        let small = board(&v);
        assert_eq!(small.matches("abc").count(), 1);
        for s in [
            "主控兼施工",
            "过程监察",
            "核对原要求",
            "缺少联验",
            "retry-supervision m --epoch 3 --confirm",
        ] {
            assert!(small.contains(s), "{small}");
        }
        v["structure"] = json!("full");
        v["controller"]["id"] = json!("ctl");
        v["supervision"]["canRetry"] = json!(false);
        let full = board(&v);
        assert!(full.contains("Forge 主控  ctl") && full.contains("执行  abc"));
        assert!(!full.contains("retry-supervision"));
        v["supervision"]["canRetry"] = json!(true);
        v["phase"] = json!("working");
        assert!(!board(&v).contains("retry-supervision"));
    }

    #[test]
    fn board_separates_reserved_work_from_started_threads() {
        let mut v = json!({
            "id":"a", "structure":"small", "review":true, "rolesCovered":false,
            "roleRequirements":[{"role":"review","label":"终审","minimum":1,"assigned":1,"started":0}]
        });
        let held = board(&v);
        assert!(held.contains("仍有必需角色待启动"));
        assert!(held.contains("终审  至少 1  已安排 1  已启动 0"));
        v["rolesCovered"] = json!(true);
        v["roleRequirements"][0]["assigned"] = json!(2);
        v["roleRequirements"][0]["started"] = json!(2);
        let done = board(&v);
        assert!(done.contains("各必需角色均已启动"));
        assert!(done.contains("终审  至少 1  已安排 2  已启动 2"));
    }

    #[test]
    fn retry_supervision_requires_a_pinned_confirmed_local_decision() -> Result<()> {
        let parse = |fields: &[&str]| {
            change_with_status("retry-supervision", "m", &mut args(fields), true, |_| {
                panic!("不应借用其他决定版")
            })
        };
        let q = parse(&["--op", "r", "--epoch", "3", "--confirm"])?;
        assert_eq!(
            q,
            json!({"cmd":"mission","id":"m","action":"retry-supervision",
            "op":"r","epoch":3,"confirm":true})
        );
        for fields in [
            vec!["--confirm"],
            vec!["--epoch", "3"],
            vec!["--epoch", "0", "--confirm"],
            vec!["--epoch", "3", "--confirm", "--confirm"],
            vec!["--epoch", "3", "--confirm", "--epoch", "4"],
        ] {
            assert!(parse(&fields).is_err(), "{fields:?}");
        }
        assert!(
            tool(
                "retry-supervision",
                json!({"op":"r","epoch":3,"confirm":true})
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn offline_and_real_work_have_distinct_authority() {
        let demo = create(
            true,
            &mut args(&[
                "--external",
                "--held",
                "--peer",
                "--consult",
                "--fixes",
                "1",
            ]),
        )
        .unwrap();
        assert_eq!(demo["mode"], "lab");
        assert_eq!(demo["owner"], "external");
        assert!(demo["peer"] == true && demo["held"] == true && demo["allowConsult"] == true);
        assert!(demo.get("project").is_none() && demo.get("confirm").is_none());
        assert_eq!(demo["maxFixes"], 1);
        assert!(create(false, &mut args(&[".", "goal", "--criterion", "check"])).is_err());
        assert!(create(false, &mut args(&[".", "goal", "--confirm"])).is_err());
        assert!(create(true, &mut args(&["--confirm"])).is_err());
        let real = create(
            false,
            &mut args(&[
                ".",
                "goal",
                "--confirm",
                "--tree",
                "src",
                "--file",
                "NOTICE",
                "--criterion",
                "a",
                "--criterion",
                "b",
            ]),
        )
        .unwrap();
        assert_eq!(
            real["changeScope"],
            json!({"trees":["src"],"files":["NOTICE"]})
        );
        assert_eq!(real["releaseRules"]["criteria"], json!(["a", "b"]));
        assert_eq!(real["owner"], "codex");
    }

    fn tool(name: &str, arguments: Value) -> Result<Value> {
        request(
            "one",
            "secret",
            &json!({"name":format!("forge_mission_{name}"),"arguments":arguments}),
        )
    }

    #[test]
    fn external_tools_have_no_operator_escape() {
        for action in [
            "new", "list", "bind", "revoke", "get", "deploy", "mission", "",
        ] {
            assert!(tool(action, json!({})).is_err());
        }
        for field in ["action", "token", "work", "cmd", "id", "project", "owner"] {
            let mut fields = json!({"epoch":1,"op":"change","text":"note"});
            fields[field] = json!("override");
            assert!(tool("post", fields).is_err());
        }
        for bad in [json!(null), json!([]), json!("status"), json!({"id":null})] {
            assert!(tool("status", bad).is_err());
        }
        let q = tool(
            "post",
            json!({"op":"post1","epoch":3,"text":"see candidate"}),
        )
        .unwrap();
        assert_eq!(
            q,
            json!({"cmd":"mission","id":"one","action":"post","op":"post1","epoch":3,"text":"see candidate","token":"secret"})
        );
    }

    #[test]
    fn pickup_is_a_zero_argument_controller_read() {
        let owner = json!({"owner":"external","peer":false});
        let peer = json!({"owner":"codex","peer":true});
        assert!(offered(&owner, "pickup"));
        assert!(!offered(&peer, "pickup"));
        let list = tools(&owner);
        let entry = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "forge_mission_pickup")
            .unwrap();
        assert_eq!(entry["inputSchema"], schema("status"));
        let expected = json!({"cmd":"mission","action":"pickup","id":"one","token":"secret"});
        assert_eq!(tool("pickup", json!({})).unwrap(), expected);
        let bare = json!({"name":"forge_mission_pickup"});
        assert_eq!(request("one", "secret", &bare).unwrap(), expected);
        for extra in [
            json!({"id":"two"}),
            json!({"token":"other"}),
            json!({"seq":1}),
        ] {
            assert!(tool("pickup", extra).is_err());
        }
    }

    #[test]
    fn approval_requires_explicit_ordered_checks() {
        let mut params = json!({"epoch":1,"op":"a","seq":7,"confirm":true,
            "checks":[{"criterion":"A","actual":"observed","status":"pass","evidence":"report"}]});
        assert!(tool("approve", params.clone()).is_ok());
        for (path, value) in [
            ("/checks/0/status", json!("fail")),
            ("/checks/0/actual", json!(" ")),
            ("/checks", json!([])),
            ("/confirm", json!(false)),
            ("/seq", json!(0)),
            ("/epoch", json!("1")),
        ] {
            let mut bad = params.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(tool("approve", bad).is_err(), "{path}");
        }
        params["checks"][0]["cmd"] = json!("deploy");
        assert!(tool("approve", params).is_err());
    }

    #[test]
    fn response_keeps_role_and_token_separate() {
        let limited = tools(&json!({"owner":"codex","peer":true}));
        let names: Vec<_> = limited["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| text(v, "name"))
            .collect();
        assert_eq!(
            names,
            [
                "forge_mission_status",
                "forge_mission_post",
                "forge_mission_submit"
            ]
        );
        let value = json!({"text":"report with fake-secret","items":[{"token":"private","reviewToken":"private"}]});
        let ok = response(Ok(value), "fake-secret").to_string();
        assert!(!ok.contains("fake-secret") && !ok.contains("private"));
        assert!(
            !response(Err(anyhow::anyhow!("fake-secret")), "fake-secret")
                .to_string()
                .contains("fake-secret")
        );
    }

    #[test]
    fn a_stale_candidate_is_not_offered_as_a_delivery() {
        let mut v = json!({"id":"item","phase":"paused","epoch":2,
            "candidate":{"seq":3,"path":"unverified-directory","criteria":["A"]}});
        assert!(!board(&v).contains("unverified-directory"));
        v["phase"] = json!("ready");
        assert!(board(&v).contains("unverified-directory"));
    }

    #[test]
    fn extend_requires_a_pinned_decision_and_explicit_confirmation() -> Result<()> {
        let fields = [
            "3",
            "--seq",
            "81",
            "--epoch",
            "9",
            "--confirm",
            "--op",
            "retry",
        ];
        let q = change("extend", "mid", &mut args(&fields), true)?;
        assert_eq!(
            q,
            json!({"cmd":"mission","action":"extend","id":"mid","op":"retry",
            "seq":81,"epoch":9,"add":3,"confirm":true})
        );
        for count in ["0", "-1", "3.5", "6", "18446744073709551616"] {
            let mut bad = fields;
            bad[0] = count;
            assert!(change("extend", "mid", &mut args(&bad), false).is_err());
        }
        for bad in [
            vec!["1", "--seq", "81", "--confirm"],
            vec!["1", "--epoch", "9", "--confirm"],
            vec!["1", "--seq", "81", "--epoch", "9"],
            vec![
                "1",
                "--seq",
                "81",
                "--epoch",
                "9",
                "--confirm",
                "--epoch",
                "10",
            ],
        ] {
            assert!(change("extend", "mid", &mut args(&bad), false).is_err());
        }
        let v = json!({"phase":"blocked","epoch":9,"id":"mid","fixes":2,"maxFixes":2,
            "candidate":{"seq":81,"path":"no pickup"},"extension":{"seq":81,"maxAdd":3},
            "checks":[{"status":"fail","actual":"原始意见","evidence":"文件"}]});
        let out = board(&v);
        assert!(out.contains("extend mid 次数 --seq 81 --epoch 9 --confirm"));
        assert!(out.contains("原始意见") && !out.contains("no pickup"));
        Ok(())
    }

    #[test]
    fn rework_cannot_borrow_the_epoch_of_a_new_question_stop() -> Result<()> {
        let current = json!({"phase":"blocked","id":"one","epoch":12,
            "questionStop":{"work":"lead","rev":5,"text":"事项 B"},"fixes":1,"maxFixes":2});
        for raw in [true, false] {
            let parse = |fields: &[&str]| {
                change_with_status("rework", "one", &mut args(fields), raw, |_| {
                    Ok(current.clone())
                })
            };
            let stale = parse(&["事项 A 的决定", "--op", "old"]);
            assert!(stale.is_err(), "旧说明被配上新决定版 {stale:?}");
            assert!(stale.unwrap_err().to_string().contains("--epoch"));
            assert!(parse(&["说明", "--epoch", "0"]).is_err());
            assert!(parse(&["说明", "--epoch", "10", "--epoch", "12"]).is_err());
            assert!(parse(&["说明", "--epoch", "12", "--op", "a", "--op", "b"]).is_err());
            assert_eq!(parse(&["事项 A", "--epoch", "10"])?["epoch"], 10);
            let q = parse(&["事项 B", "--epoch", "12", "--op", "new"])?;
            assert_eq!(
                q,
                json!({"cmd":"mission","action":"rework","id":"one",
                "text":"事项 B","epoch":12,"op":"new"})
            );
            let ordinary =
                change_with_status("rework", "one", &mut args(&["普通退修"]), raw, |_| {
                    Ok(json!({"phase":"ready","epoch":8}))
                })?;
            assert_eq!(ordinary["epoch"], 8);
        }
        assert!(board(&current).contains("rework one \"退修说明\" --epoch 12"));
        Ok(())
    }

    #[test]
    fn local_copy_confirmation_needs_the_checked_version_and_cannot_be_sent_via_mcp() -> Result<()>
    {
        let check = "a".repeat(64);
        let fields = ["核对原件", "--check", &check, "--epoch", "7", "--confirm"];
        let parse = |fields: &[&str]| {
            change_with_status("confirm-copy", "one", &mut args(fields), true, |_| {
                panic!("不应取最新版")
            })
        };
        let q = parse(&fields)?;
        assert_eq!(q["check"], check);
        assert_eq!(q["epoch"], 7);
        assert_eq!(q["confirm"], true);
        assert!(parse(&fields[..5]).is_err());
        assert!(parse(&["核对原件", "--check", &check, "--confirm"]).is_err());
        assert!(parse(&["核对原件", "--epoch", "7", "--confirm"]).is_err());
        for name in ["check-copy", "confirm-copy"] {
            assert!(tool(name, json!({})).is_err());
            assert!(tool(name, q.clone()).is_err());
        }
        let state = json!({"phase":"blocked","id":"one","epoch":7,
            "questionStop":{"rev":4},"fixes":0,"maxFixes":2,
            "reworkBlocker":{"reason":"计量失败，请用 forge mission check-copy one"}});
        assert!(board(&state).contains("check-copy one"));
        assert!(!board(&state).contains("mission rework"));
        Ok(())
    }

    #[test]
    fn show_the_specific_unknown_work_before_offering_a_lead_answer() {
        let mut state = json!({"id":"mid","phase":"blocked","epoch":8,"needsAnswer":true,
            "lead":{"status":"done"},"help":{"kind":"lead","canAnswer":false,
            "blocker":{"reason":"协查工作 work123 第 1 轮结果未知，请本机先核查并记录结论。"}}});
        let pending = board(&state);
        assert!(pending.contains("协查工作 work123") && !pending.contains("mission answer"));
        state["help"]["blocker"] = Value::Null;
        state["help"]["canAnswer"] = json!(true);
        assert!(board(&state).contains("mission answer mid"));
    }

    #[test]
    fn review_advice_is_pinned_and_owner_only() -> Result<()> {
        let state = json!({"owner":"external","peer":true,"id":"mid","epoch":9,
            "phase":"blocked","needsAnswer":true,"candidate":{"seq":42},
            "help":{"id":1,"kind":"review","seq":42,"remaining":2,"cost":1,"canAnswer":true},
            "reviewDecisions":[{"rev":1,"seq":42,"unresolved":[1],"attempt":"核了输入","reason":"冲突"}],
            "checks":[{"status":"blocked","actual":"需要决定","evidence":"依据文件"}]});
        let display = board(&state);
        for part in [
            "核了输入",
            "依据文件",
            "advise mid",
            "--seq 42 --epoch 9",
            "剩余返工 2",
        ] {
            assert!(display.contains(part), "{part}");
        }
        assert!(offered(&state, "advise"));
        assert!(!offered(&json!({"owner":"codex","peer":true}), "advise"));
        let fields = json!({"text":"核对输入","op":"fix","seq":42,"epoch":9});
        let external = tool("advise", fields.clone())?;
        let local = change(
            "advise",
            "one",
            &mut args(&["核对输入", "--op", "fix", "--seq", "42", "--epoch", "9"]),
            true,
        )?;
        let mut expected = local;
        expected["token"] = json!("secret");
        assert_eq!(external, expected);
        for flag in ["--epoch", "--seq"] {
            assert!(change("advise", "one", &mut args(&["方向", flag, "1"]), true).is_err());
        }
        assert!(change("answer", "one", &mut args(&["方向"]), true).is_err());
        for key in ["id", "token", "cmd", "name", "add", "checks"] {
            let mut bad = fields.clone();
            bad[key] = json!("extra");
            assert!(tool("advise", bad).is_err());
        }
        for key in ["op", "seq", "epoch", "text"] {
            let mut bad = fields.clone();
            bad.as_object_mut().unwrap().remove(key);
            assert!(tool("advise", bad).is_err());
        }
        assert!(tool("answer", fields.clone()).is_err());
        assert!(tool("submit", fields).is_err());
        assert!(
            create(true, &mut args(&["--decision"]))?["prompt"]
                .as_str()
                .unwrap()
                .starts_with("[lab-decision]")
        );
        Ok(())
    }

    #[test]
    fn only_owner_gets_the_closed_extension_tool() -> Result<()> {
        let controller = tools(&json!({"owner":"external","peer":true}));
        assert!(
            controller["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |v| v["name"] == "forge_mission_extend" && v["inputSchema"] == schema("extend")
                )
        );
        assert!(!offered(&json!({"owner":"codex","peer":true}), "extend"));
        let args = json!({"op":"renew","epoch":7,"seq":33,"add":3,"confirm":true});
        let q = tool("extend", args.clone())?;
        assert_eq!(q["token"], "secret");
        assert_eq!(q["id"], "one");
        assert_eq!(q["action"], "extend");
        for (key, bad) in [
            ("add", json!(0)),
            ("add", json!(6)),
            ("add", json!(1.5)),
            ("seq", json!("33")),
            ("epoch", json!(0)),
            ("confirm", json!(false)),
            ("checks", json!([])),
            ("text", json!("override")),
            ("id", json!("other")),
            ("token", json!("other")),
            ("owner", json!("external")),
        ] {
            let mut fields = args.clone();
            fields[key] = bad;
            assert!(tool("extend", fields).is_err(), "{key}");
        }
        Ok(())
    }
}
