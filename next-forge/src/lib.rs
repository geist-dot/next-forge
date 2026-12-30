mod archives;
mod assurance;
mod calls;
mod clearance;
mod delivery_stream;
mod dispatch;
mod driver;
pub mod engine;
#[cfg(test)]
mod faults;
mod guard;
mod lab;
mod mission;
pub use mission::team_opening;
mod monitor;
mod observation;
mod pressure;
pub mod profiles;
mod report;
mod scope;
pub mod store;
mod timing;
mod watch;
pub mod workspace;
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::{
    env, fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
pub fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
pub fn hex(b: impl AsRef<[u8]>) -> String {
    b.as_ref().iter().map(|x| format!("{x:02x}")).collect()
}
pub fn hash(b: impl AsRef<[u8]>) -> String {
    hex(Sha256::digest(b))
}
// Managed, in-process mission tests use separate stores even when run in
// parallel. Never change the process environment or launch a host for them.
#[cfg(test)]
thread_local! {
    static TEST_ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}
pub fn root() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_ROOT.with_borrow(Clone::clone) {
        return path;
    }
    env::var_os("NEXT_FORGE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // Keep independently installed previews away from older engine locks.
            let exe = env::current_exe().ok();
            let marked = |name: &str| {
                exe.as_ref()
                    .is_some_and(|p| p.with_file_name(name).is_file())
            };
            let name = if marked("forge-light-preview.flag") {
                "NextForge-Light-preview7"
            } else if marked("forge-structure-preview.flag") {
                "NextForge-Structure-20261227"
            } else {
                "NextForge-0.9-preview"
            };
            PathBuf::from(env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join(name)
        })
}
pub fn codex() -> Result<PathBuf> {
    let mut paths = vec![];
    if let Some(s) = env::var_os("NEXT_FORGE_CODEX") {
        paths.push(PathBuf::from(s));
    } else {
        if let Ok(exe) = env::current_exe() {
            paths.push(exe.with_file_name("engine").join("bin/codex.exe"));
        }
        if let Some(dir) = env::var_os("APPDATA") {
            paths.push(PathBuf::from(dir).join("npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe"));
        }
        if let Some(p) = env::var_os("PATH") {
            paths.extend(env::split_paths(&p).map(|p| p.join("codex.exe")));
        }
    }
    paths
        .into_iter()
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| anyhow::anyhow!("没有找到 codex.exe，可指定 NEXT_FORGE_CODEX"))
}
pub fn local_home() -> PathBuf {
    env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("USERPROFILE").unwrap()).join(".codex"))
}
pub fn init() -> Result<()> {
    ensure!(root().is_absolute(), "NEXT_FORGE_HOME 必须是绝对路径");
    fs::create_dir_all(root())?;
    store::init()
}
pub fn clean(s: &str) -> String {
    static MASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:sk-[a-z0-9_-]{12,}|bearer\s+[a-z0-9._-]+|(?:authorization|api[_-]?key|access[_-]?token|password)["']?\s*[:=]\s*["']?[^\s"',}]+)"#).unwrap()
    });
    MASK.replace_all(s, "[已隐藏]").into_owned()
}
pub fn clip(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_owned()
    } else {
        format!(
            "{}… [截断，共 {} 字节]",
            &s[..s.floor_char_boundary(n)],
            s.len()
        )
    }
}
pub fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub fn call(req: &Value) -> Result<Value> {
    let cmd = text(req, "cmd");
    ensure!(
        cmd == "new" || (req.get("profileId").is_none() && req.get("profileDigest").is_none()),
        "只可在新建普通工作时选择提示词库方案"
    );
    match cmd {
        "profiles" => match req.get("refresh") {
            None | Some(Value::Bool(false)) => Ok(json!(profiles::list()?)),
            Some(Value::Bool(true)) => Ok(json!(profiles::refresh()?)),
            _ => anyhow::bail!("refresh 应为布尔值"),
        },
        "mission_new" | "mission" => mission::call(req),
        "info" => Ok(
            json!({"home":root(),"codex":codex().ok(),"version":env!("CARGO_PKG_VERSION"),"local":local_home()}),
        ),
        "health" => Ok(pressure::latest()),
        "calls" => calls::query(req),
        "release_check" => assurance::inspect(text(req, "id"), req["rev"].as_u64().unwrap_or(0)),
        "archive_verify" | "archive_read" => archives::query(req),
        "deploy" | "deploy_preview" => workspace::deploy::run(req),
        "reconcile" => monitor::reconcile(text(req, "id"), req["rev"].as_u64().unwrap_or(0), false),
        "release_review" | "deployments" | "pending" | "inspect_change" | "compare" | "verify"
        | "board" | "briefing" | "control" | "controls" | "acceptance" | "state" | "events"
        | "pulse" | "observation" | "get" | "notes" | "receipt" | "changes" | "evidence" => {
            store::query(req)
        }
        "approve_release" | "withdraw_release" | "combine" | "schedule" | "new" | "follow"
        | "resume" | "pause" | "cancel" | "steer" | "grant" | "note" | "decide" | "accept"
        | "resolve" => {
            let answer = store::apply(req)?;
            if matches!(
                cmd,
                "approve_release" | "combine" | "schedule" | "new" | "follow" | "resume" | "accept"
            ) {
                engine::ensure_running()?;
            }
            Ok(answer)
        }
        _ => anyhow::bail!("未知操作 {cmd}"),
    }
}
