use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};
const PREFIX: &str = "@companion/v1\n";
pub const AUDIT: &str = "builtin-audit";
fn parse(s: &str) -> Value {
    serde_json::from_str(s.trim_start_matches('\u{feff}')).expect("packaged profiles")
}
static BLOCKS: LazyLock<Value> =
    LazyLock::new(|| parse(include_str!("../../../profiles/native-blocks.json")));
pub static ORIGINALS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let mut out = BTreeMap::new();
    let profiles = parse(include_str!("../../../profiles/profiles.json"));
    for p in profiles["profiles"].as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        if id.starts_with("astra-") {
            out.insert(
                id.into(),
                encode(Value::Null, p["developer"]["text"].clone()),
            );
        }
    }
    for (id, key) in [("builtin-work", "workBase"), (AUDIT, "auditBase")] {
        out.insert(id.into(), encode(BLOCKS[key].clone(), Value::Null));
    }
    out
});
fn encode(base: Value, developer: Value) -> String {
    format!(
        "{PREFIX}{}",
        json!({"base":base,"developer":developer,"writing":"native","nontechnical":"native","effort":null})
    )
}
fn block(text: String, key: &str, title: &str, mode: &str) -> Result<String, String> {
    if mode == "native" {
        return Ok(text);
    }
    if !matches!(mode, "on" | "off") {
        return Err(format!("invalid {key}"));
    }
    let (mut fence, mut inside, mut seen) = (None, false, false);
    let mut lines = vec![];
    for line in text.split('\n') {
        let s = line.trim();
        if s.starts_with("```") || s.starts_with("~~~") {
            let c = s.chars().next();
            if fence.is_none() {
                fence = c
            } else if fence == c {
                fence = None
            }
        }
        if fence.is_none() {
            if s == title {
                if seen {
                    return Err(format!("duplicate {title}"));
                }
                seen = true;
                inside = true;
                continue;
            }
            if [
                "# ",
                "## ",
                "### ",
                "</app-context>",
                "<app-context>",
                "<skills_instructions>",
                "</skills_instructions>",
                "<tools>",
                "<permissions instructions>",
            ]
            .iter()
            .any(|p| s.starts_with(p))
            {
                inside = false
            }
        }
        if !inside {
            lines.push(line)
        }
    }
    let mut out = lines.join("\n");
    if mode == "on" {
        let pos = out.find("</app-context>").unwrap_or(out.len());
        out = format!(
            "{}\n\n{}\n{}",
            out[..pos].trim_end(),
            BLOCKS[key].as_str().unwrap(),
            &out[pos..]
        );
    }
    Ok(out)
}
pub fn assemble(raw: &str) -> Result<Value, String> {
    let mut out = json!({});
    let Some(body) = raw.strip_prefix(PREFIX) else {
        if !raw.is_empty() {
            out["developerInstructions"] = json!(raw)
        }
        return Ok(out);
    };
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    for (key, field) in [
        ("base", "baseInstructions"),
        ("developer", "developerInstructions"),
    ] {
        match v.get(key) {
            Some(Value::Null) => (),
            Some(Value::String(s)) => out[field] = json!(s),
            _ => return Err(format!("invalid {key}")),
        }
    }
    for (k, title) in [
        ("nontechnical", "### Non-technical UI"),
        ("writing", "### Writing blocks"),
    ] {
        let mode = v[k].as_str().ok_or("区块模式缺失")?;
        if mode != "native" {
            out["developerInstructions"] = json!(block(
                out["developerInstructions"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                k,
                title,
                mode
            )?)
        }
    }
    if !v["effort"].is_null() {
        let e = v["effort"].as_str().ok_or("推理强度无效")?;
        if !matches!(e, "low" | "medium" | "high" | "xhigh") {
            return Err("推理强度无效".into());
        }
        out["config"] = json!({"model_reasoning_effort":e});
    }
    Ok(out)
}
pub fn digest(raw: &str) -> String {
    {
        use std::fmt::Write;
        let mut s = String::new();
        for b in Sha256::digest(raw.as_bytes()) {
            write!(s, "{b:02x}").unwrap()
        }
        s
    }
}
pub fn manifest(raw: &str) -> Result<Value, String> {
    let mut v = assemble(raw)?;
    for k in ["baseInstructions", "developerInstructions"] {
        if let Some(s) = v[k].as_str() {
            v[k] = json!({"bytes":s.len(),"sha256":digest(s)})
        }
    }
    v["version"] = json!(digest(raw));
    Ok(v)
}
