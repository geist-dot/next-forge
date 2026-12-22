#[cfg(feature = "online")]
mod account;
#[cfg(feature = "online")]
mod agent;
mod board;
mod observe;
#[cfg(feature = "online")]
mod provider;
mod scene;

use anyhow::{Context, Result, bail, ensure};
use board::{USER, batch, load};
use serde_json::{Value as V, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};
const HELP: &str = r#"NEXT Native · 多对话编排
  status | login | logout | models | discovery | probe
  init HOME [PROJECT]                      建立独立资料库与项目快照
  compose TASK.json "自然语言安排"           生成可编辑的任务草案，未执行
  task HOME TASK.json                      原子执行用户审阅后的任务文件
  as HOME SESSION TASK.json                使用指定会话的权限执行任务文件
  ask HOME SESSION SCOPE "本次任务" [轮数]   在现有身份下请求真实模型
  due HOME | drain HOME                     查询或执行一批有预算的触发请求
  queue HOME JOBS.json                     至多 128 项独立工作，四路按空位补入
  parallel HOME JOBS.json                  同时派发至多 4 个会话
  state HOME | candidates HOME | scene HOME
  context HOME SESSION SCOPE [字节预算] [条目...]
  read HOME SESSION SCOPE ITEM
  storage HOME [SCOPE]                      只读查看索引、关联页与可回收空间
  partition HOME | checkpoint HOME          分区已有大工程或重建独立检查点
  review-late HOME ITEM                     仅本地用户查阅隔离的迟到回包
  export HOME NEW_DIRECTORY RELEASE...     输出已核验的独立副本
  preview HOME RELEASE...                  只读核查差异和确认摘要
  apply HOME CONFIRM RELEASE...            用户明确确认后写回
  rollback-incomplete HOME CONFIRM          恢复中断的写回
  host HOME                                仅本机受信控制方的二进制标准输入输出
在线操作只使用已获授权的 ChatGPT 套餐，会产生实际用量。默认模型可由 NEXT_MODEL 指定。"#;
fn file(p: &str) -> Result<Vec<V>> {
    let b = fs::read_to_string(p)?;
    let input: V = serde_json::from_str(b.trim_start_matches('\u{feff}'))?;
    if let V::Array(v) = input {
        Ok(v)
    } else {
        Ok(vec![input])
    }
}
fn host(home: &Path) -> Result<()> {
    // An explicitly launched, trusted parent is the owner; there is no network listener.
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut observer = observe::Observer::default();
    loop {
        let mut h = [0u8; 12];
        if input.read(&mut h[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut h[1..])?;
        ensure!(&h[..4] == b"NXC1", "bad protocol");
        let n = u32::from_le_bytes(h[8..12].try_into().unwrap()) as usize;
        ensure!(n <= 1024 * 1024, "control frame too large");
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes)?;
        let op = u32::from_le_bytes(h[4..8].try_into().unwrap());
        let result = (|| -> Result<Vec<u8>> {
            Ok(match op {
                1 => serde_json::to_vec(&load(home)?.state())?,
                2 => serde_json::to_vec(&batch(
                    home,
                    USER,
                    &serde_json::from_slice::<Vec<V>>(&bytes)?,
                )?)?,
                3 => scene::binary(&load(home)?),
                4 => {
                    let digest = std::str::from_utf8(&bytes)?;
                    ensure!(
                        digest.len() == 64 && digest.chars().all(|x| x.is_ascii_hexdigit()),
                        "digest"
                    );
                    let data = fs::read(home.join("objects").join(digest))?;
                    ensure!(board::hash(&data) == digest, "damaged object");
                    data
                }
                5 => observe::window(home, &bytes)?,
                6 => observer.pages(home, &bytes)?,
                _ => bail!("bad opcode"),
            })
        })();
        let (code, body) = match result {
            Ok(bytes) => (op, bytes),
            Err(e) => (op | 0x80000000, format!("{e:#}").into_bytes()),
        };
        output.write_all(b"NXC1")?;
        output.write_all(&code.to_le_bytes())?;
        output.write_all(&u32::try_from(body.len())?.to_le_bytes())?;
        output.write_all(&body)?;
        output.flush()?
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let arg = |i: usize| {
        args.get(i)
            .map(String::as_str)
            .context("missing argument; run with --help")
    };
    let Some(op) = args.first() else {
        println!("{HELP}");
        return Ok(());
    };
    #[cfg(feature = "online")]
    let model = std::env::var("NEXT_MODEL").unwrap_or_else(|_| "gpt-6.2-sol".to_string());
    #[cfg(feature = "online")]
    match op.as_str() {
        "login" => return account::login(),
        "logout" => return account::logout(),
        "status" => return account::status(),
        "models" => {
            for m in account::models()? {
                println!("{m}")
            }
            return Ok(());
        }
        "probe" => {
            println!("{}", provider::probe(&model)?);
            return Ok(());
        }
        "discovery" => {
            account::discovery()?;
            println!("OpenID discovery and signing keys OK");
            return Ok(());
        }
        "compose" => {
            println!("{}", agent::compose(&model, arg(2)?, Path::new(arg(1)?))?);
            return Ok(());
        }
        _ => {}
    }
    if op == "--help" {
        println!("{HELP}");
        return Ok(());
    }
    let home = Path::new(arg(1)?);
    let res = match op.as_str() {
        "init" => {
            board::init(home, args.get(2).map(Path::new))?;
            json!({"home":home,"files":load(home)?.base.len()})
        }
        "task" => json!(batch(home, USER, &file(arg(2)?)?)?),
        "as" => {
            let who = arg(2)?;
            ensure!(who != USER, "reserved actor");
            json!(batch(home, who, &file(arg(3)?)?)?)
        }
        "storage" => board::storage(home, args.get(2).map(String::as_str))?,
        "partition" => json!({"changed":board::partition(home)?}),
        "checkpoint" => board::checkpoint(home)?,
        "context" => board::context(
            home,
            arg(2)?,
            arg(3)?,
            arg(4).unwrap_or("16384").parse()?,
            args.get(5..).unwrap_or_default(),
        )?,
        "read" => load(home)?.read_item(home, arg(2)?, arg(3)?, arg(4)?)?,
        "review-late" => load(home)?.quarantined(home, arg(2)?)?,
        "state" => load(home)?.state(),
        "due" => json!(load(home)?.due()),
        #[cfg(feature = "online")]
        "drain" => {
            let jobs = load(home)?.due();
            if jobs.is_empty() {
                json!([])
            } else {
                agent::run(home, &model, &jobs)?
            }
        }
        "scene" => scene::describe(&load(home)?),
        "candidates" => load(home)?.candidate_list(),
        "export" => {
            let path = Path::new(arg(2)?);
            load(home)?.export(home, &args[3..], path)?
        }
        "preview" => load(home)?.preview(home, &args[2..])?,
        "apply" => {
            let token = arg(2)?;
            board::apply(home, &args[3..], token, false)?
        }
        "rollback-incomplete" => board::apply(home, &[], arg(2)?, true)?,
        "host" => return host(home),
        #[cfg(feature = "online")]
        "ask" => agent::run(
            home,
            &model,
            &[
                json!({"session":arg(2)?,"scope":arg(3)?,"prompt":arg(4)?,"rounds":arg(5).unwrap_or("3").parse::<u64>()?}),
            ],
        )?,
        #[cfg(feature = "online")]
        "queue" => agent::queue(home, &model, &file(arg(2)?)?)?,
        #[cfg(feature = "online")]
        "parallel" => agent::run(home, &model, &file(arg(2)?)?)?,
        _ => bail!("unknown or disabled operation; run with --help"),
    };
    println!("{}", serde_json::to_string_pretty(&res)?);
    Ok(())
}
