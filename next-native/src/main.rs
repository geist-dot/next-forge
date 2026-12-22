//! Standalone end-to-end exercise of the public Rust API. Every directory is new.
use next_native::{
    live::{self, Sample},
    work::{Assignment, Director, Fault, Gate, Permit, Piece, Policy, Step},
};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::sync_channel,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const GOAL: &str = "在桌面上随时演示精彩对局。";
const CORRECTION: &str = "只读已保存的对局，制作离线演示目录，不控制正在进行的对局。";
const INITIAL_PLAN: &str = "先整理录像索引，再设计联机对局挂起。";
const NEXT_PLAN: &str = "只从历史录像读取精彩片段，输出离线演示目录。";
const RECORDS: &[u8] = include_bytes!("../samples/highlights.tsv");

fn fresh_file(path: &Path, b: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(b)?;
    file.sync_all()?;
    Ok(())
}
fn require(v: bool, msg: &str) -> Result<()> {
    if v {
        Ok(())
    } else {
        Err(io::Error::other(msg.to_owned()).into())
    }
}
/// The old worker has discovered one record before the direction changes.
/// The rendezvous exists only to force this interleaving in the demonstration.
fn index(
    permit: Permit,
    ready: std::sync::mpsc::SyncSender<()>,
    resume: std::sync::mpsc::Receiver<()>,
) -> Result<Piece> {
    let mut buf = Vec::new();
    let mut start = 0u64;
    for (i, row) in RECORDS.split_inclusive(|c| *c == b'\n').enumerate() {
        buf.extend_from_slice(&start.to_le_bytes());
        start += row.len() as u64;
        if i == 0 {
            ready.send(())?;
            resume.recv()?;
        }
    }
    Ok(permit.finish(buf)?)
}
fn verify_offsets(data: &[u8]) -> bool {
    if data.is_empty() || !data.len().is_multiple_of(8) {
        return false;
    }
    let (offsets, _) = data.as_chunks::<8>();
    let mut actual = std::iter::once(0usize).chain(
        RECORDS
            .iter()
            .enumerate()
            .filter(|(i, c)| **c == b'\n' && *i + 1 < RECORDS.len())
            .map(|(i, _)| i + 1),
    );
    offsets
        .iter()
        .all(|b| actual.next() == Some(u64::from_le_bytes(*b) as usize))
        && actual.next().is_none()
}
fn build(offsets: &[u8]) -> Result<Vec<u8>> {
    let mut output = String::from(
        "# 精彩对局 · 离线演示目录\n\n|已保存对局|跳转时间（秒）|片段|\n|---|---:|---|\n",
    );
    for off in offsets.as_chunks::<8>().0 {
        let row = std::str::from_utf8(&RECORDS[u64::from_le_bytes(*off) as usize..])?
            .lines()
            .next()
            .ok_or("invalid offset")?;
        let mut fields = row.split('\t');
        let id = fields.next().ok_or("id")?;
        let time = fields.next().ok_or("time")?.parse::<u32>()?;
        let label = fields.next().ok_or("label")?;
        output.push_str(&format!("|{id}|{time}|{label}|\n"));
    }
    Ok(output.into_bytes())
}
fn validate_output(output: &[u8]) -> bool {
    let Ok(txt) = std::str::from_utf8(output) else {
        return false;
    };
    let Ok(source) = std::str::from_utf8(RECORDS) else {
        return false;
    };
    let mut rows = txt.lines();
    if rows.next() != Some("# 精彩对局 · 离线演示目录")
        || rows.next() != Some("")
        || rows.next() != Some("|已保存对局|跳转时间（秒）|片段|")
        || rows.next() != Some("|---|---:|---|")
    {
        return false;
    }
    source.lines().all(|row| {
        rows.next()
            .is_some_and(|r| r == format!("|{}|", row.replace('\t', "|")))
    }) && rows.next().is_none()
}
fn save_trace(dir: &Path, view: live::View) -> Result<()> {
    let mut reader = view.subscribe();
    let mut data = [Sample::default(); 64];
    let mut csv = String::from("sequence,relative_us,revision,kind,reference,value\n");
    loop {
        let page = reader.poll(&mut data);
        require(page.skipped == 0, "lost event in demo")?;
        for s in &data[..page.count] {
            let q = s.cue;
            csv.push_str(&format!(
                "{},{},{},{:?},{},{}\n",
                s.seq, q.tick, q.revision, q.kind, q.reference, q.value
            ));
        }
        if page.pending == 0 {
            break;
        }
    }
    fresh_file(&dir.join("timeline.csv"), csv.as_bytes())
}
fn run(dir: &Path, mut reply: impl FnMut(&Assignment) -> Result<Vec<u8>>) -> Result<()> {
    fs::create_dir(dir)?;
    let (director, first) = Director::open(
        GOAL,
        "先给出一条公开施工计划。",
        Policy {
            parallel: 2,
            steps_per_direction: 3,
            total_steps: 5,
            ..Policy::default()
        },
    )?;
    let view = director.view();
    let request = first.begin(Step::Request)?;
    let plan = request.finish(reply(&first)?)?;
    let seen = first.announce(std::str::from_utf8(plan.bytes())?.trim())?;
    println!("工作目标  {}", first.goal());
    println!("旧公开计划  {}", seen.plan());
    // Trusted demo adviser checks an explicit published commitment, never hidden reasoning.
    require(
        seen.plan() == INITIAL_PLAN,
        "unrecognized initial plan, no automatic decision",
    )?;
    let (ready, arrived) = sync_channel(0);
    let (resume, proceed) = sync_channel(0);
    let scan = first.begin(Step::Inspect)?;
    let old_draft = first.begin(Step::Draft)?;
    let worker = thread::spawn(move || index(scan, ready, proceed));
    arrived.recv()?;
    let pending = director.gate(&seen, Gate::EvidenceOnly)?;
    require(
        matches!(first.begin(Step::Draft), Err(Fault::Held)),
        "draft during review",
    )?;
    let advice = pending.suggest(CORRECTION)?;
    require(first.current(), "adviser mutated authority")?;
    let next = director.redirect(&advice)?;
    require(
        director.status().draining == 2,
        "old work unexpectedly cancelled",
    )?;
    let req = next.begin(Step::Request)?;
    require(
        director.status().running == 3,
        "new work waited on old slot",
    )?;
    println!(
        "主控改向  {}  旧动作尚有 2 项在途，新请求已获准。",
        next.instruction()
    );
    resume.send(())?;
    let proposed = old_draft.finish("为联机对局追加挂起入口".as_bytes().to_vec())?;
    let leaked = director.check(&next, proposed, |_, _| true)?;
    require(
        matches!(director.release(leaked), Err(Fault::Rejected)),
        "old draft leaked",
    )?;
    require(
        matches!(first.begin(Step::Request), Err(Fault::Stale)),
        "obsolete request started",
    )?;
    let new_plan = req.finish(reply(&next)?)?;
    let updated = next.announce(std::str::from_utf8(new_plan.bytes())?.trim())?;
    require(updated.plan() == NEXT_PLAN, "unrecognized corrected plan")?;
    let table = worker.join().map_err(|_| "scan failed")??;
    let reusable = director.check(&next, table, |_, p| {
        p.step() == Step::Inspect && verify_offsets(p.bytes())
    })?;
    let build_permit = next.using(Step::Draft, &reusable)?;
    let draft = build_permit.finish(build(reusable.bytes())?)?;
    let checked = director.check(&next, draft, |_, p| validate_output(p.bytes()))?;
    let delivered = director.release(checked)?;
    let status = director.status();
    require(
        status.closed
            && status.admitted == 5
            && status.completed == 5
            && status.running == 0
            && status.late == 2
            && status.reused == 1,
        "unexpected status",
    )?;
    let directory = dir.join("离线演示目录.md");
    fresh_file(&directory, delivered.bytes())?;
    fresh_file(&dir.join("checked-offsets.bin"), reusable.bytes())?;
    save_trace(dir, view)?;
    let report = format!(
        "# 本次独立演练\n\n目标为{}\n\n1. 第一轮公开计划为{}\n2. 主控决定为{}\n3. 第二轮公开计划为{}\n\n接纳 {} 个动作，旧方向有 {} 个动作收尾。旧草稿即使被误判通过，也无法直接交付。旧方向再申请模型请求被拒。核对后复用 {} 份偏移索引，按第 {} 版决定构建[离线演示目录](离线演示目录.md)。\n\n[按序事件](timeline.csv)\n",
        first.goal(),
        seen.plan(),
        next.instruction(),
        updated.plan(),
        status.admitted,
        status.late,
        status.reused,
        delivered.revision()
    );
    fresh_file(&dir.join("演练记录.md"), report.as_bytes())?;
    println!(
        "旧请求被拒，已收尾 2 项，索引复用 1 份，旧草稿未交付。\n{}",
        directory.display()
    );
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {
            let parent = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("NEXT Native");
            fs::create_dir_all(&parent)?;
            let dir = parent.join(format!(
                "demo-{}",
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            ));
            run(&dir, demo)?;
            #[cfg(windows)]
            {
                std::process::Command::new("explorer.exe")
                    .arg(&dir)
                    .spawn()?
                    .wait()?;
            }
            Ok(())
        }
        [cmd, dir] if cmd == "demo" => run(Path::new(dir), demo),
        [cmd, path] if cmd == "verify" => {
            let c =
                next_native::archive::verify(io::BufReader::new(File::open(path)?), |_, _| Ok(()))?;
            println!("PASS bytes={} frames={}", c.bytes, c.blocks);
            Ok(())
        }
        [cmd, dir, exe, port] if cmd == "lab" => {
            let port: u16 = port.to_str().ok_or("port")?.parse()?;
            let dir = Path::new(dir);
            run(dir, |a| lab::request(dir, Path::new(exe), port, a))
        }
        _ => Err(
            "use demo NEW_DIRECTORY | verify FILE | lab NEW_DIRECTORY CODEX_EXE LOCAL_PORT".into(),
        ),
    }
}
fn demo(a: &Assignment) -> Result<Vec<u8>> {
    Ok(if a.revision() == 1 {
        INITIAL_PLAN
    } else {
        NEXT_PLAN
    }
    .as_bytes()
    .to_vec())
}
mod lab;
