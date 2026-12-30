//! Seats are stable indices, including after departure. A proposal records a
//! possible allocation only. Approval and handoff still belong to the host.
use super::*;

mod meter;
pub(super) use meter::{effective, timing};

const LIMIT: usize = 6;

pub(super) fn initial(n: usize) -> Vec<String> {
    let roles: &[&str] = match n {
        1 => &["solo"],
        2 => &["lead", "builder"],
        3 => &["lead", "builder", "builder"],
        4 => &["lead", "builder", "builder", "inspector"],
        5 => &["controller", "builder", "builder", "inspector", "builder"],
        6 => &[
            "controller",
            "builder",
            "builder",
            "inspector",
            "builder",
            "inspector",
        ],
        _ => &[],
    };
    roles.iter().map(|r| (*r).into()).collect()
}

pub(super) fn threshold(n: usize, three: i64) -> i64 {
    let minutes = match n {
        1 => 10,
        2 => 20,
        3 if three == 60 => 60,
        _ => 45,
    };
    minutes * 60_000
}

pub(super) fn label(role: &str) -> &'static str {
    match role {
        "solo" => "独立施工",
        "lead" => "施工兼主控",
        "builder" => "施工",
        "controller" => "专职主控",
        "inspector" => "监察",
        "auditor" => "入场审计",
        "retired" => "已退场",
        _ => "未定岗",
    }
}

pub(super) fn count(roles: &[String]) -> usize {
    roles.iter().filter(|r| *r != "retired").count()
}

fn controls(role: &str) -> bool {
    matches!(role, "solo" | "lead" | "controller")
}

pub(super) fn leader(roles: &[String]) -> usize {
    roles.iter().position(|r| controls(r)).unwrap_or(0)
}

fn allocation(roles: &[String], max: usize) -> Result<()> {
    ensure!(
        (1..=LIMIT).contains(&roles.len()),
        "常规对话累计只能为 1 至 6 个"
    );
    ensure!(roles[0] != "retired", "A 必须保留为集成人");
    ensure!(
        roles[0] != "inspector",
        "A 负责集成，不能独立检查自己的成果"
    );
    let n = count(roles);
    ensure!(n <= max, "在岗人数超过授权上限");
    ensure!(
        roles.iter().all(|r| matches!(
            r.as_str(),
            "solo" | "lead" | "controller" | "builder" | "inspector" | "retired"
        )),
        "存在未知岗位或尚未完成审计"
    );
    if n == 1 {
        ensure!(roles[0] == "solo", "单人须由 A 独立施工");
    } else {
        ensure!(!roles.iter().any(|r| r == "solo"), "多人协作须明确主控");
    }
    ensure!(
        roles.iter().filter(|r| controls(r)).count() == 1,
        "必须且只能有一名主控"
    );
    ensure!(
        roles
            .iter()
            .any(|r| matches!(r.as_str(), "solo" | "lead" | "builder")),
        "至少需要一人施工"
    );
    Ok(())
}

pub(super) fn validate(
    old: &[String],
    new: &[String],
    incoming: bool,
    max: usize,
    authority: bool,
) -> Result<()> {
    ensure!((1..=LIMIT).contains(&max), "人数上限应为 1 至 6");
    ensure!(
        new.len() == old.len() + usize::from(incoming),
        "须按原席位序号逐项定岗，保留退场记录"
    );
    allocation(old, max)?;
    allocation(new, max)?;
    ensure!(
        !incoming || count(old) < max,
        "入场审计也占名额，须先腾出一个席位"
    );
    ensure!(
        old.iter()
            .zip(new)
            .all(|(a, b)| a != "retired" || b == "retired"),
        "已退场的对话不得重新入队"
    );
    let before = leader(old);
    let after = leader(new);
    // A manages only its own work in solo mode. Forming or dissolving a
    // team with that same builder in charge grants no one else control.
    let same = before == after
        && (old[before] == new[after]
            || (before == 0
                && matches!(
                    (old[before].as_str(), new[after].as_str()),
                    ("solo", "lead") | ("lead", "solo")
                )));
    ensure!(same || authority, "换主控或在专职和兼任之间切换须明确授权");
    Ok(())
}

pub(super) fn remaining(input: &Value, lead: &Work, team: &Team) -> Result<Value> {
    let object = input.as_object().context("需给出可核实的剩余工作")?;
    ensure!(
        object.keys().all(|s| matches!(
            s.as_str(),
            "file" | "verification" | "checks" | "covered" | "soloMs" | "splitMs"
        )),
        "剩余工作不能指定人员或权限"
    );
    required(input, "verification", 4096)?;
    let checks = input["checks"].as_u64().context("缺少分项检查数")?;
    let covered = input["covered"].as_u64().context("缺少已覆盖检查数")?;
    ensure!(covered <= checks, "覆盖数不能超过检查总数");
    if object.contains_key("soloMs") || object.contains_key("splitMs") {
        ensure!(
            ["soloMs", "splitMs"]
                .iter()
                .all(|key| input[*key].as_i64().is_some_and(|v| v > 0)),
            "估时须成对给出正整数毫秒，无依据请省略"
        );
    }
    let mut facts = input.clone();
    if object.contains_key("file") {
        let path = crate::scope::relative(&required(input, "file", 1024)?)
            .context("需要有效的相对路径")?;
        ensure!(crate::scope::permits(lead, &path), "拟分支不在授权内");
        ensure!(
            !team.members.iter().any(|p| p.receipt["file"]
                .as_str()
                .is_some_and(|n| n.to_lowercase() == path.to_lowercase())),
            "已有成员交回这一文件，不重复派工"
        );
        facts["file"] = json!(path);
    }
    Ok(facts)
}

// Measured work and manager limits take precedence over a requested job title.
// A duration here is a scheduling estimate, never an adjustment to the meter.
pub(super) fn allocation_need<'a>(need: &'a str, facts: &Value) -> (&'a str, &'static str) {
    if !facts.is_object() || !matches!(need, "build" | "inspect" | "wait") {
        return (need, "按独立审计的具体证据及剩余工作安排");
    }
    if facts["checks"].as_u64() > facts["covered"].as_u64() {
        return ("inspect", "原班无法覆盖下一阶段必要检查，先补检查");
    }
    if !facts["file"].is_string() {
        return ("wait", "原班可覆盖检查，暂无可独立承接的文件");
    }
    if let (Some(before), Some(after)) = (facts["soloMs"].as_i64(), facts["splitMs"].as_i64())
        && after >= before
    {
        return ("wait", "含交接后的预计剩余时间无缩短，保留原班");
    }
    ("build", "有独立授权文件和验收办法，检查可覆盖，优先补施工")
}

pub(super) fn recommend(old: &[String], need: &str) -> Vec<String> {
    let mut roles = old.to_vec();
    if old.len() >= LIMIT || allocation(old, LIMIT).is_err() {
        return roles;
    }
    let chief = leader(old);
    let mut newcomer = "retired";
    match need {
        "build" | "inspect" | "coordinate" => {
            if old[chief] == "solo" {
                roles[chief] = "lead".into();
            }
            if need == "coordinate" {
                roles[chief] = "controller".into();
            }
            newcomer = if need == "inspect" {
                "inspector"
            } else {
                "builder"
            };
        }
        "merge" => {
            // Release one redundant branch, keeping the integrator, the
            // incumbent controller and at least one construction role.
            for i in (1..old.len()).rev() {
                if old[i] != "builder" {
                    continue;
                }
                roles[i] = "retired".into();
                if count(&roles) == 1 && roles[0] == "lead" {
                    roles[0] = "solo".into();
                }
                if allocation(&roles, LIMIT).is_ok() {
                    break;
                }
                roles.clone_from_slice(old);
            }
        }
        _ => (),
    }
    roles.push(newcomer.into());
    roles
}

pub(super) fn clock(c: &Connection, m: &Mission, works: &[String], at: i64) -> Result<i64> {
    supervision::clockwork::union(c, m, works, at)
}

pub(super) fn progress(c: &Connection, m: &Mission, w: &Work, at: i64) -> Result<bool> {
    supervision::clockwork::progress(c, m, w, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(s: &str) -> Vec<String> {
        s.split(',').map(str::to_owned).collect()
    }

    #[test]
    fn automatic_assignment_preserves_coverage_and_includes_handoff_time() {
        let mut work = json!({"file":"tests.py","checks":3,"covered":2,"verification":"分支全量测试",
            "soloMs":500_000,"splitMs":400_000});
        assert_eq!(allocation_need("build", &work).0, "inspect");
        work["covered"] = json!(3);
        assert_eq!(allocation_need("build", &work).0, "build");
        work["splitMs"] = json!(500_000);
        assert_eq!(allocation_need("build", &work).0, "wait");
        assert_eq!(allocation_need("coordinate", &work).0, "coordinate");
        assert_eq!(allocation_need("merge", &work).0, "merge");
        work["file"] = Value::Null;
        assert_eq!(allocation_need("inspect", &work).0, "wait");
        assert_eq!(allocation_need("inspect", &Value::Null).0, "inspect");
    }

    #[test]
    fn opening_seats_and_tier_clocks_match_the_selected_size() -> Result<()> {
        let teams = [
            "solo",
            "lead,builder",
            "lead,builder,builder",
            "lead,builder,builder,inspector",
            "controller,builder,builder,inspector,builder",
            "controller,builder,builder,inspector,builder,inspector",
        ];
        for (i, seats) in teams.iter().enumerate() {
            let n = i + 1;
            let old = initial(n);
            assert_eq!(old, roles(seats));
            assert_eq!(count(&old), n);
            assert_eq!(leader(&old), 0);
            validate(&old, &old, false, n, false)?;
            assert_eq!(threshold(n, 45), [10, 20, 45, 45, 45, 45][i] * 60_000);
            assert_eq!(threshold(n, 60), [10, 20, 60, 45, 45, 45][i] * 60_000);
        }
        assert!(initial(0).is_empty() && initial(7).is_empty());
        Ok(())
    }

    #[test]
    fn tenure_and_real_authority_are_preserved_across_assignment() -> Result<()> {
        let first = initial(1);
        let team = initial(2);
        validate(&first, &team, true, 2, false)?;
        validate(&team, &roles("solo,retired"), false, 2, false)?;
        validate(&first, &roles("solo,retired"), true, 2, false)?;
        let changes = ["controller,builder", "builder,controller", "builder,lead"];
        for change in changes {
            let new = roles(change);
            assert!(validate(&team, &new, false, 2, false).is_err());
            validate(&team, &new, false, 2, true)?;
        }
        let b = roles("builder,controller");
        let c = roles("builder,inspector,controller");
        assert!(validate(&b, &c, true, 3, false).is_err());
        validate(&b, &c, true, 3, true)?;
        assert_eq!(leader(&c), 2);
        validate(&c, &roles("builder,retired,controller"), false, 3, false)?;
        assert!(validate(&roles("builder,retired,controller"), &c, false, 3, true).is_err());
        Ok(())
    }

    #[test]
    fn invalid_seats_and_consumed_dialogue_slots_cannot_be_authorized_away() {
        for bad in [
            "builder,builder",
            "retired,solo",
            "lead,lead",
            "solo,builder",
            "controller,inspector",
            "lead,review",
            "lead,auditor",
            "retired,retired",
            "lead,retired",
            "builder,retired",
        ] {
            assert!(
                validate(&initial(2), &roles(bad), false, 6, true).is_err(),
                "{bad}"
            );
        }
        assert!(validate(&initial(1), &initial(2), false, 6, true).is_err());
        assert!(validate(&initial(2), &initial(2), true, 6, true).is_err());
        assert!(validate(&initial(2), &initial(3), true, 2, true).is_err());
        assert!(validate(&initial(1), &roles("solo,retired"), true, 1, true).is_err());
        let used = roles("lead,builder,retired,retired,retired,retired");
        let mut seventh = used.clone();
        seventh.push("inspector".into());
        assert!(validate(&used, &seventh, true, 6, true).is_err());
    }

    #[test]
    fn options_can_reduce_or_grow_the_team_without_selecting_a_new_chief() -> Result<()> {
        assert_eq!(recommend(&initial(1), "build"), initial(2));
        assert_eq!(recommend(&initial(3), "inspect"), initial(4));
        assert_eq!(
            recommend(&initial(3), "merge"),
            roles("lead,builder,retired,retired")
        );
        assert_eq!(
            recommend(&initial(2), "merge"),
            roles("solo,retired,retired")
        );
        assert_eq!(recommend(&initial(1), "wait"), roles("solo,retired"));
        let three = initial(3);
        let split = recommend(&three, "coordinate");
        assert_eq!(split, roles("controller,builder,builder,builder"));
        assert!(validate(&three, &split, true, 6, false).is_err());
        for old in [
            initial(1),
            initial(3),
            initial(5),
            roles("builder,lead,retired,inspector"),
            roles("controller,builder"),
        ] {
            for need in ["build", "inspect", "coordinate", "merge", "wait", "unknown"] {
                let new = recommend(&old, need);
                validate(&old, &new, true, 6, true)?;
                assert_eq!(leader(&old), leader(&new));
            }
        }
        Ok(())
    }
}
