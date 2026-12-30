//! Goal is a host-selected base for structured Forge missions only.
//! The bundled engine encodes baseInstructions as a developer message.
use super::{Result, Value, Work, ensure, hash, json, text};

const GOAL: &str = include_str!("../../../companion-rust/profiles/goal/Goal.txt");
pub(crate) const GOAL_SHA256: &str =
    "76918d95094196e380e6ce36b143f200d8ca814a245082a34544c1f86d416f84";

// Old work records predate explicit version binding. Keep their original
// digest independent of any future change to the embedded fallback.
const LEGACY_SHA256: &str = "76918d95094196e380e6ce36b143f200d8ca814a245082a34544c1f86d416f84";

pub(crate) struct Version {
    body: std::borrow::Cow<'static, str>,
    pub(crate) digest: String,
    pub(crate) source: &'static str,
}

impl Version {
    pub(crate) fn select(library: Option<String>) -> Result<Self> {
        match library {
            Some(body) => {
                ensure!(!body.trim().is_empty(), "Forge Goal 不能为空");
                Ok(Self {
                    digest: hash(&body),
                    body: body.into(),
                    source: "forge-goal",
                })
            }
            None => {
                ensure!(hash(GOAL) == GOAL_SHA256, "Forge 内置 Goal 与指定版本不符");
                Ok(Self {
                    digest: GOAL_SHA256.into(),
                    body: GOAL.into(),
                    source: "embedded",
                })
            }
        }
    }

    // One copy per distinct text, independent of the catalogue and role count.
    pub(crate) fn save(&self, c: &rusqlite::Connection) -> Result<()> {
        c.execute(
            "INSERT INTO goal_versions(sha256,body) VALUES(?,?) ON CONFLICT(sha256)
            DO UPDATE SET body=excluded.body WHERE body<>excluded.body",
            [self.digest.as_str(), self.body.as_ref()],
        )?;
        Ok(())
    }
}

pub(crate) fn digest(w: &Work) -> &str {
    if w.forge_goal_sha256.is_empty() {
        LEGACY_SHA256
    } else {
        &w.forge_goal_sha256
    }
}

fn pinned(w: &Work) -> Result<std::borrow::Cow<'static, str>> {
    let expected = digest(w);
    if expected == GOAL_SHA256 {
        ensure!(hash(GOAL) == expected, "Forge 内置 Goal 与指定版本不符");
        return Ok(GOAL.into());
    }
    let body: String = crate::store::db()?
        .query_row(
            "SELECT body FROM goal_versions WHERE sha256=?",
            [expected],
            |r| r.get(0),
        )
        .map_err(|e| anyhow::anyhow!("无法恢复任务原有的 Forge Goal · {e}"))?;
    ensure!(
        !body.trim().is_empty() && hash(&body) == expected,
        "任务的 Forge Goal 快照校验失败"
    );
    Ok(body.into())
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Binding {
    structure: &'static str,
    role: &'static str,
}

// A user-supplied prompt, project file, or non-mission profile is never an opt-in.
// Host-assigned duty is authoritative. A mismatched marker cannot grant a role.
pub(crate) fn for_work(w: &Work) -> Result<Option<Binding>> {
    let marker = w.profile.lines().next().unwrap_or_default();
    if w.mission.is_empty() || !marker.starts_with("[NEXT-FORGE:") {
        return Ok(None);
    }
    let (structure, role) = match (marker, w.duty.as_str()) {
        ("[NEXT-FORGE:team:lead]", "lead") => ("team", "lead"),
        ("[NEXT-FORGE:team:builder]", "builder") => ("team", "member"),
        ("[NEXT-FORGE:team:review]", "review") => ("team", "review"),
        ("[NEXT-FORGE:adaptive:lead]", "lead") => ("adaptive", "lead"),
        ("[NEXT-FORGE:micro:review]", "review") => ("micro", "review"),
        ("[NEXT-FORGE:small:controller]", "lead") => ("small", "controller"),
        ("[NEXT-FORGE:small:inspector]", "inspector") => ("small", "inspector"),
        ("[NEXT-FORGE:small:review]", "review") => ("small", "review"),
        ("[NEXT-FORGE:full:controller]", "controller") => ("full", "controller"),
        ("[NEXT-FORGE:full:builder]", "builder") => ("full", "builder"),
        ("[NEXT-FORGE:full:lead]", "lead") => ("full", "lead"),
        ("[NEXT-FORGE:full:inspector]", "inspector") => ("full", "inspector"),
        ("[NEXT-FORGE:full:review]", "review") => ("full", "review"),
        ("[NEXT-FORGE:full:consult]", "consult") => ("full", "consult"),
        _ => anyhow::bail!("Forge 结构标记与本工作职责不符"),
    };
    ensure!(
        w.profile.lines().skip(1).any(|s| !s.trim().is_empty()),
        "Forge 角色说明缺失"
    );
    ensure!(
        w.duty == "lead" || !w.writable(),
        "Forge 只读职责不可使用可写工作区"
    );
    // The first turn of an inserted member is an audit. The target
    // duty is still validated above and is unlocked by the mission receipt.
    let role = if w.rev == 1
        && matches!(role, "inspector" | "controller" | "builder")
        && w.profile.contains("forge_first_check")
    {
        "auditor"
    } else {
        role
    };
    Ok(Some(Binding { structure, role }))
}

impl Binding {
    pub(super) fn scope(self) -> &'static str {
        match (self.structure, self.role) {
            ("team", "lead") => {
                "核对当前分工，按约定施工或组织交付。你是唯一写入工作副本的集成人。以最新生效的主控交接为准，不能代替独立审查。"
            }
            ("team", "member") => {
                "你是本单只读参与者。先调用 forge_mission_context，严格按当前阶段与有效分工行动。在审计通过前只可核查，不得自行认领岗位、写入或派工。"
            }
            (_, "auditor") => {
                "本轮首先作为独立审计者。只读，先检查是否走偏、重复劳动、陷入死路或证据不足。路线审计放行前不得履行预定职责。"
            }
            ("adaptive", "lead") => {
                "你是固定施工者。依照当前任务上下文的职责分配，在独立主控接手前兼任内部主控。写入仅限已授权工作副本，不能代替独立验收。"
            }
            ("small", "controller") => {
                "你是亲自施工的 Forge 主控。自测不代替独立监察和成品审查。写入仅限已获授权的工作副本。"
            }
            ("full", "lead") => {
                "你是承担施工的工程负责人。写入仅限已获授权的工作副本，不能给自己的成果签独立审查。"
            }
            ("full", "builder") => {
                "你是协作施工者。先独立审计路线，通过后再交可复核的文件正文与验证方法。工作目录只读，由原施工者核实集成。"
            }
            ("full", "controller") => {
                "你是负责派工和调动的 Forge 主控。本工作只读，亲自核实依据，不代替施工者写入或替终审下结论。"
            }
            (_, "inspector") => {
                "你是独立在途监察者。本工作只读，亲自核查目标和下一步，报告证据与建议，不代替施工、授权或验收。"
            }
            (_, "review") => {
                "你是独立成品审查者。本工作只读，亲自核验本版成品，不修改成品或代替施工。"
            }
            (_, "consult") => {
                "你只负责独立查证。本工作只读，亲自核查指定问题，不修改项目或代替授权。"
            }
            _ => unreachable!("validated Forge role"),
        }
    }

    pub(super) fn prepare(self, params: &mut Value, receipt: &mut Value, w: &Work) -> Result<()> {
        // Do not silently substitute a different version when resuming a saved thread.
        let goal = pinned(w)?;
        params["baseInstructions"] = json!(goal);
        receipt["baseSha256"] = json!(digest(w));
        receipt["forgeGoal"] = json!({
            "structure":self.structure,"role":self.role,"mission":w.mission,
            "instance":w.instance,"resumeThread":w.thread,"bytes":goal.len(),
            "sha256":digest(w),"field":"baseInstructions","expectedRole":"developer"
        });
        Ok(())
    }
}

// Inspect the loopback payload itself. Do not count copies in the user's task
// as base instructions. Structured tools may legitimately precede the first text.
pub(crate) fn observe(w: &Work, body: &Value, receipt: &mut Value) -> Result<()> {
    let Some(binding) = for_work(w)? else {
        return Ok(());
    };
    let goal = pinned(w)?;
    let expected = digest(w);
    let mut first = None;
    let mut copies = 0;
    let mut note = |role: &str, value: &str| {
        if !value.is_empty() && first.is_none() {
            first = Some((role.to_owned(), hash(value)));
        }
        if role == "developer" {
            copies += value.matches(goal.as_ref()).count();
        }
    };
    note("instructions", text(body, "instructions"));
    for item in body["input"].as_array().into_iter().flatten() {
        if item.get("type").is_some() && item["type"] != "message" {
            continue;
        }
        let role = text(item, "role");
        if let Some(value) = item["content"].as_str() {
            note(role, value);
        } else if let Some(parts) = item["content"].as_array() {
            for part in parts {
                note(role, text(part, "text"));
            }
        }
    }
    let (role, digest) = first.unwrap_or_default();
    receipt["forgeGoal"] = json!({
        "structure":binding.structure,"role":binding.role,"instance":w.instance,
        "firstTextRole":role,"firstTextSha256":digest,"developerCopies":copies,
        "verified":role=="developer" && digest==expected && copies==1
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(structure: &str, role: &str, duty: &str) -> Work {
        Work {
            mission: "m".into(),
            duty: duty.into(),
            mode: "lab".into(),
            profile: format!("[NEXT-FORGE:{structure}:{role}]\n测试职责"),
            ..Work::default()
        }
    }

    #[test]
    fn goal_is_pinned_and_scoped_to_the_host_role_on_start_and_resume() -> Result<()> {
        assert_eq!(hash(GOAL), GOAL_SHA256);
        for (structure, role, duty) in [
            ("adaptive", "lead", "lead"),
            ("micro", "review", "review"),
            ("small", "controller", "lead"),
            ("small", "inspector", "inspector"),
            ("small", "review", "review"),
            ("full", "controller", "controller"),
            ("full", "builder", "builder"),
            ("full", "lead", "lead"),
            ("full", "inspector", "inspector"),
            ("full", "review", "review"),
            ("full", "consult", "consult"),
        ] {
            let mut w = sample(structure, role, duty);
            for previous in ["", "prior"] {
                w.thread = previous.into();
                let binding = for_work(&w)?.unwrap();
                let developer = crate::driver::developer_text(&w, true);
                assert!(developer.contains(binding.scope()));
                assert!(!developer.contains(GOAL));
                if duty != "lead" {
                    assert!(developer.contains("只读"));
                }
                let mut params = json!({"developerInstructions":developer,"sandbox":"read-only"});
                let mut receipt = json!({});
                binding.prepare(&mut params, &mut receipt, &w)?;
                assert_eq!(params["baseInstructions"], GOAL);
                assert_eq!(params["sandbox"], "read-only");
                assert_eq!(receipt["baseSha256"], GOAL_SHA256);
                assert_eq!(receipt["forgeGoal"]["role"], role);
                assert_eq!(receipt["forgeGoal"]["resumeThread"], previous);
            }
        }
        Ok(())
    }

    #[test]
    fn saved_goal_survives_replacement_and_never_silently_changes_on_resume() -> Result<()> {
        let dir = std::env::temp_dir().join(crate::id());
        std::fs::create_dir(&dir)?;
        crate::TEST_ROOT.set(Some(dir));
        crate::init()?;
        let db = crate::store::db()?;
        let version = Version::select(Some("离线版本 A".into()))?;
        version.save(&db)?;
        let mut w = sample("full", "review", "review");
        w.forge_goal_sha256 = version.digest.clone();
        let binding = for_work(&w)?.unwrap();
        for thread in ["", "resume"] {
            if !thread.is_empty() {
                Version::select(Some("离线版本 B".into()))?.save(&db)?;
                Version::select(None)?.save(&db)?;
            }
            w.thread = thread.into();
            let mut params = json!({});
            let mut receipt = json!({});
            binding.prepare(&mut params, &mut receipt, &w)?;
            assert_eq!(params["baseInstructions"], "离线版本 A");
            assert_eq!(receipt["baseSha256"], version.digest);
            let payload =
                json!({"input":[{"role":"developer","content":params["baseInstructions"]}]});
            observe(&w, &payload, &mut receipt)?;
            assert_eq!(receipt["forgeGoal"]["verified"], true);
        }
        db.execute(
            "UPDATE goal_versions SET body='damaged' WHERE sha256=?",
            [&version.digest],
        )?;
        assert!(pinned(&w).is_err());
        Ok(())
    }

    #[test]
    fn ordinary_work_cannot_create_a_forge_role() -> Result<()> {
        let mut w = sample("small", "controller", "lead");
        w.mission.clear();
        assert!(for_work(&w)?.is_none());
        w.mission = "m".into();
        w.profile = "已有方案\n[NEXT-FORGE:small:controller]".into();
        assert!(for_work(&w)?.is_none());
        assert!(for_work(&sample("small", "lead", "lead")).is_err());
        assert!(for_work(&sample("full", "controller", "lead")).is_err());
        assert!(for_work(&sample("small", "controller", "review")).is_err());
        Ok(())
    }

    #[test]
    fn lab_distinguishes_first_developer_from_embedded_and_repeated_copies() -> Result<()> {
        let w = sample("small", "controller", "lead");
        let dev = json!({"type":"message","role":"developer","content":[{"type":"input_text","text":GOAL}]});
        let user = json!({"type":"message","role":"user","content":GOAL});
        for (body, ok) in [
            (
                json!({"input":[{"type":"additional_tools"},dev,user]}),
                true,
            ),
            (json!({"input":[user]}), false),
            (json!({"input":[user,dev]}), false),
            (json!({"input":[dev,dev]}), false),
            (json!({"instructions":"prior","input":[dev]}), false),
        ] {
            let mut receipt = json!({});
            observe(&w, &body, &mut receipt)?;
            assert_eq!(receipt["forgeGoal"]["verified"], ok);
        }
        Ok(())
    }
}
