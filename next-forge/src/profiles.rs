//! Compile PromptHelper at startup and explicit refresh. Selection only copies
//! the chosen layers. The host owns execution policy and mission identities.
use crate::{PathBuf, Result, Value, ensure, env, fs, hash, json, text};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt};

mod cache;
pub use cache::{preload, refresh};

// Use the existing layer assembler, not a second scheme for interpreting
// native / replace and PromptHelper's optional writing blocks.
#[allow(dead_code)]
#[path = "../../companion-rust/crates/runtime/src/prompts.rs"]
mod layers;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub digest: String,
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(flatten)]
    pub entry: Entry,
    pub base: Option<String>,
    pub replace_developer: bool,
}

fn source() -> Result<PathBuf> {
    if let Some(root) = env::var_os("PROMPT_HELPER_DATA_ROOT").filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(root);
        ensure!(dir.is_absolute(), "PROMPT_HELPER_DATA_ROOT 必须是绝对目录");
        return Ok(dir.join("profiles.json"));
    }
    // Resolve against the installation, never the open project or cwd.
    let exe = env::current_exe()?;
    for parent in exe.ancestors().skip(1) {
        if parent.ends_with("outputs") || parent.join("next-forge/Cargo.toml").is_file() {
            let out = if parent.ends_with("outputs") {
                parent.to_owned()
            } else {
                parent.join("outputs")
            };
            return Ok(out.join("PromptHelper-无控制台版/data/profiles.json"));
        }
    }
    anyhow::bail!("未找到 PromptHelper 方案库，可用 PROMPT_HELPER_DATA_ROOT 指定其 data 目录")
}

// Only this explicit ID can provide the base for structured missions.
// It is never included among the ordinary user-selectable profiles.
const GOAL_ID: &str = "forge-goal";

#[derive(Serialize, Deserialize)]
struct Prepared {
    snapshot: Snapshot,
    developer: String,
}

#[derive(Default)]
struct Catalog {
    entries: Vec<Entry>,
    items: HashMap<String, Prepared>,
}

impl Catalog {
    fn from_rows(rows: Vec<Prepared>) -> Self {
        let mut catalog = Self::default();
        for row in rows {
            let entry = &row.snapshot.entry;
            if entry.id != GOAL_ID {
                catalog.entries.push(entry.clone());
            }
            catalog.items.insert(entry.id.clone(), row);
        }
        catalog
    }
}

fn compile(content: &str) -> Result<Vec<Prepared>> {
    let data: Value = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .context("PromptHelper 方案库格式无效")?;
    let rows = data["profiles"]
        .as_array()
        .context("PromptHelper 缺少 profiles 列表")?;
    let mut ids = std::collections::HashSet::new();
    rows.iter()
        .map(|p| {
            let id = text(p, "id").trim();
            let name = text(p, "name").trim();
            ensure!(
                !id.is_empty() && !name.is_empty() && ids.insert(id),
                "方案编号重复或名称缺失 · {id}"
            );
            let entry = Entry {
                id: id.into(),
                name: name.into(),
                digest: hash(p.to_string()),
            };
            prepare(p, entry).with_context(|| format!("方案无效 · {name} ({id})"))
        })
        .collect()
}

fn prepare(p: &Value, entry: Entry) -> Result<Prepared> {
    let layer = |k: &str| -> Result<Option<&str>> {
        match text(&p[k], "mode") {
            "native" => Ok(None),
            "replace" => Ok(Some(p[k]["text"].as_str().context("替换指令缺少正文")?)),
            _ => anyhow::bail!("不支持的方案层模式 · {k}"),
        }
    };
    let spec = json!({"base":layer("base")?, "developer":layer("developer")?,
        "writing":p.get("writing").cloned().unwrap_or(json!("native")),
        "nontechnical":p.get("nontechnical").cloned().unwrap_or(json!("native"))});
    let values = layers::assemble(&format!("@companion/v1\n{spec}")).map_err(anyhow::Error::msg)?;
    let base = values["baseInstructions"].as_str().map(str::to_owned);
    let developer = values["developerInstructions"].as_str();
    let snapshot = Snapshot {
        entry,
        base,
        replace_developer: developer.is_some(),
    };
    ensure!(developer.is_none_or(|s| s.len() <= 128 * 1024), "方案过长");
    if snapshot.entry.id == GOAL_ID {
        ensure!(
            snapshot.base.as_ref().is_some_and(|s| !s.trim().is_empty()) && developer.is_none(),
            "forge-goal 须用非空的 base.replace，保留原有角色层"
        );
    }
    Ok(Prepared {
        snapshot,
        developer: developer.unwrap_or_default().to_owned(),
    })
}

pub fn list() -> Result<Vec<Entry>> {
    Ok(cache::current(&crate::store::db()?)?.entries.clone())
}

pub(crate) fn resolve(c: &rusqlite::Connection, q: &Value) -> Result<(String, Snapshot)> {
    let id = q["profileId"].as_str().context("方案编号应为字符串")?;
    ensure!(id != GOAL_ID, "此方案仅用于 Forge 受管任务");
    ensure!(
        text(q, "profile").trim().is_empty(),
        "方案库与手填指令不可同时使用"
    );
    let catalog = cache::current(c)?;
    let row = catalog
        .items
        .get(id)
        .with_context(|| format!("提示词库中没有方案 {id}，请刷新后重选"))?;
    ensure!(
        q.get("profileDigest")
            .is_none_or(|d| d == &row.snapshot.entry.digest),
        "所选方案已更新，请刷新后重选"
    );
    Ok((row.developer.clone(), row.snapshot.clone()))
}

pub(crate) fn mission_goal(c: &rusqlite::Connection) -> Option<String> {
    cache::current(c)
        .ok()?
        .items
        .get(GOAL_ID)?
        .snapshot
        .base
        .clone()
}
