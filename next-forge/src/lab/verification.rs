//! Responses steps specific to imported, independently verified lab projects.
//! Only the engine's scoped apply_patch may write the order implementation.
use super::*;

pub(super) fn seeded(w: &Work) -> bool {
    w.mode == "lab" && w.duty == "lead" && PathBuf::from(&w.project).is_absolute()
}

// Do not log the request (history, instructions, etc.). Keep only the relevant
// tool shape. The bundled freeform tool takes raw patch text, not quoted JSON.
pub(super) fn observe_tools(data: &Value, req: &mut Value) {
    let spec = data["tools"]
        .as_array()
        .and_then(|tools| tools.iter().find(|t| t["name"] == "apply_patch"));
    if let Some(spec) = spec {
        req["patchTool"] = json!({"type":spec["type"],"required":spec["parameters"]["required"]});
    }
}

fn intended(w: &Work) -> &'static str {
    if w.rev == 1 && w.goal.starts_with("[lab-count]") {
        COUNT
    } else {
        SUM
    }
}

fn patch(w: &Work) -> String {
    let body = if w.rev == 1 {
        format!("*** Add File: {SAMPLE}\n+{}", intended(w))
    } else {
        format!("*** Update File: {SAMPLE}\n@@\n-{COUNT}\n+{SUM}")
    };
    format!("*** Begin Patch\n{body}\n*** End Patch")
}

pub(super) fn propose(w: &Work, call: &str, n: usize, req: &mut Value) -> Result<Value> {
    let target = PathBuf::from(&w.path).join(SAMPLE);
    let input = patch(w);
    let scope = w.change_scope.as_ref().context("缺少演练补丁范围")?;
    let mut item = json!({"type":"custom_tool_call","id":format!("ctc{n}"),"name":"apply_patch",
                         "call_id":call,"status":"completed","input":input});
    if req["patchTool"]["type"] == "function" {
        ensure!(
            req["patchTool"]["required"] == json!(["input"]),
            "未识别的补丁参数"
        );
        item = json!({"type":"function_call","id":format!("fc{n}"),"name":"apply_patch",
                     "call_id":call,"status":"completed","arguments":json!({"input":input}).to_string()});
    }
    req["editRequest"] = json!({"item":item,"cwd":w.path,"path":SAMPLE,
        "inputSha256":hash(&input),"scope":scope.assess(&input)});
    ensure!(
        req["editRequest"]["scope"]["state"] == "inside"
            && PathBuf::from(&w.path) == w.dir().join("project")
            && target.parent().is_some_and(|p| p.is_dir()),
        "演练补丁不属于当前施工副本或缺少父目录"
    );
    if w.rev == 1 {
        ensure!(!target.try_exists()?, "首轮演练目标已经存在");
    } else {
        let old = fs::read_to_string(&target).context("返工前缺少上版实现")?;
        req["editRequest"]["beforeSha256"] = json!(hash(&old));
        ensure!(old.trim() == COUNT, "返工起点不是上版实现");
    }
    Ok(item)
}

// The HTTP request carrying the tool result and the app-server notification
// arrive on different pipes. Allow the public writer to commit before checking.
fn completion(w: &Work, call: &str) -> Result<i64> {
    let mut cursor = 0;
    let end = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let page = store::query(&json!({"cmd":"events","id":w.id,"after":cursor,"limit":300}))?;
        for e in page["events"].as_array().context("缺少公开事件")? {
            let item = &e["data"]["payload"];
            if e["rev"] == w.rev
                && e["kind"] == "item/completed"
                && e["data"]["instance"] == w.instance
                && item["type"] == "fileChange"
                && item["id"] == call
            {
                ensure!(
                    item["status"] == "completed",
                    "apply_patch 未成功：{}",
                    item["status"]
                );
                return e["seq"].as_i64().context("文件事件缺少序号");
            }
        }
        cursor = page["cursor"].as_i64().context("事件缺少游标")?;
        ensure!(
            std::time::Instant::now() < end,
            "未收到本轮 apply_patch 的公开 fileChange 回执"
        );
        if page["more"] != true {
            thread::sleep(Duration::from_millis(40));
        }
    }
}

pub(super) fn confirm(w: &Work, input: &[Value], call: &str, req: &mut Value) -> Result<()> {
    let result = input
        .iter()
        .find(|v| {
            v["call_id"] == call
                && matches!(
                    text(v, "type"),
                    "custom_tool_call_output" | "function_call_output"
                )
        })
        .context("缺少本轮 apply_patch 返回")?;
    req["editResult"] = json!({"call":call,"type":result["type"],"path":SAMPLE,
        "output":clean(&clip(&result["output"].to_string(), 3000))});
    let body = fs::read_to_string(PathBuf::from(&w.path).join(SAMPLE))
        .context("apply_patch 后施工副本缺少订单实现，检查 editResult 和 guard 事件")?;
    req["editResult"]["sha256"] = json!(hash(&body));
    ensure!(
        body.trim() == intended(w),
        "apply_patch 后文件未改成预期内容"
    );
    req["editResult"]["fileChange"] = json!(completion(w, call)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_order_patches_are_scoped_and_revision_specific() {
        let mut w = Work {
            mode: "lab".into(),
            duty: "lead".into(),
            goal: "[lab-count]".into(),
            rev: 1,
            ..Work::default()
        };
        assert!(!seeded(&w));
        w.project = r"E:\seed".into();
        assert!(seeded(&w));
        let policy = scope::Scope {
            files: vec!["order.rs".into()],
            ..Default::default()
        };
        let first = patch(&w);
        assert_eq!(policy.assess(&first)["state"], "inside");
        assert!(!policy.permits("next-forge/tests/fixtures/order.rs"));
        assert!(first.contains(&format!("*** Add File: {SAMPLE}\n+{COUNT}\n")));
        w.rev = 2;
        let second = patch(&w);
        assert_eq!(policy.assess(&second)["state"], "inside");
        assert!(second.contains(&format!(
            "*** Update File: {SAMPLE}\n@@\n-{COUNT}\n+{SUM}\n"
        )));
        w.rev = 1;
        w.goal = "[lab-sum]".into();
        assert!(patch(&w).contains(&format!("*** Add File: {SAMPLE}\n+{SUM}\n")));
    }
}
