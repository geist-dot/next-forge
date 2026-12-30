//! Trusted local mission console and a separate, narrowly scoped MCP endpoint.
use anyhow::{Context, Result, bail, ensure};
use next_forge::{call, clean, clip, id, text};
use serde_json::{Value, json};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::Path;

#[path = "../../team_display.rs"]
mod team_display;

const HELP: &str = r#"NEXT Forge  ·  自主工作

  forge mission                         引导交办或打开看板
  forge mission light                   轻量起步，1 人施工、独立终审，整单 10 回合，最多修正 2 次
  forge mission light 项目目录 "目标" --criterion "可验证的要求" --confirm
                                        3 分钟观察，10 分钟有效工时后平台安排审计。自定义预算用 new --structure team
  forge mission lab                     离线演练，使用固定回复
  forge mission lab --structure team     1 至 6 人组队，先审计再定岗。默认 1 人开工，另做独立终审
  forge mission lab --structure adaptive 从 2 人起步，按累计施工时间或退修情况补到最多 4 人
  forge mission lab --structure small   演练主控亲自施工、过程监察和独立终审
  forge mission new                     引导创建真实副本工作
  forge mission new 项目目录 "目标" --criterion "可验证的要求" --confirm
  forge mission list                    最近委托
  forge mission status ID [--details]   查进度、决定版、成果和下一步，可展开组队工时和预算
  forge mission timing ID               查各环节耗时、求助等待与重试提示
  forge mission --json timing ID        同时查看每个回合的原始时间点
  forge mission watch ID                观察到需要处理或已交还，Ctrl+C 只退出观察
  forge mission watch ID --until-question
                                        可提前答复时也返回。配合 --json 只输出最后一次状态
  forge mission start|pause|resume|cancel ID
  forge mission team-change ID 决定 --reason "依据" [--roles 岗位表] [--authority] [--revise "复核证据"]
                            [--epoch 决定版] [--team-version 组队版] [--op 操作号]
  仅 team。invite 请一人只读审计，hold 维持，retry 重试受阻回合，resolve 提交 --revise 重审。
  升级给实际控制者时，须由其核实独立证据后用 resolve --revise "核验记录" --authority 裁决。
  correct 让已停下的 A 按 --reason 受控修正，交原审计者复查。撤权后重启旧交接须 retry --authority。
  assign 审计后定岗，reassign 原班换岗或缩编，replace 先退场再请新人审计。
  --roles 按 A 至 F 排列，逗号分隔，保留 retired 位置。如 "lead,builder,inspector"。
  可选 solo（仅 A 单人）、lead（施工兼主控）、controller（专职主控）、builder、inspector、retired。
  更换主控或裁决主控冲突须明确 --authority。省略版本时查询当前状态，重放请沿用双版本与操作号。
  forge mission add-member ID --role inspector|controller|builder --confirm [--epoch 决定版] [--op 操作号]
                                        动态分工中途请新人先审计，独立于时间锁。真实任务使用模型额度。
                                        2 人时只可请 C 监察，3 人时只可请预定的 D 主控或协作施工。
                                        省略 --epoch 时核对当前决定版。重放回执请沿用原决定版与操作号。
  forge mission reverify ID --seq 候选号 --attempt 尝试号 --epoch 决定版 --confirm [--op 操作号]
                                        仅对已停止、缺有效凭据的同版重验
  forge mission retry-supervision ID --epoch 决定版 --confirm [--text "纠偏依据"] [--op 操作号]
                                        重试受阻环节。仅路线审计要求纠偏时可附 --text 重审
  forge mission rework ID "改向或退修说明" --epoch 决定版
                                        解除提问超限停止时必须指定已核对的决定版
  forge mission extend ID 次数 --seq 候选号 --epoch 决定版 --confirm [--op 操作号]
                                        复核未过且次数耗尽时追加，并按原报告立即返工一次
  forge mission post ID "普通消息"       记入收件箱
  forge mission queue-answer ID "决定内容" --epoch 决定版 --request 求助号 --rev 施工轮次 [--op 操作号]
                                        提前记录本次施工答复，检查通过且问题仍有效时自动继续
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
  --structure team [--start-roles 1..6] [--max-roles 1..6] [--three-minutes 45|60]
                   [--roles "lead,builder,inspector"] 可为开工成员依次定岗
                   [--team-turns N] [--window-turns N] [--fixes 0..5] [--solo]
                   [--team-deadline-at Unix毫秒] [--team-estimates-ms "lead=60000,member=30000,audit=20000,review=45000"]
  截止时间为整单绝对时间。可按项给出每回合正整数毫秒估时，也可传 JSON 对象。
  无估时只算滚动窗口下界。估时不全只显示已知下界，均不保证按期完成。用 status ID --details 查看排期。
  默认 1 人开工，上限 6 人。1 人档 10 分钟，2 人档 20 分钟，3 人档 45 或 60 分钟，4 至 6 人档 45 分钟。
  到点由平台独立调度审计。A 负责集成，可报线索，无权决定增员。新人先审计再定岗，正式人数变动才重计时。
  累计 8 个对话。默认 2 次退修预留 3 个新终审，常规最多 5 个。6 人开工须明确 --fixes 1 或 0。
  整单默认 48 回合，滚动 10 分钟默认 12 回合。仅单人起步可用 --solo 自验，多人或实质协助纠偏恢复独立终审。
  team 不使用 --consult 或 --fourth-role。变更用 team-change。
  --structure adaptive [--start-roles 2|3|4] [--max-roles 2|3|4]
                       [--three-minutes 45|60] [--fourth-role controller|builder]
  动态扩编默认 2 人起步，上限 4 人。上限不可低于起步人数，实际控制者不计入人数。
  2 人  A 施工兼主控，B 预留终审。两人档累计施工满 10 分钟且仍需施工，补 C 监察。
  3 人  正式进入三人档后重新计时，累计施工满 45 分钟（可选 60 分钟）仍需施工，补 D。
  D 默认 controller 独立主控，A 继续施工。选 builder 时 D 交单个文件正文和验证方法，不写 A 的副本。
  此时 A 继续兼任主控并负责集成。
  仅起步少于 4 人且上限 4 人可选三人档时长和 D 职责。直接 4 人起步按完整分工派工。
  施工缺陷退修可提前补人。新人先独立初判、交叉核对、审计路线，审计通过后正式履职。
  --structure small  主控亲自施工        --structure full  主控拟定派工，负责人施工
  small 和 full 均包含独立监察与终审。small、full、adaptive 均不能用 --solo，仅 full 支持 --consult。
  每次委托为每个必需角色新建至少一个独立对话。终审先预留，候选封存后才启动。
  返工后另开终审对话。用 forge mission --json status ID 查看 participants 中的对话编号。
  省略 --structure 沿用原有流程。由实际控制者选择，系统不会自动判断。
  指定结构后可附 --original-request "用户原话" 和 --user-reason "理由"。
  长文本可用 --original-request-file 或 --user-reason-file 指定 UTF-8 文件。
  未附原话时以委托目标作为对照，标明来源。
  --external  反重力主导     --peer  要求反重力另交一份文本成果
  --held      暂不启动       --solo  关闭独立复核，仍须最终验收
  --consult   允许负责人按需调起一次只读协查，可能读取原项目
  --question  仅限 lab，演练首轮施工提问和提前答复，与 --decision 二选一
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

fn role_count(value: &str, name: &str) -> Result<u8> {
    match value {
        "1" => Ok(1),
        "2" => Ok(2),
        "3" => Ok(3),
        "4" => Ok(4),
        "5" => Ok(5),
        "6" => Ok(6),
        _ => bail!("{name} 仅支持 1 至 6"),
    }
}

fn wizard(light: bool) -> Result<Vec<String>> {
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
    if light {
        eprintln!("{}", team_display::LIGHT_HINT);
        eprintln!("本机 Codex 负责。工作限项目副本，若要限制文件请改用 --file 或 --tree。");
        args[0] = "light".into();
        return confirm_wizard(args);
    }
    match ask("谁负责整体决定？1 Codex 本机（默认）  2 反重力")?.as_str() {
        "1" | "" => (),
        "2" => args.push("--external".into()),
        _ => bail!("未知选项，未提交"),
    }
    // Keep the original input sequence for scripts piping answers into the wizard.
    let structure = if io::stdin().is_terminal() {
        match ask(
            "工作结构？1 主控亲自施工  2 主控派工  3 动态扩编  4 一至六人组队  留空沿用原流程",
        )?
        .as_str()
        {
            "1" => "small",
            "2" => "full",
            "3" => "adaptive",
            "4" => "team",
            "" => "",
            _ => bail!("未知选项，未提交"),
        }
    } else {
        ""
    };
    let mut allow_solo = structure.is_empty();
    let mut team_start = None;
    if !structure.is_empty() {
        args.extend(["--structure".into(), structure.into()]);
        if matches!(structure, "adaptive" | "team") {
            let team = structure == "team";
            if team {
                eprintln!(
                    "A 负责集成。1 人档 10 分钟，2 人档 20 分钟，3 至 6 人档默认 45 分钟。到点由平台调度审计。累计 8 个对话，默认 2 次退修需预留 3 个新终审。6 人开工只能选 0 或 1 次退修。"
                );
            } else {
                eprintln!(
                    "A 施工兼主控、B 预留终审。两人档满 10 分钟补 C 监察。正式进入三人档后重新计时，满 45 或 60 分钟补 D。仍需施工才补人，退修可提前。新人先独立检查并审计路线。"
                );
            }
            let select = |label: &str, default| -> Result<u8> {
                let value = ask(label)?;
                if value.is_empty() {
                    Ok(default)
                } else {
                    role_count(&value, "人数")
                }
            };
            let (start, max) = if team {
                (
                    select("起步人数 1 至 6，留空选 1", 1)?,
                    select("人数上限 1 至 6，留空选 6", 6)?,
                )
            } else {
                let start = select("起步人数 2 / 3 / 4，留空选 2", 2)?;
                let max = select("人数上限 2 / 3 / 4，不低于起步人数，留空选 4", 4)?;
                ensure!(
                    (2..=4).contains(&start) && (2..=4).contains(&max),
                    "动态扩编仅支持 2 至 4 人，未提交"
                );
                (start, max)
            };
            ensure!(start <= max, "人数上限不能低于起步人数，未提交");
            eprintln!("本次起步 {start} 人，上限 {max} 人，实际控制者另计。");
            args.extend([
                "--start-roles".into(),
                start.to_string(),
                "--max-roles".into(),
                max.to_string(),
            ]);
            if team {
                allow_solo = start == 1;
                let fixes = ask("退修上限 0 至 5 次，留空选 2")?;
                let fixes = if fixes.is_empty() {
                    2
                } else {
                    fixes.parse::<usize>().context("退修上限须为 0 至 5 次")?
                };
                ensure!(fixes <= 5, "退修上限须为 0 至 5 次，未提交");
                args.extend(["--fixes".into(), fixes.to_string()]);
                team_start = Some((start as usize, fixes));
                if allow_solo {
                    eprintln!("可选择单人自验。扩为多人或有人实质协助纠偏后恢复独立终审。");
                }
            } else if start < 4 && max == 4 {
                let minutes = match ask("三人档累计施工分钟数 45 / 60，留空选 45")?.as_str()
                {
                    "" | "45" => "45",
                    "60" => "60",
                    _ => bail!("三人档仅支持 45 或 60 分钟，未提交"),
                };
                let role = match ask("D 身份？1 独立主控（默认）  2 协作施工，A 兼主控并集成")?
                    .as_str()
                {
                    "" | "1" => "controller",
                    "2" => "builder",
                    _ => bail!("未知选项，未提交"),
                };
                args.extend([
                    "--three-minutes".into(),
                    minutes.into(),
                    "--fourth-role".into(),
                    role.into(),
                ]);
                eprintln!(
                    "三人档重新累计 {minutes} 分钟，D 为{}。",
                    if role == "builder" {
                        "协作施工，交单个文件正文和验证方法给 A 集成"
                    } else {
                        "独立主控，A 继续施工"
                    }
                );
            } else if start == 4 {
                eprintln!("按完整分工开工。D 主控派工，A 施工，B 预留终审，C 监察。");
            }
        }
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
        if (flag == "--solo" && !allow_solo)
            || (flag == "--consult" && matches!(structure, "small" | "adaptive" | "team"))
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
    if let Some((start, fixes)) = team_start {
        let review = !args.iter().any(|arg| arg == "--solo");
        let peer = args.iter().any(|arg| arg == "--peer");
        eprintln!("{}", team_display::opening(start, review, fixes, 48, peer)?);
    }
    eprintln!(
        "将在项目副本中工作，允许修改副本内纳入的文件。需要限制范围请改用 --tree 或 --file。"
    );
    confirm_wizard(args)
}

fn confirm_wizard(mut args: Vec<String>) -> Result<Vec<String>> {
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

fn team_estimates(input: &str) -> Result<Value> {
    let mut estimates = json!({});
    if input.trim_start().starts_with('{') {
        estimates = serde_json::from_str(input)
            .context("--team-estimates-ms 需要 JSON 对象或 岗位=毫秒 列表")?;
    } else {
        for part in input.split(',') {
            let (role, ms) = part
                .split_once('=')
                .context("估时写作 lead=60000,review=30000")?;
            let role = role.trim();
            ensure!(estimates.get(role).is_none(), "同一岗位只能给出一次估时");
            estimates[role] = json!(ms.trim().parse::<i64>().context("估时须为正整数毫秒")?);
        }
    }
    for (role, ms) in estimates.as_object().context("估时须为分项对象")? {
        ensure!(
            matches!(role.as_str(), "lead" | "member" | "audit" | "review"),
            "估时仅接受 lead、member、audit、review"
        );
        ensure!(
            ms.as_i64().is_some_and(|v| v > 0),
            "{role} 估时须为正整数毫秒"
        );
    }
    Ok(estimates)
}

fn create(lab: bool, args: &mut Args) -> Result<Value> {
    create_request(lab, false, args)
}

fn create_request(lab: bool, light: bool, args: &mut Args) -> Result<Value> {
    let mut q = json!({"cmd":"mission_new","op":id(),"owner":"codex","peer":false,"review":true,"held":false});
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
                    matches!(structure.as_str(), "small" | "full" | "adaptive" | "team"),
                    "--structure 仅支持 small、full、adaptive 或 team"
                );
                q["structure"] = json!(structure);
            }
            "--roles" => {
                ensure!(q.get("initialDuties").is_none(), "请只指定一次 --roles");
                let value = take(args, "开工岗位表")?;
                let roles: Vec<_> = value.split(',').map(str::trim).collect();
                ensure!(
                    (1..=6).contains(&roles.len())
                        && roles.iter().all(|r| matches!(
                            *r,
                            "solo" | "lead" | "builder" | "controller" | "inspector"
                        )),
                    "请依次指定 1 至 6 名开工成员的岗位"
                );
                q["initialDuties"] = json!(roles);
            }
            "--start-roles" | "--max-roles" => {
                let key = if a == "--start-roles" {
                    "startRoles"
                } else {
                    "maxRoles"
                };
                ensure!(q.get(key).is_none(), "请只指定一次 {a}");
                q[key] = json!(role_count(&take(args, "人数")?, &a)?);
            }
            "--three-minutes" => {
                ensure!(q.get("threeMinutes").is_none(), "请只指定一次 {a}");
                q["threeMinutes"] = match take(args, "三人档施工分钟数")?.as_str() {
                    "45" => json!(45),
                    "60" => json!(60),
                    _ => bail!("--three-minutes 仅支持 45 或 60"),
                };
            }
            "--team-deadline-at" => {
                ensure!(q.get("teamDeadlineAt").is_none(), "请只指定一次 {a}");
                let at = take(args, "整单截止时间")?
                    .parse::<i64>()
                    .context("截止时间须为 Unix 毫秒整数")?;
                // The service checks expiry after looking up a replayed operation.
                ensure!(at > 0, "截止时间须为正的 Unix 毫秒时间戳");
                q["teamDeadlineAt"] = json!(at);
            }
            "--team-estimates-ms" => {
                ensure!(q.get("teamEstimatesMs").is_none(), "请只指定一次 {a}");
                q["teamEstimatesMs"] = team_estimates(&take(args, "分项估时")?)?;
            }
            "--team-turns" | "--window-turns" => {
                let key = if a == "--team-turns" {
                    "teamTurns"
                } else {
                    "windowTurns"
                };
                ensure!(q.get(key).is_none(), "请只指定一次 {a}");
                let turns = take(args, "回合数")?
                    .parse::<u64>()
                    .context("回合数须为正整数")?;
                ensure!((1..=4096).contains(&turns), "回合数须为 1 至 4096 的整数");
                q[key] = json!(turns);
            }
            "--fourth-role" => {
                ensure!(q.get("fourthRole").is_none(), "请只指定一次 {a}");
                let role = take(args, "第四席职责")?;
                ensure!(
                    matches!(role.as_str(), "controller" | "builder"),
                    "--fourth-role 仅支持 controller 或 builder"
                );
                q["fourthRole"] = json!(role);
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
            "--question" | "--decision" if lab => {
                ensure!(
                    q.get("prompt").is_none(),
                    "请只选一次 --question 或 --decision"
                );
                q["prompt"] = if a == "--question" {
                    json!("[lab-question] 保留首轮记录，核对并补交第二轮编号。")
                } else {
                    json!("[lab-decision] 演练核验记录的编号裁决")
                };
            }
            "--held" => q["held"] = json!(true),
            "--fixes" => {
                ensure!(q.get("maxFixes").is_none(), "请只指定一次 --fixes");
                let fixes = take(args, "返工上限")?
                    .parse::<u64>()
                    .context("--fixes 须为 0 至 5")?;
                ensure!(fixes <= 5, "--fixes 须为 0 至 5");
                q["maxFixes"] = json!(fixes);
            }
            "--op" => q["op"] = json!(take(args, "操作号")?),
            "--model" if !lab => q["model"] = json!(take(args, "模型名")?),
            "--criterion" if !lab => criteria.push(take(args, "验收条件")?),
            "--file" if !lab => files.push(take(args, "文件")?),
            "--tree" if !lab => trees.push(take(args, "目录")?),
            "--confirm" if !lab => q["confirm"] = json!(true),
            _ => bail!("不支持的交办参数，详见 forge mission help"),
        }
    }
    if light {
        ensure!(
            q["review"] == true
                && [
                    "structure",
                    "initialDuties",
                    "startRoles",
                    "maxRoles",
                    "threeMinutes",
                    "maxFixes",
                    "teamTurns",
                    "windowTurns",
                    "fourthRole",
                    "allowConsult"
                ]
                .iter()
                .all(|k| q.get(*k).is_none()),
            "轻量起步固定单人开工、独立终审和回合预算。自定义分工请用 mission new --structure team"
        );
        team_display::light(&mut q)?;
    }
    let team = q["structure"] == "team";
    if q.get("maxFixes").is_none() {
        q["maxFixes"] = json!(2);
    }
    if let Some(roles) = q.get("initialDuties").and_then(Value::as_array) {
        let count = roles.len() as u64;
        ensure!(
            team && q["startRoles"].as_u64().is_none_or(|n| n == count),
            "开工岗位仅适用于 team，须与起步人数一致"
        );
        q["startRoles"] = json!(count);
    }
    if team || q["structure"] == "adaptive" {
        let start = q["startRoles"].as_u64().unwrap_or(if team { 1 } else { 2 });
        let max = q["maxRoles"].as_u64().unwrap_or(if team { 6 } else { 4 });
        ensure!(
            team || ((2..=4).contains(&start) && (2..=4).contains(&max)),
            "动态扩编仅支持 2 至 4 人"
        );
        ensure!(start <= max, "--max-roles 不能低于 --start-roles");
        q["startRoles"] = json!(start);
        q["maxRoles"] = json!(max);
    } else {
        ensure!(
            q.get("startRoles").is_none() && q.get("maxRoles").is_none(),
            "指定起步人数或上限须使用 --structure adaptive 或 team"
        );
    }
    if team {
        ensure!(
            q.get("fourthRole").is_none(),
            "team 在审计后定岗，不接受 --fourth-role"
        );
        ensure!(
            q["review"] == true || q["startRoles"] == 1,
            "team 仅允许单人起步时使用 --solo"
        );
        for (key, default) in [("threeMinutes", 45), ("teamTurns", 48), ("windowTurns", 12)] {
            if q.get(key).is_none() {
                q[key] = json!(default);
            }
        }
        let start = q["startRoles"].as_u64().context("缺少起步人数")?;
        team_display::opening(
            start as usize,
            q["review"] == true,
            q["maxFixes"].as_u64().context("缺少退修上限")? as usize,
            q["teamTurns"].as_u64().context("缺少整单回合")? as usize,
            q["peer"] == true,
        )?;
    } else if q["structure"] == "adaptive" && q["startRoles"] != 4 && q["maxRoles"] == 4 {
        if q.get("threeMinutes").is_none() {
            q["threeMinutes"] = json!(45);
        }
        if q.get("fourthRole").is_none() {
            q["fourthRole"] = json!("controller");
        }
    } else {
        ensure!(
            q.get("threeMinutes").is_none() && q.get("fourthRole").is_none(),
            "--three-minutes 适用于 team 或可升至 4 人的动态扩编，--fourth-role 仅适用于后者"
        );
    }
    ensure!(
        team || (q.get("teamTurns").is_none() && q.get("windowTurns").is_none()),
        "设置回合额度须使用 --structure team"
    );
    ensure!(
        team || (q.get("teamDeadlineAt").is_none() && q.get("teamEstimatesMs").is_none()),
        "整单截止时间和分项估时仅适用 --structure team"
    );
    if q.get("structure").is_some() {
        ensure!(team || q["review"] == true, "该结构不能使用 --solo");
        ensure!(
            q["structure"] == "full" || q["allowConsult"] != true,
            "small、adaptive 和 team 不能使用 --consult"
        );
    } else {
        ensure!(
            q.get("originalRequest").is_none() && q.get("userReason").is_none(),
            "保存用户原话和理由时请指定 --structure small、full、adaptive 或 team"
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

const TEAM_DECISIONS: &[&str] = &[
    "invite", "hold", "correct", "resolve", "assign", "reassign", "replace", "retry",
];

// Local and external controllers use the same closed set of decisions. The
// service checks actual seat history, transfer of authority and phase at commit.
fn check_team_change(q: &Value) -> Result<()> {
    let decision = text(q, "decision");
    ensure!(
        TEAM_DECISIONS.contains(&decision),
        "组队决定仅支持 invite、hold、correct、resolve、assign、reassign、replace 或 retry"
    );
    ensure!(
        !text(q, "reason").trim().is_empty() && text(q, "reason").len() <= 4096,
        "请用 --reason 提供不超过 4096 字节的决定依据"
    );
    let can_assign = matches!(decision, "assign" | "reassign" | "replace");
    if let Some(roles) = q.get("roles") {
        ensure!(can_assign, "仅定岗、换岗或替换时可指定 --roles");
        let mut count = 0;
        for role in roles
            .as_str()
            .context("岗位表须为逗号分隔的字符串")?
            .split(',')
        {
            ensure!(
                matches!(
                    role.trim(),
                    "solo" | "lead" | "builder" | "controller" | "inspector" | "retired"
                ),
                "岗位表须按 A 至 F 依次填写合法岗位，退出者保留 retired"
            );
            count += 1;
        }
        ensure!(count <= 6, "岗位表最多 6 个位置");
    } else {
        ensure!(
            !matches!(decision, "reassign" | "replace"),
            "换岗或替换须用 --roles 指定岗位表"
        );
    }
    ensure!(
        q["authority"] != true || decision != "invite",
        "邀请审计时不能授予调度权"
    );
    if decision == "resolve" {
        ensure!(
            !text(q, "revise").trim().is_empty() && text(q, "revise").len() <= 8192,
            "纠偏须用 --revise 附不超过 8192 字节的独立复核证据"
        );
    } else {
        ensure!(
            q.get("revise").is_none(),
            "仅 resolve 可提交 --revise 复核证据"
        );
    }
    Ok(())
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
        "team-change" => q["decision"] = json!(take(args, "组队决定")?),
        "extend" => {
            let n = take(args, "追加次数")?
                .parse::<u64>()
                .context("追加次数须为正整数")?;
            ensure!((1..=5).contains(&n), "追加次数须为 1 至 5，累计上限为 5");
            q["add"] = json!(n);
        }
        "post" | "rework" | "answer" | "queue-answer" | "advise" | "confirm-copy" => {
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
        | "retry-supervision" | "reverify" | "add-member" => (),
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
                    | "queue-answer"
                    | "rework"
                    | "confirm-copy"
                    | "retry-supervision"
                    | "add-member"
                    | "team-change"
                    | "reverify"
            ) || seen.insert(flag.clone()),
            "请勿重复指定参数 {flag}"
        );
        match flag.as_str() {
            "--op" => q["op"] = json!(take(args, "操作号")?),
            "--epoch" => q["epoch"] = json!(take(args, "决定版")?.parse::<u64>()?),
            "--team-version" if action == "team-change" => {
                q["teamVersion"] = json!(take(args, "组队版")?.parse::<u64>()?)
            }
            "--reason" if action == "team-change" => q["reason"] = json!(take(args, "决定依据")?),
            "--roles" if action == "team-change" => q["roles"] = json!(take(args, "岗位表")?),
            "--authority" if action == "team-change" => q["authority"] = json!(true),
            "--revise" if action == "team-change" => {
                q["revise"] = json!(take(args, "独立复核证据")?)
            }
            "--role" if action == "add-member" => {
                let role = take(args, "拟任职责")?;
                ensure!(
                    matches!(role.as_str(), "inspector" | "controller" | "builder"),
                    "--role 仅支持 inspector、controller 或 builder"
                );
                q["role"] = json!(role);
            }
            "--text" if action == "retry-supervision" => {
                let note = take(args, "纠偏依据")?;
                ensure!(note.len() <= 8192, "纠偏依据不能超过 8192 字节");
                q["text"] = json!(note);
            }
            "--request" if action == "queue-answer" => {
                q["request"] = json!(take(args, "求助号")?.parse::<u64>()?)
            }
            "--rev" if action == "queue-answer" => {
                q["rev"] = json!(take(args, "施工轮次")?.parse::<u64>()?)
            }
            "--attempt" if action == "reverify" => q["attempt"] = json!(take(args, "尝试号")?),
            "--seq" if matches!(action, "extend" | "advise" | "reverify") => {
                q["seq"] = json!(take(args, "候选号")?.parse::<u64>()?)
            }
            "--check" if action == "confirm-copy" => q["check"] = json!(take(args, "核查码")?),
            "--confirm"
                if matches!(
                    action,
                    "handoff"
                        | "extend"
                        | "confirm-copy"
                        | "retry-supervision"
                        | "reverify"
                        | "add-member"
                ) =>
            {
                q["confirm"] = json!(true)
            }
            _ => bail!("多余的命令参数，详见 forge mission help"),
        }
    }
    if action == "team-change" {
        check_team_change(&q)?;
        if q.get("epoch").is_none() || q.get("teamVersion").is_none() {
            let current = status(mid)?;
            ensure!(
                current["id"] == mid
                    && current["structure"] == "team"
                    && current["team"].is_object(),
                "请核对 team 委托编号和组队状态"
            );
            for (key, value) in [
                ("epoch", &current["epoch"]),
                ("teamVersion", &current["team"]["version"]),
            ] {
                ensure!(
                    q.get(key).is_none_or(|n| n == value),
                    "组队或决定版本已改变，请刷新状态"
                );
                q[key] = value.clone();
            }
        }
        ensure!(
            ["epoch", "teamVersion"]
                .iter()
                .all(|k| q[*k].as_u64().is_some_and(|n| n > 0)),
            "请核对 --epoch 决定版与 --team-version 组队版"
        );
    } else if action == "add-member" {
        ensure!(
            q["role"].is_string() && q["confirm"] == true,
            "请明确指定 --role 并加 --confirm，先独立审计再履职"
        );
        // An explicitly pinned request may replay a receipt after promotion.
        // Only a fresh request borrows the current epoch from the server.
        if q.get("epoch").is_none() {
            let current = status(mid)?;
            ensure!(current["id"] == mid, "委托编号已变化，请刷新");
            let expected = addable_role(&current).context(
                "本委托当前无法中途补人，请核对动态分工、施工状态、已授权人数和待处理问题",
            )?;
            ensure!(
                q["role"] == expected,
                "下一预定席位为 --role {expected}，请核对分工"
            );
            q["epoch"] = current["epoch"].clone();
        }
        ensure!(
            q["epoch"].as_u64().is_some_and(|n| n > 0),
            "请指定有效的 --epoch 决定版"
        );
    } else if action == "reverify" {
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
            "请核对阻塞与路线审计结果，再指定 --epoch 决定版 --confirm"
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
    } else if action == "queue-answer" {
        ensure!(
            ["epoch", "request", "rev"]
                .iter()
                .all(|k| q[*k].as_u64().is_some_and(|v| v > 0)),
            "请核对 status 的施工提问，再指定 --epoch 决定版 --request 求助号 --rev 施工轮次"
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

fn addable_role(v: &Value) -> Option<&'static str> {
    let a = &v["adaptive"];
    if a["canAdd"] != true || a["roles"].as_u64()? >= a["maxRoles"].as_u64()? {
        return None;
    }
    match (a["roles"].as_u64()?, text(a, "fourthRole")) {
        (2, _) => Some("inspector"),
        (3, "controller") => Some("controller"),
        (3, "builder") => Some("builder"),
        _ => None,
    }
}

fn incoming_name(role: &str) -> &'static str {
    match role {
        "inspector" => "C 监察",
        "controller" => "D 主控",
        "builder" => "D 协作施工",
        _ => "新增席位",
    }
}

fn can_queue_answer(v: &Value) -> bool {
    let help = &v["help"];
    v["phase"] == "working"
        && v["needsAnswer"] == true
        && help["kind"] == "lead"
        && help["canQueueAnswer"] == true
        && help["blocker"].is_null()
        && v["earlyAnswer"]["state"] != "queued"
}

fn phase(v: &Value) -> &str {
    if v["team"]["budget"]["deadlinePassed"] == true {
        return "整单截止时间已到";
    }
    if v["phase"] == "working" && v["structure"] == "team" {
        match text(&v["team"], "stage") {
            "audit" => return team_display::audit_phase(&v["team"]),
            "internal" => return "在队独立复核",
            "escalated" => return "待实际控制者裁定",
            "correction" => return "待纠偏复核",
            "correcting" => return "A 纠偏中",
            "decision" => return "审计后待定岗",
            "handoff" => return "待确认履职",
            "blocked" => return "组队受阻",
            _ => (),
        }
    }
    match text(v, "phase") {
        "blocked" if v["adaptive"]["stage"] == "correction" => "路线待纠偏，暂不转正",
        "blocked" if v["help"]["blocker"].is_object() => "求助待核查",
        "blocked" if v["help"]["source"] == "supervision" => "监察待决",
        "blocked" if v["help"]["canAnswer"] == true => "待主控答复",
        "blocked" if v["needsAnswer"] == true => "有求助，请查状态",
        "held" => "暂缓启动",
        "working" if v["answerQueued"] == true || v["earlyAnswer"]["state"] == "queued" => {
            "已记录答复，尚未生效"
        }
        "working" if can_queue_answer(v) => "施工中，可提前答复",
        "working" if v["needsAnswer"] == true => "施工中有提问，请查状态",
        "working" => match text(&v["adaptive"], "stage") {
            "initial" => "新人待独立初判",
            "compare" => "新人待交叉核对",
            "audit" => "待路线审计结论",
            "correction" => "路线待纠偏，暂不转正",
            "submit" => "新人待提交交接",
            "finishing" => "待确认履职",
            "blocked" => "交接受阻",
            _ => "施工中",
        },
        "waiting_peer" => "等待反重力交付",
        "verifying" => "独立复验",
        "reviewing" => "复核中",
        "ready" => "待整体验收",
        "delivered" => "已交还（未写回）",
        "blocked"
            if v["adaptive"]["stage"] == "blocked" && v["adaptive"]["joining"].is_string() =>
        {
            "交接受阻"
        }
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

fn structure_label(v: &Value) -> String {
    if v["structure"] == "team" {
        let t = &v["team"];
        return if t["formalRoles"].is_number() && t["roles"].is_number() {
            format!(
                "动态组队 · 正式 {} 人，在队 {} 人",
                t["formalRoles"], t["roles"]
            )
        } else {
            "动态组队".into()
        };
    }
    let a = &v["adaptive"];
    if a.is_object() {
        if a["formalRoles"].is_number() && a["formalRoles"] != a["roles"] {
            return format!(
                "动态扩编 · 正式 {} 人，计划 {} 人（起步 {} 人，上限 {} 人）",
                a["formalRoles"], a["roles"], a["initialRoles"], a["maxRoles"]
            );
        }
        return format!(
            "动态扩编 · {} 人（起步 {} 人，上限 {} 人）",
            a["roles"], a["initialRoles"], a["maxRoles"]
        );
    }
    match text(v, "structure") {
        "small" => "小任务，主控亲自施工",
        "full" => "完整任务，主控派工",
        _ => "",
    }
    .to_owned()
}

fn team_lines(v: &Value, lines: &mut Vec<String>) {
    let t = &v["team"];
    if !t.is_object() {
        return;
    }
    if let Some(summary) = team_display::summary(t) {
        lines.extend(summary);
    } else {
        for key in ["headline", "seats", "next"] {
            if !text(t, key).is_empty() {
                lines.push(line(t, key, 800));
            }
        }
    }
    if !text(t, "proposalSeats").is_empty() {
        lines.push(format!(
            "拟定分工（未生效）  {}",
            line(t, "proposalSeats", 800)
        ));
    }
    let controller = if text(t, "controller").is_empty() {
        "已解除".into()
    } else {
        line(t, "controller", 12)
    };
    lines.push(format!(
        "组队版 {}  内部主控 {controller}  整单回合 {}/{}  最近 10 分钟 {}/{}",
        t["version"], t["usedTurns"], t["teamTurns"], t["recentTurns"], t["windowTurns"]
    ));
    if let Some(unlock) = team_display::unlock(t) {
        lines.push(unlock);
    }
    if t["authorityRequired"] == true {
        lines.push("请实际控制者核对主控冲突或失效交接，明确授权时才附 --authority。".into());
    }
    if t["mustAccept"] == true {
        lines.push("交接待 A 亲自确认接权。确认前沿用当前主控。".into());
    }
    if v["phase"] == "working" && t["stage"] == "correction" {
        lines.push("需改动副本时，可在 A 停下后用 team-change 的 correct 决定，说明修正范围，再由原审计者复查。".into());
    }
    let audit = &t["audit"];
    if !text(audit, "outcome").is_empty() {
        let result = match text(audit, "outcome") {
            "clear" => "未见重大偏差",
            "local" => "局部错误",
            "route" => "共同路线错误",
            "power" => "主控冲突",
            "insufficient" => "证据不足",
            _ => "待核对",
        };
        lines.push(format!("入场审计  {result}"));
        for (key, title) in [("evidence", "审计证据"), ("action", "审计建议")] {
            if !text(audit, key).is_empty() {
                lines.push(format!("{title}  {}", line(audit, key, 1200)));
            }
        }
    }
    if !text(t, "reason").is_empty() {
        lines.push(format!("组队依据  {}", line(t, "reason", 600)));
    }
    if let Some(members) = t["members"].as_array() {
        for m in members {
            let role = match text(m, "role") {
                "solo" => "独立施工",
                "lead" => "施工兼主控",
                "controller" => "专职主控",
                "builder" => "施工",
                "inspector" => "监察",
                "auditor" if !text(t, "auditLabel").is_empty() => text(t, "auditLabel"),
                "auditor" if t["stage"] == "handoff" => "试岗",
                "auditor" => "入场审计",
                "review" => continue, // The review Work is shown separately below.
                "retired" => "已退出",
                _ => "待核对",
            };
            lines.push(format!(
                "{} {role}  {}  {}",
                line(m, "seat", 8),
                line(m, "work", 100),
                line(m, "status", 40)
            ));
        }
    }
}

fn adaptive_lines(v: &Value, lines: &mut Vec<String>) {
    let a = &v["adaptive"];
    if !a.is_object() {
        return;
    }
    if text(a, "headline").is_empty() {
        lines.push(structure_label(v));
    }
    for key in ["headline", "seats", "next", "transition"] {
        if !text(a, key).is_empty() {
            lines.push(line(a, key, 600));
        }
    }
    if let Some(role) = addable_role(v) {
        lines.push(format!(
            "可立即请{}先审计  forge mission add-member {} --role {role} --epoch {} --confirm",
            incoming_name(role),
            text(v, "id"),
            v["epoch"]
        ));
    }
    if a["audit"].is_object() {
        let result = match text(&a["audit"], "outcome") {
            "clear" => "路线可行",
            "detour" => "偏离目标",
            "dead_end" => "现有路线无法继续",
            "insufficient" => "证据不足",
            _ => "结论待核对",
        };
        lines.push(format!("路线审计  {result}"));
        for (key, title) in [("evidence", "路线依据"), ("action", "审计建议")] {
            if !text(&a["audit"], key).is_empty() {
                lines.push(format!("{title}  {}", line(&a["audit"], key, 1200)));
            }
        }
    }
}

fn supervision_lines(v: &Value, lines: &mut Vec<String>) {
    let structure = structure_label(v);
    if structure.is_empty() || v["structure"] == "team" {
        return;
    }
    let state = &v["supervision"];
    let stage = match text(state, "stage") {
        "planning" => "拟定派工",
        "inspecting" => "独立监察",
        "dispatching" => "安排施工",
        "contributing" => "D 协作施工，A 负责集成",
        "working" => "施工中",
        "checking" if state["repairPending"] == true => "返工前监察",
        "responding" if state["repairPending"] == true => "主控核对返工范围",
        "checking" => "核查中",
        "responding" => "主控处理监察意见",
        "blocked" => "有阻塞",
        "finished" => "已结束",
        _ => "待核对",
    };
    if !v["adaptive"].is_object() {
        lines.push(format!("结构  {structure}    过程阶段  {stage}"));
    } else if v["adaptive"]["stage"] == "watching"
        && state["stage"] != "working"
        && state["stage"].is_string()
    {
        lines.push(format!("过程阶段  {stage}"));
    }
    if v["adaptive"]["roles"] != 2 && !text(state, "inspectionSummary").is_empty() {
        lines.push(line(state, "inspectionSummary", 160));
    }
    if v["adaptive"]["roles"] != 2 && !text(&state["inspectionProgress"], "summary").is_empty() {
        lines.push(line(&state["inspectionProgress"], "summary", 160));
    }
    if let Some(rows) = state["relatedLines"].as_array().filter(|r| !r.is_empty()) {
        lines.push(format!(
            "退修候选 #{} 的关联位置，供核查，不改变验收条件",
            state["relatedChecks"]["seq"]
        ));
        for row in rows.iter().filter_map(Value::as_str) {
            lines.push(format!("    {}", clip(&clean(row), 600)));
        }
    }
    if let Some(roles) = v["roleRequirements"].as_array() {
        let coverage = if v["rolesCovered"] == true {
            "各必需角色均已启动"
        } else {
            "仍有必需角色待启动"
        };
        let history = if v["adaptive"].is_object() {
            "（以下分配和启动次数含历史对话）"
        } else {
            ""
        };
        lines.push(format!("角色对话  {coverage}{history}"));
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
    let opinion = if state["stage"] == "checking" {
        "上次监察意见"
    } else {
        "监察意见"
    };
    for (key, label) in [("finding", opinion), ("decision", "主控决定")] {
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
    team_lines(v, &mut lines);
    adaptive_lines(v, &mut lines);
    let adaptive = v["adaptive"].is_object();
    let team = v["structure"] == "team";
    let owner = if v["owner"] == "external" {
        "反重力"
    } else {
        "Codex 本机"
    };
    let review = if v["review"] == true {
        "独立复核"
    } else if team {
        "单人自验"
    } else {
        "直接交还验收"
    };
    let owner_title = if adaptive || team {
        "实际控制者"
    } else {
        "主导"
    };
    lines.push(format!(
        "{owner_title}  {owner}    {review}    已返工 {} / {}",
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
    let members = if adaptive {
        [
            ("lead", "A 施工席"),
            ("reviewer", "B 成品审查席"),
            ("inspector", "C 监察席"),
            ("controller", "D 主控席"),
            ("builder", "D 协作施工席"),
        ]
    } else {
        [
            ("controller", "Forge 主控"),
            ("lead", if small { "主控兼施工" } else { "执行" }),
            ("inspector", "过程监察"),
            ("consult", "协查"),
            ("reviewer", "复核"),
        ]
    };
    for (key, title) in members {
        if team && key != "reviewer" {
            continue;
        }
        let w = &v[key];
        // The effective controller can still be A while D completes the first check.
        // Show D's own Work, without duplicating A or claiming handoff has finished.
        if adaptive && key == "controller" && v["lead"]["id"] == w["id"] {
            if let Some(d) = v["participants"].as_array().and_then(|all| {
                all.iter().find(|p| {
                    p["role"] == "controller" && p["current"] == true && p["valid"] == true
                })
            }) {
                lines.push(format!(
                    "{title}  {}  第 {} 轮  {}",
                    line(d, "work", 100),
                    d["rev"],
                    line(d, "status", 40)
                ));
            }
            continue;
        }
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
    let early = &v["earlyAnswer"];
    if early.is_object() {
        let result = match text(early, "state") {
            "queued" => "已记录，尚未生效。检查通过且问题仍有效时自动继续。".to_owned(),
            "applied" => format!("已生效，原工作第 {} 轮已排队。", early["nextRev"]),
            "expired" => format!("已失效，未发送。{}", line(early, "reason", 420)),
            _ => "请核对状态".to_owned(),
        };
        lines.push(format!(
            "提前答复  第 {} 轮求助 #{}  {result}",
            early["rev"], early["request"]
        ));
    }
    let help = &v["help"];
    if help.is_object() {
        let title = if help["source"] == "supervision" {
            format!("第 {} 轮监察待决", help["rev"])
        } else {
            format!("求助 #{}", help["id"])
        };
        lines.push(format!(
            "{title}  剩余返工 {} 次  答复将用 {} 次  详情见 --json status 的 help、reviewDecisions 和 checks",
            help["remaining"], help["cost"]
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
            if !text(extension, "reason").is_empty() {
                lines.push(format!("追加限制  {}", line(extension, "reason", 800)));
            }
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
        _ if team && v["team"]["budget"]["deadlinePassed"] == true => {
            format!("整单已到截止时间，请核对排期  forge mission status {mid} --details")
        }
        "held" => format!("forge mission start {mid}"),
        "paused" => format!("核对阻塞与交还后用 forge mission resume {mid}"),
        "ready" if team && v["team"]["budget"]["remainingFixes"] == 0 => {
            format!("核对封存文件后用 forge mission approve {mid}，已无剩余修正次数")
        }
        "ready" => format!("核对封存文件后用 forge mission approve {mid}，不通过用 rework 退修"),
        "working" if team && v["team"]["stage"] == "escalated" => {
            format!(
                "仅限实际控制者核实后裁决  forge mission team-change {mid} resolve --revise \"独立核验记录\" --authority --reason \"裁决依据\" --epoch {} --team-version {}",
                v["epoch"], v["team"]["version"]
            )
        }
        "working"
            if team
                && matches!(
                    text(&v["team"], "stage"),
                    "decision" | "correction" | "blocked"
                ) =>
        {
            let decision = match text(&v["team"], "stage") {
                "decision" => "assign",
                "correction" => "resolve --revise \"独立复核证据\"",
                _ => "retry",
            };
            let authority = if v["team"]["authorityRequired"] == true {
                " --authority"
            } else {
                ""
            };
            format!(
                "核对后操作  forge mission team-change {mid} {decision}{authority} --reason \"决定依据\" --epoch {} --team-version {}",
                v["epoch"], v["team"]["version"]
            )
        }
        "working" if can_queue_answer(v) => format!(
            "核对问题后可提前答复  forge mission queue-answer {mid} \"决定内容\" --epoch {} --request {} --rev {}",
            v["epoch"], help["id"], help["rev"]
        ),
        "working"
            if team
                && v["team"]["canInvite"] == true
                && !(v["team"]["policyVersion"] == 2
                    && (v["team"]["due"] == true || v["team"]["timing"]["partial"] == true)) =>
        {
            format!(
                "如需只读审计  forge mission team-change {mid} invite --reason \"增援依据\" --epoch {} --team-version {}",
                v["epoch"], v["team"]["version"]
            )
        }
        "blocked"
            if v["supervision"]["canRetry"] == true && v["adaptive"]["stage"] == "correction" =>
        {
            format!(
                "核对路线后重审  forge mission retry-supervision {mid} --epoch {} --confirm --text \"纠偏依据\"",
                v["epoch"]
            )
        }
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
        "blocked" if extension["maxAdd"] == 0 && v["team"]["policyVersion"] == 2 => {
            format!(
                "当前不能追加修正。请核对阻塞原因和终审预算  forge mission status {mid} --details"
            )
        }
        "blocked" if extension["maxAdd"] == 0 => "返工已达总上限 5 次，不能再追加。".into(),
        "blocked" if extension.is_object() => format!(
            "核对后可按原复核意见立即返工一次  forge mission extend {mid} 次数 --seq {} --epoch {} --confirm",
            extension["seq"], v["epoch"]
        ),
        "working" | "reviewing" | "verifying" => {
            format!("forge mission watch {mid} --until-question")
        }
        "blocked" => format!("核查阻塞原因和原始记录  forge mission --json status {mid}"),
        _ => String::new(),
    };
    if !next.is_empty() {
        lines.push(format!("下一步  {next}"));
    }
    lines.join("\n")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Status,
    Details,
    Pickup,
    Watch,
    UntilQuestion,
}

impl View {
    fn parse(action: &str, flags: &[String]) -> Result<Self> {
        match (action, flags) {
            ("status", []) => Ok(Self::Status),
            ("status", [flag]) if flag == "--details" => Ok(Self::Details),
            ("pickup", []) => Ok(Self::Pickup),
            ("watch", []) => Ok(Self::Watch),
            ("watch", [flag]) if flag == "--until-question" => Ok(Self::UntilQuestion),
            ("watch", _) => bail!("用法：forge mission watch ID [--until-question]"),
            _ => bail!("请只提供委托编号"),
        }
    }

    fn waiting(self, v: &Value) -> bool {
        matches!(self, Self::Watch | Self::UntilQuestion)
            && matches!(text(v, "phase"), "working" | "reviewing" | "verifying")
            && v["team"]["budget"]["deadlinePassed"] != true
            && !(v["phase"] == "working"
                && matches!(
                    text(&v["team"], "stage"),
                    "decision" | "correction" | "blocked" | "escalated"
                ))
            && !(self == Self::UntilQuestion && can_queue_answer(v))
    }

    fn output(self, v: &Value, raw: bool, waiting: bool) -> Result<Option<String>> {
        if self == Self::Pickup {
            ensure!(
                matches!(text(v, "phase"), "ready" | "delivered") && v["candidate"].is_object(),
                "没有可取的当前封存候选"
            );
        }
        // A single snapshot can be passed directly to ConvertFrom-Json.
        Ok(match (self, raw) {
            (Self::Details, false) => {
                let mut lines = vec![board(v)];
                lines.extend(team_display::details(&v["team"]));
                Some(lines.join("\n"))
            }
            (_, false) => Some(board(v)),
            (Self::UntilQuestion, true) if waiting => None,
            (Self::Pickup, true) => Some(v["candidate"].to_string()),
            _ => Some(v.to_string()),
        })
    }
}

// A running clock changes both the headline and the per-tier timer.
// avoid printing the entire goal, roster and work replies every two seconds.
fn watch_update<'a>(out: &'a str, previous: &str, v: &Value, raw: bool) -> &'a str {
    let clock = if v["structure"] == "team" {
        &v["team"]
    } else {
        &v["adaptive"]
    };
    if !raw && clock["policyVersion"] == 2 && clock["budget"].is_object() {
        let mut current = out.lines();
        let mut old = previous.lines();
        if current.next() == old.next()
            && current.next() == old.next()
            && let (Some(timer), Some(prev_timer)) = (current.next(), old.next())
            && timer.split_once(" / ").map(|(_, suffix)| suffix)
                == prev_timer.split_once(" / ").map(|(_, suffix)| suffix)
            && current.next() == old.next()
            && let (Some(next), Some(prior)) = (current.next(), old.next())
            && current.eq(old)
        {
            if next == prior {
                return timer;
            }
            for prefix in ["本档再用 ", "还需累计 "] {
                if let (Some(now), Some(before)) =
                    (next.strip_prefix(prefix), prior.strip_prefix(prefix))
                    && let (Some((_, a)), Some((_, b))) =
                        (now.split_once(" 秒"), before.split_once(" 秒"))
                    && a == b
                {
                    return next;
                }
            }
        }
        return out;
    }
    if !raw && !text(clock, "headline").is_empty() {
        let mut current = out.lines();
        let mut old = previous.lines();
        if current.next() == old.next()
            && let (Some(headline), Some(_)) = (current.next(), old.next())
        {
            if current.clone().eq(old.clone()) {
                return headline;
            }
            // Match the seat line and everything after the next-node line.
            // A threshold, deferral or other material change still prints the board.
            if clock["tierMs"].is_number()
                && !text(clock, "seats").is_empty()
                && current.next() == old.next()
                && let (Some(next), Some(prior)) = (current.next(), old.next())
                && let (Some((_, now)), Some((_, before))) =
                    (next.split_once(" 秒"), prior.split_once(" 秒"))
                && now == before
                && current.eq(old)
            {
                return next;
            }
        }
    }
    out
}

fn display(mid: &str, view: View, raw: bool) -> Result<()> {
    let mut previous = String::new();
    loop {
        let v = if view == View::Pickup {
            call(&json!({"cmd":"mission","action":"pickup","id":mid}))?
        } else {
            status(mid)?
        };
        let waiting = view.waiting(&v);
        if let Some(out) = view.output(&v, raw, waiting)?
            && out != previous
        {
            println!("{}", watch_update(&out, &previous, &v, raw));
            io::stdout().flush()?;
            previous = out;
        }
        if !waiting {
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
        eprintln!(
            "NEXT Forge  ·  1 离线演练    2 自定义交办    3 委托列表    4 查看进度    5 轻量起步"
        );
        argv = match ask("选择一项，留空查看帮助")?.as_str() {
            "1" => vec!["lab".into()],
            "2" => vec!["new".into()],
            "3" => vec!["list".into()],
            "4" => vec!["status".into(), required("委托编号")?],
            "5" => vec!["light".into()],
            _ => vec!["help".into()],
        };
    }
    if !raw && (argv == ["new"] || argv == ["light"]) {
        argv = wizard(argv == ["light"])?;
    }
    let mut args = argv.into_iter();
    let mut action = args.next().unwrap_or_default();
    let req = match action.as_str() {
        "help" | "--help" | "-h" | "" => {
            println!("{HELP}");
            return Ok(());
        }
        "lab" | "new" => create(action == "lab", &mut args)?,
        "light" => {
            action = "new".to_owned();
            create_request(false, true, &mut args)?
        }
        "timing" => {
            let mid = take(&mut args, "委托编号")?;
            ensure!(args.len() == 0, "请只提供委托编号");
            let data = call(&json!({"cmd":"mission","action":"timing","id":mid}))?;
            if raw {
                println!("{data}");
            } else {
                println!("{}  ·  {}  ·  耗时快照", text(&data, "id"), phase(&data));
                for line in data["lines"]
                    .as_array()
                    .context("耗时记录无效")?
                    .iter()
                    .filter_map(Value::as_str)
                {
                    println!("{line}");
                }
            }
            return Ok(());
        }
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
            return display(&mid, View::parse(&action, args.as_slice())?, raw);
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
        if action == "add-member" {
            println!(
                "已登记{}入场。初判、交叉核对和路线审计通过后，另行核对履职回执。原决定版 {}。",
                incoming_name(text(&req, "role")),
                req["epoch"]
            );
        } else if action == "queue-answer" {
            println!(
                "登记回执  求助 #{} 的答复已记录，登记时尚未生效。请在 status 核对最新结果。",
                result["earlyAnswer"]["request"]
            );
        } else if action == "advise" {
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
        if result["adaptive"].is_object() {
            println!("操作时分工  {}", structure_label(&result));
        }
        if result["team"].is_object() {
            let mut lines = Vec::new();
            team_lines(&result, &mut lines);
            println!("{}", lines.join("\n"));
            if action == "team-change" {
                println!(
                    "本次请求使用决定版 {}、组队版 {}。重放回执请沿用原参数。",
                    req["epoch"], req["teamVersion"]
                );
            }
        }
        println!("查看进度  forge mission status {mid}");
        if matches!(action.as_str(), "new" | "lab" | "start" | "queue-answer")
            && result["phase"] == "working"
        {
            println!("等到可答复或需要处理时返回  forge mission watch {mid} --until-question");
        }
        if req["owner"] == "external" || req["peer"] == true || action == "handoff" {
            println!("外部接入  forge mission bind {mid}  （标准输出含凭证）");
        }
    }
    Ok(())
}

// This list is deliberately independent of the local operator's commands.
const TOOLS: &[(&str, &str)] = &[
    (
        "team_change",
        "仅 team 外部主控。核对 status.epoch、team.version、成员和审计记录。平台到点独立调度，施工者只报线索。invite 只请新人审计，hold 维持，correct 让停下的 A 受控修正后交原审计者复查，resolve 须附 revise 复核证据，retry 重试受阻回合，assign 审计后定岗，reassign 原班换岗，replace 退场再请新人。escalated 裁决须用 resolve 并附 authority=true，换主控、裁定主控冲突和重启失效交接也须明确授权。每次须提供 reason。",
    ),
    (
        "timing",
        "仅主控可用。查询本委托的耗时、角色回合、求助与重试提示。只读快照，角色时间有重叠，不能据此判断网络故障时长。",
    ),
    (
        "status",
        "查看本委托、epoch、help 待办、reviewDecisions 历次尝试、checks 依据和候选。help.canQueueAnswer 表示可提前答复，earlyAnswer.state 表示最近一次登记结果。help.source=supervision 时核对本轮监察意见。内容仅供核验。",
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
        "queue_answer",
        "仅主控。help.canQueueAnswer 为 true 时，核对施工问题，填当前 epoch、request=help.id、rev=help.rev 和决定 text。已记录不等于已生效。检查通过且问题仍有效时自动继续，不扣返工。查 status.earlyAnswer 核对结果。",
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
    if matches!(action, "status" | "pickup" | "timing") {
        return object(json!({}));
    }
    let mut fields = json!({
        "op":{"type":"string","minLength":1,"description":"本次操作的唯一编号。仅重试相同请求时复用。"},
        "epoch":{"type":"integer","minimum":1,"description":"最近一次 status 返回的决定版。"}
    });
    match action {
        "team_change" => {
            fields["teamVersion"] =
                json!({"type":"integer","minimum":1,"description":"status.team.version"});
            fields["decision"] = json!({"type":"string","enum":TEAM_DECISIONS});
            fields["reason"] = string.clone();
            fields["revise"] = string;
            fields["authority"] = json!({"type":"boolean"});
            fields["roles"] = json!({"type":"string","minLength":1,"description":"按 A 至 F 顺序用英文逗号分隔 solo、lead、controller、builder、inspector、retired，退出者保留位置。reassign、replace 必填。"});
            let mut spec = object(fields);
            spec["required"] = json!(["op", "epoch", "teamVersion", "decision", "reason"]);
            return spec;
        }
        "post" | "rework" | "answer" => fields["text"] = string,
        "queue_answer" => {
            fields["request"] = json!({"type":"integer","minimum":1});
            fields["rev"] = json!({"type":"integer","minimum":1});
            fields["text"] = string;
        }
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

// Each schema is a closed record. Check all required keys and validate every
// provided value, including optional fields, rejecting extras at every depth.
fn valid(spec: &Value, v: &Value) -> bool {
    if let Some(allowed) = spec["enum"].as_array() {
        return allowed.contains(v);
    }
    match text(spec, "type") {
        "object" => v.as_object().is_some_and(|map| {
            let props = spec["properties"].as_object().unwrap();
            spec["required"].as_array().is_some_and(|keys| {
                keys.iter()
                    .all(|k| k.as_str().is_some_and(|key| map.contains_key(key)))
            }) && map
                .iter()
                .all(|(k, x)| props.get(k).is_some_and(|s| valid(s, x)))
        }),
        "boolean" => v.is_boolean(),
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
    if action == "team_change" {
        check_team_change(&q)?;
    }
    q["cmd"] = json!("mission");
    q["action"] = json!(match action {
        "queue_answer" => "queue-answer",
        "team_change" => "team-change",
        _ => action,
    });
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
        "team_change" | "team-change" => {
            state["owner"] == "external" && state["structure"] == "team"
        }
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
    fn light_uses_reviewed_team_and_keeps_scope_and_confirmation() -> Result<()> {
        let base = [
            ".",
            "修复导出",
            "--criterion",
            "回读一致",
            "--file",
            "report.csv",
            "--held",
        ];
        let mut approved = base.to_vec();
        approved.push("--confirm");
        let q = create_request(false, true, &mut args(&approved))?;
        assert_eq!(q["structure"], "team");
        assert_eq!(q["startRoles"], 1);
        assert_eq!(q["maxFixes"], 2);
        assert_eq!(q["teamTurns"], 10);
        assert_eq!(q["changeScope"]["files"], json!(["report.csv"]));
        assert!(q["review"] == true && q["held"] == true && q["confirm"] == true);
        assert!(create_request(false, true, &mut args(&base)).is_err());
        for conflict in [
            vec!["--solo"],
            vec!["--team-turns", "48"],
            vec!["--structure", "full"],
            vec!["--fixes", "0"],
        ] {
            let mut bad = approved.clone();
            bad.extend(conflict);
            assert!(create_request(false, true, &mut args(&bad)).is_err());
        }
        Ok(())
    }

    #[test]
    fn opening_duties_are_scoped_to_team_and_match_the_headcount() -> Result<()> {
        let req = create(
            true,
            &mut args(&["--structure", "team", "--roles", "lead, builder, inspector"]),
        )?;
        assert_eq!(
            req["initialDuties"],
            json!(["lead", "builder", "inspector"])
        );
        assert_eq!(req["startRoles"], 3);
        for bad in [
            vec![
                "--structure",
                "team",
                "--roles",
                "lead,builder",
                "--start-roles",
                "1",
            ],
            vec!["--structure", "adaptive", "--roles", "lead,builder"],
            vec!["--structure", "team", "--roles", "lead,retired"],
            vec![
                "--structure",
                "team",
                "--roles",
                "lead,builder",
                "--max-roles",
                "1",
            ],
        ] {
            assert!(create(true, &mut args(&bad)).is_err());
        }
        Ok(())
    }

    #[test]
    fn team_creation_is_explicit_and_retains_independent_review_by_default() -> Result<()> {
        let demo = create(true, &mut args(&["--structure", "team"]))?;
        assert_eq!(demo["startRoles"], 1);
        assert_eq!(demo["maxRoles"], 6);
        assert_eq!(demo["threeMinutes"], 45);
        assert_eq!(demo["teamTurns"], 48);
        assert_eq!(demo["windowTurns"], 12);
        assert_eq!(demo["maxFixes"], 2);
        assert_eq!(demo["review"], true);
        let solo = create(
            true,
            &mut args(&[
                "--structure",
                "team",
                "--solo",
                "--fixes",
                "0",
                "--team-turns",
                "1",
                "--max-roles",
                "1",
            ]),
        )?;
        assert_eq!(solo["review"], false);
        for start in ["1", "2", "3", "4", "5", "6"] {
            let req = create(
                false,
                &mut args(&[
                    ".",
                    "修复导出",
                    "--criterion",
                    "示例可导出",
                    "--start-roles",
                    start,
                    "--fixes",
                    if start == "6" { "1" } else { "2" },
                    "--structure",
                    "team",
                    "--max-roles",
                    "6",
                    "--three-minutes",
                    "60",
                    "--external",
                    "--original-request",
                    "保留兼容",
                    "--user-reason",
                    "仍有旧入口",
                    "--team-turns",
                    "33",
                    "--window-turns",
                    "7",
                    "--confirm",
                ]),
            )?;
            assert_eq!(req["startRoles"], start.parse::<u64>()?);
            assert_eq!(req["threeMinutes"], 60);
            assert_eq!(req["teamTurns"], 33);
            assert_eq!(req["windowTurns"], 7);
            assert_eq!(req["originalRequest"], "保留兼容");
            assert_eq!(req["userReason"], "仍有旧入口");
            assert_eq!(req["owner"], "external");
            assert!(req.get("fourthRole").is_none());
        }
        for flags in [
            vec!["--consult"],
            vec!["--fourth-role", "builder"],
            vec!["--start-roles", "2", "--solo"],
            vec!["--start-roles", "0"],
            vec!["--max-roles", "7"],
            vec!["--start-roles", "4", "--max-roles", "3"],
            vec!["--team-turns", "0"],
            vec!["--window-turns", "1.5"],
            vec!["--team-turns", "4097"],
            vec!["--window-turns", "10", "--window-turns", "12"],
            vec!["--start-roles", "6", "--team-turns", "6"],
        ] {
            let mut all = vec!["--structure", "team"];
            all.extend(flags);
            assert!(create(true, &mut args(&all)).is_err(), "{all:?}");
        }
        assert!(create(true, &mut args(&["--team-turns", "48"])).is_err());
        assert!(
            create(
                true,
                &mut args(&["--structure", "adaptive", "--window-turns", "12"])
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn team_preflight_reserves_all_promised_reviews_and_revision_turns() -> Result<()> {
        let config = |options: &[&str]| {
            let mut all = vec!["--structure", "team"];
            all.extend_from_slice(options);
            create(true, &mut args(&all))
        };
        let err = config(&["--start-roles", "6"]).unwrap_err().to_string();
        assert!(err.contains("缺 1 个对话"), "{err}");
        assert!(
            config(&[
                "--roles",
                "controller,builder,builder,inspector,builder,inspector"
            ])
            .is_err()
        );
        assert!(config(&["--fixes", "2", "--fixes", "1"]).is_err());
        assert!(config(&["--fixes", "6"]).is_err());
        for (start, fixes, min) in [
            ("1", "2", 6),
            ("2", "5", 14),
            ("5", "2", 11),
            ("6", "1", 10),
            ("6", "0", 8),
        ] {
            let req = config(&[
                "--start-roles",
                start,
                "--max-roles",
                "6",
                "--fixes",
                fixes,
                "--team-turns",
                &min.to_string(),
            ])?;
            assert_eq!(req["maxFixes"], fixes.parse::<u64>()?);
            let err = config(&[
                "--start-roles",
                start,
                "--fixes",
                fixes,
                "--team-turns",
                &(min - 1).to_string(),
            ])
            .unwrap_err()
            .to_string();
            assert!(err.contains("缺 1 个回合"), "{start}/{fixes} · {err}");
        }
        assert!(config(&["--solo", "--team-turns", "2"]).is_err());
        assert_eq!(config(&["--solo", "--team-turns", "3"])?["maxFixes"], 2);
        assert!(config(&["--peer", "--team-turns", "6"]).is_err());
        assert_eq!(config(&["--peer", "--team-turns", "7"])?["peer"], true);
        Ok(())
    }

    #[test]
    fn team_deadline_and_per_role_estimates_are_explicit() -> Result<()> {
        let config = |flags: &[&str]| {
            let mut fields = vec!["--structure", "team"];
            fields.extend_from_slice(flags);
            create(true, &mut args(&fields))
        };
        let default = config(&[])?;
        assert!(
            default.get("teamDeadlineAt").is_none() && default.get("teamEstimatesMs").is_none()
        );
        let full = config(&[
            "--team-deadline-at",
            "4102444800000",
            "--team-estimates-ms",
            "lead=60000, member=30000, audit=20000, review=45000",
        ])?;
        assert_eq!(full["teamDeadlineAt"], 4102444800000_i64);
        assert_eq!(
            full["teamEstimatesMs"],
            json!({"lead":60000,"member":30000,"audit":20000,"review":45000})
        );
        let partial = create(
            false,
            &mut args(&[
                ".",
                "交付记录",
                "--criterion",
                "逐项检查",
                "--team-estimates-ms",
                r#"{"review":5000}"#,
                "--structure",
                "team",
                "--confirm",
            ]),
        )?;
        assert_eq!(partial["teamEstimatesMs"], json!({"review":5000}));
        assert!(partial.get("teamDeadlineAt").is_none());
        for flags in [
            vec!["--team-deadline-at", "0"],
            vec!["--team-deadline-at", "2.5"],
            vec!["--team-deadline-at", "9223372036854775808"],
            vec![
                "--team-deadline-at",
                "4102444800000",
                "--team-deadline-at",
                "4102444900000",
            ],
            vec![
                "--team-estimates-ms",
                "lead=1",
                "--team-estimates-ms",
                "review=2",
            ],
            vec!["--team-estimates-ms", "lead=1,lead=2"],
            vec!["--team-estimates-ms", "lead=-1"],
            vec!["--team-estimates-ms", "lead=0"],
            vec!["--team-estimates-ms", "lead=1.5"],
            vec!["--team-estimates-ms", "builder=1"],
            vec!["--team-estimates-ms", r#"{"review":true}"#],
            vec!["--team-estimates-ms", r#"{"audit":"1"}"#],
            vec!["--team-estimates-ms", r#"{"member":null}"#],
            vec!["--team-estimates-ms", "[]"],
        ] {
            assert!(config(&flags).is_err(), "{flags:?}");
        }
        assert!(create(true, &mut args(&["--team-deadline-at", "4102444800000"])).is_err());
        assert!(
            create(
                true,
                &mut args(&["--structure", "adaptive", "--team-estimates-ms", "lead=1"])
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn team_deadline_is_separate_from_effective_time_and_reconnects() -> Result<()> {
        let mut state = json!({"id":"m","phase":"working","epoch":1,"structure":"team","team":{
            "policyVersion":2,"version":1,"stage":"working","seats":"A 独立施工","formalRoles":1,
            "thresholdMs":600000,"nextThresholdMs":600000,"tierMs":540000,"started":1,"reviews":0,
            "next":"本档再用 60 秒由平台独立检查。已授权自动入场",
            "members":[{"work":"a","seat":"A","role":"solo","status":"running"}],
            "budget":{"parallelLimit":2,"parallelUsed":1,"parallelFree":1,"windowFree":0,
                "waitReason":"window","deadlineAt":4102444800000_i64,"deadlinePassed":false,
                "forecast":{"finishAt":4102444600000_i64,"incomplete":true,"estimatesMs":{},
                            "jobs":[["review",101,101]],"slackMs":200000}},
            "timing":{"live":false,"asOf":900000,"wallMs":900000,"activeMs":540000,
                "members":[{"work":"a","waits":[["retry",540000,900000]]}]}}});
        let before = board(&state);
        for expected in [
            "执行中 1/2",
            "重连等待",
            "还需累计 60 秒有效工作",
            "整单截止",
            "仅滚动窗口下界",
            "等待滚动窗口释放",
        ] {
            assert!(before.contains(expected), "{expected} · {before}");
        }
        assert!(!before.contains("已授权自动入场"));
        let detail = View::Details.output(&state, false, false)?.unwrap();
        assert!(detail.contains("未提供耗时") && detail.contains("至多剩余 200000 毫秒"));
        assert!(!detail.contains("预计完成"));
        state["team"]["tierMs"] = json!(542000);
        state["team"]["budget"]["forecast"]["finishAt"] = json!(4102444602000_i64);
        let tick = board(&state);
        assert_eq!(
            watch_update(&tick, &before, &state, false),
            tick.lines().nth(4).unwrap()
        );
        state["team"]["timing"]["partial"] = json!(true);
        state["team"]["next"] = json!("已到时间锁，平台独立调度审计");
        state["team"]["due"] = json!(true);
        let partial = board(&state);
        assert!(partial.contains("有效工时记录不全") && !partial.contains("已到时间锁"));
        state["team"]["budget"]["waitReason"] = json!("parallel");
        state["team"]["budget"]["forecast"] = json!({"finishAt":4102444900000_i64,"incomplete":false,
            "warning":"至少还缺 100000 毫秒","estimatesMs":{"audit":30000},"jobs":[["audit",100,30100]]});
        let details = View::Details.output(&state, false, false)?.unwrap();
        for expected in [
            "预计完成",
            "并发已满",
            "独立审计 30000 毫秒",
            "至少还缺 100000 毫秒",
        ] {
            assert!(details.contains(expected), "{expected} · {details}");
        }
        state["team"]["budget"]["deadlinePassed"] = json!(true);
        assert!(!View::Watch.waiting(&state));
        assert!(board(&state).contains("整单已到截止时间"));
        assert_eq!(
            View::Status.output(&state, true, false)?,
            Some(state.to_string())
        );
        Ok(())
    }

    #[test]
    fn team_watch_follows_the_original_auditor_through_rechecks() {
        let mut v = json!({"id":"m","epoch":2,"phase":"working","structure":"team","review":true,
            "team":{"policyVersion":2,"stage":"audit","formalRoles":1,"roles":2,
                "budget":{"regularLimit":5,"reviewReserve":3,"remainingFixes":1},
                "started":2,"reviews":0,"tierMs":600_000,"thresholdMs":600_000,
                "obligation":{"id":"ob","source":"timer","stage":"queued","leadRev":1},
                "members":[{"seat":"B","work":"aud","status":"queued","role":"auditor"}]}});
        let mut previous = String::new();
        for (label, state, next) in [
            ("待启动纠偏复查", "queued", "B 等待复查 A 第 2 轮"),
            ("纠偏复查中", "running", "B 原审计者复查 A 第 2 轮"),
            ("已交结论，等 A 收工", "done", "等待 A 结束本轮"),
        ] {
            v["team"]["auditLabel"] = json!(label);
            v["team"]["seats"] = json!(format!("A 独立施工 · B {label}"));
            v["team"]["next"] = json!(next);
            v["team"]["members"][0]["status"] = json!(state);
            v["team"]["obligation"]["stage"] =
                json!(if state == "queued" { "queued" } else { "audit" });
            let current = board(&v);
            let rows = current.lines().take(5).collect::<Vec<_>>();
            assert!(rows[0].contains(label) && rows[1].contains(label) && rows[2].contains(label));
            assert!(rows[4].contains(next) && rows[4].contains("触发时施工第 1 轮"));
            assert!(!current.contains("入场审计") && !current.contains("只读初判"));
            assert_eq!(watch_update(&current, &previous, &v, false), current);
            previous = current;
        }
    }

    #[test]
    fn team_v2_surfaces_duty_clock_resources_and_obligation_before_details() -> Result<()> {
        let mut v = json!({"id":"m","epoch":7,"structure":"team","phase":"working","review":true,
            "team":{"policyVersion":2,"stage":"audit","version":4,"roles":2,"formalRoles":1,"controller":"A",
            "seats":"A 施工 · B 待启动审计","tierMs":600000,"thresholdMs":600000,
            "started":2,"reviews":0,"next":"等 B 独立初判","teamTurns":48,"usedTurns":1,
            "members":[{"seat":"A","work":"wa","status":"running","role":"solo"},
                       {"seat":"B","work":"wb","status":"queued","role":"auditor"}],
            "obligation":{"id":"ob1","stage":"queued","source":"timer","epoch":6,"reason":"本档时锁已到"},
            "budget":{"regularLimit":5,"totalLimit":8,"reviewLimit":6,"reviewReserve":3,"remainingFixes":2,
            "lockedTurns":1,"requiredTurns":7,"availableTurns":39},
            "timing":{"activeMs":600000,"wallMs":620000,"live":true,"partial":false,
            "intervals":[[1000,601000]],"waits":[["paused",601000,621000]],
            "members":[{"work":"wa","activeMs":600000,"waits":[["answer",0,1000]]}]}}});
        let before = board(&v);
        let rows = before.lines().take(5).collect::<Vec<_>>();
        assert!(rows[0].contains("审计待启动"));
        assert!(
            rows[1].contains("1 人在岗")
                && rows[1].contains("B 待启动审计")
                && rows[1].contains("执行中 1/4")
        );
        assert!(rows[2].contains("10:00 / 10:00") && rows[2].contains("平台时间锁"));
        assert!(
            rows[3].contains("常规 2/5")
                && rows[3].contains("预留 3")
                && rows[3].contains("修正 2 次")
        );
        assert!(
            rows[4].contains("等 B") && rows[4].contains("ob1") && rows[4].contains("本档时锁已到")
        );
        assert!(!before.contains("墙钟"));
        let details = View::parse("status", args(&["--details"]).as_slice())?;
        let full = details.output(&v, false, false)?.unwrap();
        for expected in [
            "锁定 1",
            "可用 39",
            "墙钟 10:20",
            "[1000, 601000)",
            "暂停",
            "等待答复",
        ] {
            assert!(full.contains(expected), "{expected} · {full}");
        }
        assert_eq!(details.output(&v, true, false)?, Some(v.to_string()));
        assert!(View::parse("watch", args(&["--details"]).as_slice()).is_err());
        v["team"]["tierMs"] = json!(602000);
        let tick = board(&v);
        assert_eq!(
            watch_update(&tick, &before, &v, false),
            tick.lines().nth(2).unwrap()
        );
        v["team"]["next"] = json!("本档再用 45 秒由平台独立检查");
        let countdown = board(&v);
        v["team"]["next"] = json!("本档再用 43 秒由平台独立检查");
        let changed = board(&v);
        assert_eq!(
            watch_update(&changed, &countdown, &v, false),
            changed.lines().nth(4).unwrap()
        );
        v["team"]["budget"]["remainingFixes"] = json!(1);
        let updated = board(&v);
        assert_eq!(watch_update(&updated, &changed, &v, false), updated);
        v["team"]["stage"] = json!("escalated");
        v["team"]["obligation"]["stage"] = json!("escalated");
        assert!(!View::Watch.waiting(&v));
        assert!(board(&v).contains("resolve --revise") && board(&v).contains("--authority"));
        v["team"]["stage"] = json!("working");
        v["team"]["obligation"]["stage"] = json!("resolved");
        v["team"]["nextThresholdMs"] = json!(1_200_000);
        v["team"]["budget"]["nextUnlockAt"] = json!(57_600_105);
        assert!(board(&v).contains("10:02 / 20:00"));
        assert!(board(&v).contains("北京时间 00:00:00.105"));
        v["phase"] = json!("blocked");
        v["candidate"] = json!({"seq":1});
        v["extension"] = json!({"maxAdd":0,"seq":1,"reason":"独立终审缺 1 个对话"});
        let stop = board(&v);
        assert!(stop.contains("独立终审缺 1 个对话"));
        assert!(!stop.contains("已达总上限 5 次"));
        Ok(())
    }

    #[test]
    fn team_change_reads_both_versions_together_and_can_replay_a_pinned_receipt() -> Result<()> {
        let read =
            |mid: &str| Ok(json!({"id":mid,"structure":"team","epoch":5,"team":{"version":9}}));
        let parse = |fields: &[&str]| {
            change_with_status("team-change", "m", &mut args(fields), false, read)
        };
        let invite = parse(&["invite", "--reason", "核对第二分支", "--op", "invite1"])?;
        assert_eq!(
            invite,
            json!({"cmd":"mission","action":"team-change","id":"m","epoch":5,"teamVersion":9,"op":"invite1","decision":"invite","reason":"核对第二分支"})
        );
        let old = change_with_status(
            "team-change",
            "m",
            &mut args(&[
                "invite",
                "--op",
                "invite1",
                "--epoch",
                "5",
                "--team-version",
                "9",
                "--reason",
                "核对第二分支",
            ]),
            true,
            |_| panic!("重放不借用新状态"),
        )?;
        assert_eq!(old, invite);
        assert_eq!(
            parse(&["assign", "--reason", "按审计建议定岗", "--epoch", "5"])?["teamVersion"],
            9
        );
        let transfer = parse(&[
            "reassign",
            "--roles",
            "builder,controller,retired",
            "--reason",
            "将调度交给 B",
            "--authority",
        ])?;
        assert_eq!(transfer["authority"], true);
        assert_eq!(transfer["roles"], "builder,controller,retired");
        let proof = parse(&[
            "resolve",
            "--reason",
            "裁决冲突",
            "--revise",
            "复核了两份调度记录",
            "--authority",
        ])?;
        assert_eq!(proof["revise"], "复核了两份调度记录");
        for fields in [
            vec!["invite"],
            vec!["invite", "--reason", " "],
            vec!["assign", "--reason", "复看", "--epoch", "4"],
            vec!["invite", "--reason", "核对", "--team-version", "8"],
            vec!["invite", "--reason", "核对", "--roles", "lead,builder"],
            vec!["resolve", "--reason", "缺证据"],
            vec!["hold", "--reason", "维持", "--revise", "无"],
            vec!["replace", "--reason", "替换"],
            vec!["reassign", "--reason", "测试", "--roles", "lead,,builder"],
            vec!["invite", "--reason", "初判", "--authority"],
            vec!["retry", "--reason", "复跑", "--reason", "重复"],
            vec!["force", "--reason", "跳过审计"],
        ] {
            assert!(parse(&fields).is_err(), "{fields:?}");
        }
        assert!(
            change_with_status(
                "team-change",
                "m",
                &mut args(&["invite", "--reason", "核对"]),
                true,
                |_| Ok(json!({"id":"m","structure":"full","epoch":5}))
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn team_mcp_is_owner_only_with_closed_decision_fields() -> Result<()> {
        let exposed = |state: Value| {
            tools(&state)["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["name"] == "forge_mission_team_change")
        };
        assert!(exposed(json!({"owner":"external","structure":"team"})));
        assert!(!exposed(json!({"owner":"external","structure":"full"})));
        assert!(!exposed(
            json!({"owner":"codex","peer":true,"structure":"team"})
        ));
        assert!(!offered(
            &json!({"owner":"codex","peer":true,"structure":"team"}),
            "team-change"
        ));
        let base =
            json!({"op":"o","epoch":2,"teamVersion":4,"reason":"普通变更","decision":"hold"});
        for decision in [
            "hold", "invite", "retry", "correct", "assign", "reassign", "replace", "resolve",
        ] {
            let mut fields = base.clone();
            fields["decision"] = json!(decision);
            match decision {
                "resolve" => {
                    fields["revise"] = json!("独立复核证据");
                    fields["authority"] = json!(true);
                }
                "reassign" | "replace" => fields["roles"] = json!("lead,builder,retired"),
                "retry" | "correct" => fields["authority"] = json!(true),
                _ => (),
            }
            let q = tool("team_change", fields)?;
            assert_eq!(q["action"], "team-change");
            assert_eq!(q["token"], "secret");
            assert_eq!(q["teamVersion"], 4);
        }
        for (key, value) in [
            ("epoch", json!(0)),
            ("teamVersion", json!("4")),
            ("authority", json!("true")),
            ("decision", json!("force")),
            ("decision", json!("resolve")),
            ("revise", json!("伪造")),
            ("reason", json!(" ")),
            ("roles", json!("controller")),
            ("token", json!("override")),
            ("id", json!("other")),
        ] {
            let mut q = base.clone();
            q[key] = value;
            assert!(tool("team_change", q).is_err(), "{key}");
        }
        let mut missing = base;
        missing.as_object_mut().unwrap().remove("teamVersion");
        assert!(tool("team_change", missing).is_err());
        Ok(())
    }

    #[test]
    fn team_watch_keeps_staffing_and_decisions_visible_without_repeating_clock_ticks() {
        let mut v = json!({"id":"m","epoch":7,"structure":"team","phase":"working","review":true,
            "team":{"stage":"working","version":3,"roles":2,"formalRoles":2,"controller":"B",
            "headline":"2 人在岗 · 本档 1 分 1 秒 / 20 分钟 · 常规 2 / 6 · 终审 0 / 2",
            "seats":"A 施工 · B 专职主控","next":"本档再用 1139 秒复看，有证据可提前申请审计",
            "tierMs":61000,"canInvite":true,"teamTurns":48,"windowTurns":12,"usedTurns":3,"recentTurns":3,
            "members":[{"seat":"A","role":"builder","work":"a","status":"running"},{"seat":"B","role":"controller","work":"b","status":"done"}]}});
        let first = board(&v);
        assert_eq!(first.lines().nth(1), v["team"]["headline"].as_str());
        assert_eq!(first.lines().nth(2), v["team"]["seats"].as_str());
        assert_eq!(first.lines().nth(3), v["team"]["next"].as_str());
        assert!(
            first.contains("内部主控 B")
                && first.contains("整单回合 3/48")
                && first.contains("team-change m invite")
        );
        assert!(!first.contains("B 成品审查") && !first.contains("过程阶段"));
        v["team"]["headline"] =
            json!("2 人在岗 · 本档 1 分 3 秒 / 20 分钟 · 常规 2 / 6 · 终审 0 / 2");
        v["team"]["next"] = json!("本档再用 1137 秒复看，有证据可提前申请审计");
        let tick = board(&v);
        assert_eq!(
            watch_update(&tick, &first, &v, false),
            text(&v["team"], "next")
        );
        assert_eq!(watch_update(&tick, &first, &v, true), tick);
        v["team"]["stage"] = json!("correction");
        v["team"]["canInvite"] = json!(false);
        v["team"]["audit"] = json!({"outcome":"power","evidence":"调度记录冲突","action":"须裁决"});
        v["team"]["authorityRequired"] = json!(true);
        let stop = board(&v);
        assert_eq!(watch_update(&stop, &tick, &v, false), stop);
        assert!(
            stop.contains("主控冲突")
                && stop.contains("调度记录冲突")
                && stop.contains("--revise")
                && stop.contains("--authority")
        );
        assert!(!View::Watch.waiting(&v));
        v["team"]["stage"] = json!("decision");
        v["team"]["proposalSeats"] = json!("A 施工 · B 专职主控 · C 监察");
        assert!(board(&v).contains("拟定分工（未生效）  A 施工 · B 专职主控 · C 监察"));
        assert!(!View::UntilQuestion.waiting(&v));
        v["phase"] = json!("blocked");
        v["team"]["stage"] = json!("blocked");
        assert!(!board(&v).contains("team-change m retry"));
    }

    #[test]
    fn adaptive_staffing_is_explicit_and_bounded_in_lab_and_copy() -> Result<()> {
        let demo = create(true, &mut args(&["--structure", "adaptive", "--held"]))?;
        assert_eq!(demo["startRoles"], 2);
        assert_eq!(demo["maxRoles"], 4);
        assert_eq!(demo["threeMinutes"], 45);
        assert_eq!(demo["fourthRole"], "controller");
        assert!(demo["held"] == true && demo["review"] == true);
        let alternate = create(
            true,
            &mut args(&[
                "--three-minutes",
                "60",
                "--fourth-role",
                "builder",
                "--structure",
                "adaptive",
                "--start-roles",
                "3",
            ]),
        )?;
        assert_eq!(alternate["threeMinutes"], 60);
        assert_eq!(alternate["fourthRole"], "builder");
        for (start, max) in [
            ("2", "2"),
            ("2", "3"),
            ("2", "4"),
            ("3", "3"),
            ("3", "4"),
            ("4", "4"),
        ] {
            let q = create(
                false,
                &mut args(&[
                    ".",
                    "实施",
                    "--start-roles",
                    start,
                    "--structure",
                    "adaptive",
                    "--external",
                    "--max-roles",
                    max,
                    "--criterion",
                    "检查结果",
                    "--original-request",
                    "原始目标",
                    "--confirm",
                ]),
            )?;
            assert_eq!(q["structure"], "adaptive");
            assert_eq!(q["startRoles"], start.parse::<u64>()?);
            assert_eq!(q["maxRoles"], max.parse::<u64>()?);
            assert_eq!(q["owner"], "external");
            assert_eq!(q["originalRequest"], "原始目标");
            assert_eq!(q.get("threeMinutes").is_some(), start != "4" && max == "4");
            assert_eq!(q.get("fourthRole").is_some(), start != "4" && max == "4");
        }
        for flags in [
            vec!["--start-roles", "2"],
            vec!["--three-minutes", "45"],
            vec!["--structure", "full", "--fourth-role", "controller"],
            vec!["--structure", "adaptive", "--three-minutes", "25"],
            vec!["--structure", "adaptive", "--fourth-role", "lead"],
            vec![
                "--structure",
                "adaptive",
                "--max-roles",
                "3",
                "--fourth-role",
                "builder",
            ],
            vec![
                "--structure",
                "adaptive",
                "--start-roles",
                "4",
                "--three-minutes",
                "60",
            ],
            vec![
                "--structure",
                "adaptive",
                "--three-minutes",
                "45",
                "--three-minutes",
                "60",
            ],
            vec![
                "--structure",
                "adaptive",
                "--fourth-role",
                "controller",
                "--fourth-role",
                "builder",
            ],
            vec!["--structure", "full", "--max-roles", "4"],
            vec!["--structure", "small", "--start-roles", "3"],
            vec!["--structure", "adaptive", "--solo"],
            vec!["--consult", "--structure", "adaptive"],
            vec!["--structure", "adaptive", "--start-roles", "1"],
            vec!["--structure", "adaptive", "--max-roles", "5"],
            vec!["--structure", "adaptive", "--max-roles", "2.5"],
            vec![
                "--structure",
                "adaptive",
                "--start-roles",
                "3",
                "--max-roles",
                "2",
            ],
            vec![
                "--structure",
                "adaptive",
                "--start-roles",
                "3",
                "--start-roles",
                "3",
            ],
            vec![
                "--structure",
                "adaptive",
                "--max-roles",
                "4",
                "--max-roles",
                "3",
            ],
        ] {
            assert!(create(true, &mut args(&flags)).is_err(), "{flags:?}");
        }
        Ok(())
    }

    #[test]
    fn adaptive_board_prioritizes_seats_time_and_handoff_over_historical_counts() {
        let mut v = json!({
            "id":"job","structure":"micro","phase":"working","owner":"external","review":true,
            "controller":{"id":"original"},"lead":{"id":"original"},
            "adaptive":{"initialRoles":2,"maxRoles":4,"roles":2,"stage":"watching",
                "headline":"2 人 · 已启动 1 人 · 累计施工 9 分钟",
                "seats":"A 施工兼主控 · B 预留成品审查","next":"累计 10 分钟补 C"},
            "roleRequirements":[{"role":"review","label":"成品审查","minimum":1,"assigned":2,"started":1}]
        });
        let out = board(&v);
        assert!(out.lines().nth(1).unwrap().contains("累计施工 9 分钟"));
        assert!(out.lines().nth(2).unwrap().contains("B 预留"));
        assert!(out.lines().nth(3).unwrap().contains("10 分钟补 C"));
        assert!(out.contains("含历史对话"));
        assert!(out.contains("实际控制者  反重力"));
        assert_eq!(out.matches("original").count(), 1);
        assert!(!out.contains("D 主控席"));
        v["adaptive"]["headline"] = json!("2 人 · 已启动 1 人 · 累计施工 9 分钟 2 秒");
        let tick = board(&v);
        assert_eq!(
            watch_update(&tick, &out, &v, false),
            text(&v["adaptive"], "headline")
        );
        assert_eq!(watch_update(&tick, &out, &v, true), tick);
        for (level, count) in [("small", 3), ("full", 4)] {
            v["structure"] = json!(level);
            v["adaptive"]["roles"] = json!(count);
            let label = structure_label(&v);
            assert!(label.contains(&format!("{count} 人（起步 2 人，上限 4 人）")));
        }
        v["participants"] = json!([
            {"role":"controller","work":"discarded","current":false,"valid":true},
            {"role":"controller","work":"newcomer","rev":1,"status":"running","current":true,"valid":true}
        ]);
        v["adaptive"]["stage"] = json!("compare");
        v["adaptive"]["headline"] = json!("正式 3 人，计划 4 人 · 三人档累计 45 分钟");
        v["adaptive"]["next"] = json!("已达上限");
        v["adaptive"]["transition"] = json!("D 尚未接手，A 仍负责");
        let handoff = board(&v);
        assert_eq!(watch_update(&handoff, &tick, &v, false), handoff);
        assert!(handoff.contains("待交叉核对") && handoff.contains("D 尚未接手，A 仍负责"));
        assert!(handoff.contains("D 主控席  newcomer"));
        assert!(!handoff.contains("discarded"));
        assert!(!handoff.contains("完整任务，主控派工"));
        v["controller"]["id"] = json!("newcomer");
        v["adaptive"]["stage"] = json!("watching");
        v["adaptive"]["transition"] = json!("D 已接手");
        assert_eq!(board(&v).matches("newcomer").count(), 1);
        v["phase"] = json!("paused");
        assert_eq!(phase(&v), "已暂停");
    }

    #[test]
    fn builder_is_distinct_from_the_controller_and_can_be_held_for_correction() {
        let mut v = json!({"id":"m","structure":"full","phase":"working","epoch":5,
            "lead":{"id":"original"},"controller":{"id":"original"},"builder":{"id":"newcomer"},
            "supervision":{"stage":"contributing"},
            "adaptive":{"initialRoles":2,"maxRoles":4,"formalRoles":3,"roles":4,
                "stage":"audit","joining":"builder","seats":"A 施工兼主控 · D 协作施工"}});
        let out = board(&v);
        assert!(out.contains("待路线审计结论") && out.contains("正式 3 人，计划 4 人"));
        assert!(out.contains("D 协作施工席  newcomer") && !out.contains("D 主控席"));
        assert_eq!(out.matches("original").count(), 1);
        v["phase"] = json!("blocked");
        v["supervision"] = json!({"stage":"blocked","canRetry":true});
        v["adaptive"]["stage"] = json!("correction");
        v["adaptive"]["audit"] =
            json!({"outcome":"insufficient","evidence":"第二入口未验证","action":"补齐证据"});
        let out = board(&v);
        assert!(out.contains("路线审计  证据不足"));
        assert!(
            out.contains("暂不转正") && out.contains("第二入口未验证") && out.contains("补齐证据")
        );
        assert!(out.contains("retry-supervision m --epoch 5 --confirm --text"));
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
        assert!(!small.contains("首读合并"));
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
        v["supervision"]["inspectionSummary"] =
            json!("安排监察 4 轮，首读合并 2 轮，进度变化重查 1 轮");
        v["controller"]["id"] = json!("ctl");
        v["supervision"]["canRetry"] = json!(false);
        let full = board(&v);
        assert!(full.contains("安排监察 4 轮，首读合并 2 轮，进度变化重查 1 轮"));
        assert!(full.contains("Forge 主控  ctl") && full.contains("执行  abc"));
        assert!(!full.contains("retry-supervision"));
        v["supervision"]["canRetry"] = json!(true);
        v["phase"] = json!("working");
        assert!(!board(&v).contains("retry-supervision"));
        v["supervision"]["stage"] = json!("checking");
        v["supervision"]["inspectionProgress"] = json!({"summary":"已读取材料，等待监察结论"});
        let waiting = board(&v);
        assert!(waiting.contains("已读取材料，等待监察结论"));
        assert!(waiting.contains("上次监察意见  缺少联验"));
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
    fn add_member_uses_the_next_authorized_role_without_waiting_for_a_timer() -> Result<()> {
        let mut v = json!({"id":"m","epoch":7,"phase":"working","lead":{"status":"running"},
            "supervision":{"stage":"working"},
            "adaptive":{"canAdd":true,"initialRoles":2,"roles":2,"maxRoles":4,"tierMs":0,"stage":"watching"}});
        let parse = |state: &Value, role: &str| {
            change_with_status(
                "add-member",
                "m",
                &mut args(&["--role", role, "--confirm", "--op", "op-1"]),
                true,
                |mid| {
                    assert_eq!(mid, "m");
                    Ok(state.clone())
                },
            )
        };
        for (start, fourth, expected) in [
            (2, "builder", "inspector"),
            (3, "builder", "builder"),
            (3, "controller", "controller"),
        ] {
            v["adaptive"]["roles"] = json!(start);
            v["adaptive"]["fourthRole"] = json!(fourth);
            let result = parse(&v, expected)?;
            assert_eq!(
                result,
                json!({"cmd":"mission","action":"add-member","id":"m","epoch":7,
                "role":expected,"confirm":true,"op":"op-1"})
            );
            let display = board(&v);
            assert!(display.contains(&format!(
                "add-member m --role {expected} --epoch 7 --confirm"
            )));
            for other in ["inspector", "controller", "builder"] {
                if other != expected {
                    assert!(parse(&v, other).is_err());
                }
            }
        }
        v["adaptive"]["canAdd"] = json!(false);
        assert!(!board(&v).contains("add-member"));
        assert!(parse(&v, "controller").is_err());
        v["adaptive"]["canAdd"] = json!(true);
        v["adaptive"]["maxRoles"] = json!(3);
        assert!(parse(&v, "controller").is_err());
        assert!(
            parse(
                &json!({"id":"m","epoch":7,"structure":"full"}),
                "controller"
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn add_member_requires_confirmation_and_replays_only_the_original_request() -> Result<()> {
        let parse = |fields: &[&str]| {
            change_with_status("add-member", "m", &mut args(fields), true, |_| {
                panic!("显式指定决定版或参数不合法时不应借用新状态")
            })
        };
        let q = parse(&[
            "--confirm",
            "--epoch",
            "3",
            "--role",
            "inspector",
            "--op",
            "retry",
        ])?;
        assert_eq!(
            q,
            json!({"cmd":"mission","action":"add-member","id":"m","role":"inspector",
            "epoch":3,"confirm":true,"op":"retry"})
        );
        for fields in [
            vec!["--confirm"],
            vec!["--role", "inspector"],
            vec!["--role", "lead", "--confirm"],
            vec!["--role", "builder", "--confirm", "--epoch", "0"],
            vec!["--role", "builder", "--role", "controller", "--confirm"],
            vec!["--role", "controller", "--confirm", "--confirm"],
            vec!["--role", "builder", "--confirm", "--op", "a", "--op", "b"],
            vec![
                "--role",
                "builder",
                "--confirm",
                "--epoch",
                "1",
                "--epoch",
                "2",
            ],
            vec!["--role", "builder", "--confirm", "--text", "无关内容"],
        ] {
            assert!(parse(&fields).is_err(), "{fields:?}");
        }
        assert!(
            tool(
                "add-member",
                json!({"role":"builder","confirm":true,"epoch":3,"op":"k"})
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn watch_compacts_tier_clock_ticks_but_keeps_changes_and_json_complete() {
        let mut v = json!({"id":"m","epoch":4,"phase":"working",
            "adaptive":{"roles":3,"stage":"watching","tierMs":1000,
                "headline":"3 人在岗 · 累计施工 12 分 01 秒","seats":"A 施工兼主控 · B 审查预留 · C 监察",
                "next":"3 人档已施工 0 分 01 秒，满 45 分钟仍有新动作请 D 主控先审计","transition":"C 已履职"}});
        let before = board(&v);
        v["adaptive"]["tierMs"] = json!(3000);
        v["adaptive"]["headline"] = json!("3 人在岗 · 累计施工 12 分 03 秒");
        v["adaptive"]["next"] =
            json!("3 人档已施工 0 分 03 秒，满 45 分钟仍有新动作请 D 主控先审计");
        let tick = board(&v);
        assert_eq!(
            watch_update(&tick, &before, &v, false),
            text(&v["adaptive"], "next")
        );
        assert_eq!(watch_update(&tick, &before, &v, true), tick);
        v["adaptive"]["next"] = json!("已到补 D 主控节点，等待新的施工动作");
        let deferred = board(&v);
        assert_eq!(watch_update(&deferred, &tick, &v, false), deferred);
        v["adaptive"]["seats"] = json!("A 施工兼主控 · B 审查预留 · C 监察 · D 入场审计");
        let joined = board(&v);
        assert_eq!(watch_update(&joined, &deferred, &v, false), joined);
    }

    #[test]
    fn retry_supervision_requires_a_pinned_confirmed_local_decision() -> Result<()> {
        let parse = |fields: &[&str]| {
            change_with_status("retry-supervision", "m", &mut args(fields), true, |_| {
                panic!("不应借用其他决定版")
            })
        };
        let q = parse(&["--op", "r", "--epoch", "3", "--confirm"])?;
        let correction = parse(&["--epoch", "3", "--confirm", "--text", "补齐第二入口验证"])?;
        assert_eq!(correction["text"], "补齐第二入口验证");
        let too_long = "证".repeat(2731);
        assert!(parse(&["--epoch", "3", "--confirm", "--text", &too_long]).is_err());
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
            vec!["--epoch", "3", "--confirm", "--text", " "],
            vec![
                "--epoch",
                "3",
                "--confirm",
                "--text",
                "依据",
                "--text",
                "重复",
            ],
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
    fn timing_is_a_scoped_controller_read_and_hints_are_advisory() {
        assert!(offered(&json!({"owner":"external"}), "timing"));
        assert!(!offered(&json!({"owner":"codex","peer":true}), "timing"));
        assert_eq!(
            tool("timing", json!({})).unwrap(),
            json!({"cmd":"mission","action":"timing","id":"one","token":"secret"})
        );
        assert!(tool("timing", json!({"id":"other"})).is_err());
        assert!(tool("timing", json!({"op":"write"})).is_err());
        let output = board(&json!({"id":"one","structure":"full","phase":"working",
            "supervision":{"relatedChecks":{"seq":48},"relatedLines":["src/a.rs:32 → src/b.rs:4"]}}));
        assert!(
            output.contains("候选 #48")
                && output.contains("不改变验收条件")
                && output.contains("src/b.rs:4")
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
    fn question_lab_exercises_the_builder_instead_of_the_reviewer() -> Result<()> {
        let q = create(
            true,
            &mut args(&["--question", "--structure", "small", "--held"]),
        )?;
        assert_eq!(q["mode"], "lab");
        assert_eq!(q["structure"], "small");
        assert_eq!(q["held"], true);
        assert_eq!(q["review"], true);
        assert!(text(&q, "prompt").starts_with("[lab-question]"));
        assert!(create(true, &mut args(&[]))?.get("prompt").is_none());
        for flags in [
            ["--decision", "--question"],
            ["--question", "--decision"],
            ["--question", "--question"],
        ] {
            assert!(create(true, &mut args(&flags)).is_err());
        }
        assert!(
            create(
                false,
                &mut args(&[
                    ".",
                    "目标",
                    "--criterion",
                    "条件",
                    "--confirm",
                    "--question"
                ])
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn an_inspection_decision_does_not_relabel_an_old_question() {
        let s = json!({"id":"m","phase":"blocked","needsAnswer":true,"epoch":6,
            "earlyAnswer":{"state":"applied","request":1,"rev":1,"nextRev":2},
            "help":{"kind":"lead","id":1,"rev":2,"canAnswer":true,
                    "canQueueAnswer":false,"source":"supervision"}});
        let b = board(&s);
        assert!(b.contains("第 1 轮求助 #1") && b.contains("第 2 轮监察待决"));
        assert_eq!(b.matches("求助 #1").count(), 1);
        assert!(b.contains("mission answer m") && !b.contains("queue-answer m"));
    }

    #[test]
    fn watch_until_question_is_opt_in_and_leaves_default_stream_intact() -> Result<()> {
        let wait = View::parse("watch", args(&["--until-question"]).as_slice())?;
        let stream = View::parse("watch", &[])?;
        for action in ["status", "pickup"] {
            assert!(View::parse(action, args(&["--until-question"]).as_slice()).is_err());
            assert!(!View::parse(action, &[])?.waiting(&json!({"phase":"working"})));
        }
        assert!(
            View::parse(
                "watch",
                args(&["--until-question", "--until-question"]).as_slice()
            )
            .is_err()
        );
        assert!(View::parse("watch", args(&["--until-questions"]).as_slice()).is_err());
        let mut s = json!({"id":"m","phase":"working","needsAnswer":true,"epoch":3,
            "help":{"kind":"lead","id":2,"rev":1,"canQueueAnswer":true}});
        assert!(!wait.waiting(&s) && stream.waiting(&s));
        let output = wait.output(&s, true, wait.waiting(&s))?.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&output)?, s);
        assert!(
            wait.output(&s, false, false)?
                .unwrap()
                .contains("queue-answer m")
        );
        for phase in [
            "blocked",
            "waiting_peer",
            "paused",
            "held",
            "ready",
            "delivered",
            "cancelled",
        ] {
            s["phase"] = json!(phase);
            assert!(!wait.waiting(&s) && !stream.waiting(&s));
            assert!(!board(&s).contains("queue-answer m"));
        }
        Ok(())
    }

    #[test]
    fn watch_waits_through_ineligible_or_already_recorded_questions() -> Result<()> {
        let wait = View::UntilQuestion;
        for s in [
            json!({"phase":"working"}),
            json!({"phase":"working","needsAnswer":true,"help":{"kind":"lead"}}),
            json!({"phase":"working","needsAnswer":true,"help":{"kind":"lead","canQueueAnswer":false}}),
            json!({"phase":"working","needsAnswer":true,"help":{"kind":"review","canQueueAnswer":true}}),
            json!({"phase":"working","needsAnswer":true,"help":{"kind":"lead","canQueueAnswer":true,"blocker":{}}}),
            json!({"phase":"working","needsAnswer":true,"help":{"kind":"lead","canQueueAnswer":true},"earlyAnswer":{"state":"queued"}}),
            json!({"phase":"reviewing"}),
            json!({"phase":"verifying"}),
        ] {
            assert!(wait.waiting(&s) && View::Watch.waiting(&s));
            assert!(wait.output(&s, true, wait.waiting(&s))?.is_none());
            assert!(wait.output(&s, false, true)?.is_some());
            assert_eq!(View::Watch.output(&s, true, true)?, Some(s.to_string()));
        }
        Ok(())
    }

    #[test]
    fn queue_answer_requires_a_pinned_question_in_cli_and_owner_tool() -> Result<()> {
        let mut s = json!({"id":"one","phase":"working","epoch":7,"needsAnswer":true,
            "help":{"kind":"lead","id":2,"rev":4,"canAnswer":false,"canQueueAnswer":true}});
        assert!(board(&s).contains("queue-answer one \"决定内容\" --epoch 7 --request 2 --rev 4"));
        let mut local = change(
            "queue-answer",
            "one",
            &mut args(&[
                "沿用旧版",
                "--epoch",
                "7",
                "--request",
                "2",
                "--rev",
                "4",
                "--op",
                "op7",
            ]),
            true,
        )?;
        let input = json!({"text":"沿用旧版","epoch":7,"request":2,"rev":4,"op":"op7"});
        local["token"] = json!("secret");
        assert_eq!(tool("queue_answer", input.clone())?, local);
        assert!(!offered(
            &json!({"owner":"codex","peer":true}),
            "queue_answer"
        ));
        assert!(
            tools(&json!({"owner":"external"}))
                .to_string()
                .contains("forge_mission_queue_answer")
        );
        for key in ["epoch", "request", "rev"] {
            let mut bad = input.clone();
            bad.as_object_mut().unwrap().remove(key);
            assert!(tool("queue_answer", bad.clone()).is_err());
            bad[key] = json!(0);
            assert!(tool("queue_answer", bad).is_err());
        }
        for key in ["token", "seq", "cmd", "id", "name", "checks", "confirm"] {
            let mut bad = input.clone();
            bad[key] = json!(1);
            assert!(tool("queue_answer", bad).is_err());
        }
        for flags in [
            vec!["答复", "--request", "2", "--rev", "4"],
            vec!["答复", "--epoch", "7", "--request", "2"],
            vec![
                "答复",
                "--epoch",
                "7",
                "--request",
                "2",
                "--rev",
                "4",
                "--request",
                "1",
            ],
        ] {
            assert!(
                change_with_status("queue-answer", "one", &mut args(&flags), true, |_| panic!(
                    "不能替操作人选择决定版"
                ))
                .is_err()
            );
        }
        s["help"]["canQueueAnswer"] = json!(false);
        s["earlyAnswer"] = json!({"request":2,"rev":4,"state":"queued"});
        assert!(board(&s).contains("已记录，尚未生效"));
        assert!(!board(&s).contains("queue-answer one"));
        s["earlyAnswer"]["state"] = json!("expired");
        assert!(board(&s).contains("已失效，未发送"));
        s["earlyAnswer"] = json!({"request":2,"rev":4,"state":"applied","nextRev":5});
        s["help"] = Value::Null;
        assert!(board(&s).contains("已生效，原工作第 5 轮"));
        Ok(())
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
