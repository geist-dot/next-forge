//! Rebuild the receipt from independent files, not a model or test's claim.
//! The host commits this value (including raw-byte hashes) with the observed exit.
use super::*;
use std::path::Path;

pub(super) fn document(path: &Path) -> Result<(Value, String)> {
    let bytes = host::read(path, 64 << 20).context("复验记录缺失")?;
    Ok((
        serde_json::from_slice(&bytes).context("损坏的复验记录")?,
        hash(bytes),
    ))
}

pub(super) fn receipts(
    base: &Path,
    run: &str,
    kind: &str,
    outcome: &str,
    attempt: &str,
) -> Result<Value> {
    ensure!(valid_id(run), "受管运行号无效");
    let outer = kind == "copy";
    let out = base.join(kind);
    let (owner, o) = document(&out.join(format!(".next-test-{run}.json")))?;
    let (status, s) = document(&out.join(format!("status-{run}.json")))?;
    let (cleanup, d) = document(&out.join(format!("cleanup-{run}.json")))?;
    let ledger = base.join(if outer { "outer" } else { "inner" });
    host::plain(&ledger, true)?;
    ensure!(
        owner["schema"] == "next-qa/v1"
            && owner["kind"] == "scratch"
            && owner["output"] == json!(out)
            && owner["id"] == run
            && owner["workId"].is_array()
            && if outer {
                owner["suite"] == "forge-copy" && owner["attempt"] == attempt
            } else {
                owner["suite"] == "forge"
            },
        "复验归属错误或不是指定套件"
    );
    ensure!(
        status["id"] == run
            && cleanup["id"] == run
            && status["outcome"] == outcome
            && cleanup["outcome"] == outcome
            && cleanup["cleanup"] == "done"
            && fs::read_dir(ledger)?.next().is_none()
            && !out.join(format!(".next-work-{run}")).try_exists()?,
        "运行、退出或清理收据不匹配"
    );
    Ok(
        json!({"id":run,"outcome":outcome,"cleanup":"done","ownerSha256":o,"statusSha256":s,
        "cleanupSha256":d,"files":cleanup["files"],"finishedNs":cleanup["finishedNs"]}),
    )
}

// A successful exit and aggregate totals cannot distinguish a skipped check
// from a required one. Attribute each named result to its own libtest run.
fn completed(lines: &[&str], pattern: &Regex) -> Result<Value> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut runs = BTreeMap::new();
    let mut active = None;
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for &line in lines {
        if line.starts_with("Running ") || line.starts_with("Doc-tests ") {
            ensure!(active.is_none(), "前一套件缺少汇总");
            active = Some(line.split(" (").next().unwrap().replace('\\', "/"));
        } else if let Some(test) = line.strip_prefix("test ")
            && let Some((name, outcome)) = test.rsplit_once(" ... ")
        {
            ensure!(
                active.is_some() && outcome != "FAILED",
                "测试结果与套件不符"
            );
            ensure!(seen.insert(name), "重复或矛盾的测试结果 {name}");
            if outcome == "ok" {
                names.insert(name);
            }
        } else if let Some(caps) = pattern.captures(line) {
            let label = active.take().context("套件汇总无归属")?;
            ensure!(
                caps[2].parse::<usize>()? == names.len(),
                "套件通过数与实际结果不符 {label}"
            );
            ensure!(
                runs.insert(label, std::mem::take(&mut names)).is_none(),
                "重复套件"
            );
            seen.clear();
        }
    }
    ensure!(active.is_none(), "套件缺少汇总");
    let mut required = 0;
    let spec = REQUIRED.replace("\r\n", "\n");
    for group in spec.trim().split("\n\n") {
        let mut rows = group.lines();
        let suite = rows.next().context("方案缺少必测套件")?;
        let ok = runs
            .get(suite)
            .with_context(|| format!("没有完整执行套件 {suite}"))?;
        for check in rows {
            ensure!(ok.contains(check), "必测项无通过证据：{suite} / {check}");
            required += 1;
        }
    }
    let counts = runs
        .iter()
        .map(|(k, v)| (k, v.len()))
        .collect::<BTreeMap<_, _>>();
    Ok(json!({"sha256":hash(REQUIRED),"confirmed":required,"passedBySuite":counts}))
}

fn tested_source(files: &Value, path: &str) -> bool {
    scope::relative(path).is_some_and(|relative| {
        files[format!("next-forge\\{}", relative.replace('/', "\\"))].is_string()
    })
}

// Local spans can also annotate missing module files, external crates,
// environment and toolchain failures. These veto attribution even if other
// diagnostics in the same invocation look actionable.
fn infrastructure_error(lines: &[&str]) -> Result<bool> {
    let infrastructure = Regex::new(concat!(
        r"(?i)(?:\b(?:linker|linking with|rustup|toolchain|sysroot|registry|offline mode|",
        r"environment variable|native (?:static )?library|internal compiler error|compiler .*panicked|",
        r"permission denied|access is denied|no space left|disk full|os error|no such file|",
        r"file not found for module|no matching package|invalid metadata|incompatible version of rustc|",
        r"can't find crate|cannot find crate|could not find crate|couldn't find crate|",
        r"(?:couldn't|could not|cannot|failed to|unable to) (?:read|open|write|create|execute|run|",
        r"load|download|fetch|get|locate|find native|resolve dependencies)|process didn't exit successfully)\b)"
    ))?;
    // Quoted identifiers (e.g. a missing variable named "registry") are
    // not evidence that Cargo itself lost access to the registry.
    let quoted = Regex::new(r"`[^`]*`")?;
    Ok(lines.iter().any(|line| {
        (line.starts_with("error:") || line.starts_with("error[") || line.starts_with("Caused by:"))
            && infrastructure.is_match(&quoted.replace_all(line, ""))
    }))
}

// Resolve literal compiler inputs only within the already checked manifest.
// No path supplied by a diagnostic or an include is opened outside the seal.
fn inputs_present(files: &Value, source: &str, line: &str) -> Result<bool> {
    let invocation = Regex::new(r"\b(?:include(?:_str|_bytes)?|env)\s*!\s*")?;
    let literal = Regex::new(r#"^\(\s*"([^"]+)"\s*\)"#)?;
    for found in invocation.find_iter(line) {
        let Some(name) = literal.captures(&line[found.end()..]) else {
            return Ok(false);
        };
        if found.as_str().starts_with("env") {
            // Cargo supplies the crate metadata; other environment is not
            // part of the tested file set.
            if !name[1].starts_with("CARGO_") {
                return Ok(false);
            }
            continue;
        }
        let mut parts = source.split('\\').collect::<Vec<_>>();
        parts.pop();
        for part in name[1].split(['/', '\\']) {
            match part {
                "." => (),
                ".." => {
                    if parts.pop().is_none() {
                        return Ok(false);
                    }
                }
                "" => return Ok(false),
                s => parts.push(s),
            }
        }
        let key = parts.join("\\");
        if scope::relative(&key).is_none() || !files[key].is_string() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn local_span(
    seal: &Path,
    files: &Value,
    span: &regex::Captures<'_>,
    block: &[&str],
) -> Result<bool> {
    let Some(relative) = scope::relative(&span[1]) else {
        return Ok(false);
    };
    let name = format!("next-forge\\{}", relative.replace('/', "\\"));
    if !files[&name].is_string() {
        return Ok(false);
    }
    let bytes = host::read(&seal.join("project").join(&name), 64 << 20)?;
    ensure!(files[&name] == hash(&bytes), "诊断原件与实测摘要不一致");
    let number: usize = span[2].parse()?;
    let column: usize = span[3].parse()?;
    let source = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
    let Some(line) = source.lines().nth(number - 1) else {
        return Ok(false);
    };
    if column > source.len() + 1 || line.trim().is_empty() || !inputs_present(files, &name, line)? {
        return Ok(false);
    }
    // rustc may omit its excerpt or abbreviate long lines. When it prints
    // the primary line, do not accept a different source at the same path.
    for row in block {
        if let Some((n, excerpt)) = row.split_once('|')
            && n.trim() == &span[2]
        {
            let actual = line.replace('\t', "    ");
            if column > actual.len() + 1 {
                return Ok(false);
            }
            let rendered = excerpt.trim();
            let visible = rendered.trim_start_matches("...").trim_end_matches("...");
            return Ok(actual.trim() == rendered
                || (!visible.is_empty() && visible != rendered && actual.contains(visible)));
        }
    }
    Ok(true)
}

// The managed command is fixed. Attribute a compile failure only in its
// build phase, against a rustc primary span and a matching Cargo failure
// summary. Diagnostic wording and the presence of an E number are immaterial.
fn compiler_error(lines: &[&str], files: &Value, seal: &Path) -> Result<Option<usize>> {
    let diagnostic = Regex::new(r"^error(?:\[E[0-9]{4}\])?: \S")?;
    let location = Regex::new(r"^-->\s+((?:src|tests)[\\/].+\.rs):([1-9][0-9]*):([1-9][0-9]*)$")?;
    let footer = Regex::new(
        r"^error: could not compile (?:`next-forge`|'next-forge') \([^)]+\) due to ([1-9][0-9]*) previous errors?(?:; .+)?$",
    )?;
    let mut first = None;
    let mut observed = 0usize;
    let mut closed = false;
    for (i, &line) in lines.iter().enumerate() {
        if line.starts_with("error: could not compile ") {
            let Some(summary) = footer.captures(line) else {
                return Ok(None);
            };
            // Cargo can repeat one rustc diagnostic's summary for lib and
            // lib test. It cannot account for more errors than we observed.
            if summary[1].parse::<usize>()? > observed {
                return Ok(None);
            }
            closed = true;
        } else if diagnostic.is_match(line) {
            let Some(span) = lines.get(i + 1).and_then(|s| location.captures(s)) else {
                return Ok(None);
            };
            let rest = &lines[i + 2..];
            let len = rest.iter().take_while(|s| s.contains('|')).count();
            if !local_span(seal, files, &span, &rest[..len])? {
                return Ok(None);
            }
            first.get_or_insert(i);
            observed += 1;
            closed = false;
        }
    }
    Ok(first.filter(|_| closed))
}

// Cargo's libtest and rustdoc have different trailers. Never borrow a
// failing name from one suite to explain another suite's failed total.
fn test_failure(
    lines: &[&str],
    pattern: &Regex,
    files: &Value,
    failed: u64,
) -> Result<Option<String>> {
    use std::collections::BTreeSet;
    let mut suite = None;
    let mut start = 0;
    let mut names = Vec::new();
    for (i, &line) in lines.iter().enumerate() {
        if line.starts_with("Running ") || line.starts_with("Doc-tests ") {
            if suite.is_some() {
                return Ok(None);
            }
            suite = Some(line.split(" (").next().unwrap());
            start = i + 1;
            names.clear();
        } else if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|s| s.strip_suffix(" ... FAILED"))
        {
            if suite.is_none() || name.trim().is_empty() {
                return Ok(None);
            }
            names.push(name);
        } else if let Some(caps) = pattern.captures(line) {
            let Some(label) = suite.take() else {
                return Ok(None);
            };
            let count = caps[3].parse::<usize>()?;
            if names.len() != count {
                return Ok(None);
            }
            if count == 0 {
                continue;
            }
            if failed != count as u64 || names.iter().collect::<BTreeSet<_>>().len() != count {
                return Ok(None);
            }
            let doc = label == "Doc-tests next_forge";
            if doc {
                let location = Regex::new(r"^((?:src|tests)[\\/].+\.rs) - .*\(line [1-9]\d*\)$")?;
                for &case in &names {
                    if !location
                        .captures(case)
                        .is_some_and(|span| tested_source(files, &span[1]))
                    {
                        return Ok(None);
                    }
                }
            } else if !label.starts_with("Running ") {
                return Ok(None);
            }
            let trailer = if doc {
                "error: doctest failed"
            } else {
                "error: test failed"
            };
            let tail = &lines[i + 1..];
            if tail.iter().any(|s| {
                s.starts_with("Running ")
                    || s.starts_with("Doc-tests ")
                    || s.starts_with("test result: ")
            }) || !tail.iter().any(|s| {
                *s == trailer
                    || s.strip_prefix(trailer)
                        .is_some_and(|suffix| suffix.starts_with(','))
            }) {
                return Ok(None);
            }
            let detail = lines[start..i]
                .iter()
                .copied()
                .filter(|s| {
                    s.contains("panicked at ")
                        || s.starts_with("assertion ")
                        || s.starts_with("left:")
                        || s.starts_with("right:")
                })
                .take(8)
                .collect::<Vec<_>>()
                .join("\n");
            let cases = names[..names.len().min(6)].join("；");
            return Ok(Some(clean(&clip(
                &format!("测试失败：{label} / {cases}\n{detail}"),
                1000,
            ))));
        }
    }
    Ok(None)
}

fn summarize(log: &str, exit: i32, files: &Value, seal: &Path) -> Result<(String, String, Value)> {
    let lines = log.lines().map(str::trim).collect::<Vec<_>>();
    let summaries: Vec<_> = lines
        .iter()
        .copied()
        .filter(|l| l.starts_with("test result: "))
        .collect();
    let mut passed = 0u64;
    let mut failed = 0u64;
    let pattern = Regex::new(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;")?;
    for line in &summaries {
        let caps = pattern.captures(line).context("无法核对测试统计")?;
        let n: u64 = caps[3].parse()?;
        ensure!((&caps[1] == "ok") == (n == 0), "测试统计矛盾");
        failed = failed.checked_add(n).context("统计异常")?;
        passed = passed.checked_add(caps[2].parse()?).context("统计异常")?;
    }
    let suites = lines
        .iter()
        .copied()
        .filter(|s| s.starts_with("Running ") || s.starts_with("Doc-tests "))
        .map(|s| s.split(" (").next().unwrap().replace('\\', "/"))
        .collect::<Vec<_>>();
    let mut checks = json!({"suites":suites,"passed":passed,"failed":failed});
    if exit == 0 {
        ensure!(
            failed == 0 && passed > 0 && summaries.len() == suites.len(),
            "无有效全套通过证据"
        );
        checks["required"] = completed(&lines, &pattern)?;
        return Ok((
            "passed".into(),
            format!("{passed} 项测试通过，0 失败"),
            checks,
        ));
    }
    if exit == 101 && !infrastructure_error(&lines)? {
        if failed > 0 {
            if let Some(facts) = test_failure(&lines, &pattern, files, failed)? {
                return Ok(("failed".into(), facts, checks));
            }
        } else if suites.is_empty()
            && summaries.is_empty()
            && let Some(i) = compiler_error(&lines, files, seal)?
        {
            return Ok((
                "failed".into(),
                clean(&clip(&lines[i..lines.len().min(i + 6)].join("\n"), 1000)),
                checks,
            ));
        }
    }
    // Even when attribution is insufficient, show the actual diagnostic
    // rather than just Cargo's trailing "could not compile" summary.
    let detail = lines
        .iter()
        .position(|line| line.starts_with("error:") || line.starts_with("error["))
        .map(|i| {
            if lines.get(i + 1).is_some_and(|s| s.starts_with("-->")) {
                lines[i..=i + 1].join("\n")
            } else {
                lines[i].to_owned()
            }
        })
        .unwrap_or_else(|| "无完整测试结论".to_owned());
    Ok((
        "unavailable".into(),
        clean(&clip(
            &format!("工具或输入不可验证（退出 {exit}）：{detail}"),
            800,
        )),
        checks,
    ))
}

pub(in crate::mission) fn audit(ticket: &Value, exit: i32, seal: &Path) -> Result<Value> {
    ensure!(ticket.get("purpose").is_none(), "入场材料不能充当封存验收");
    ensure!(
        seal.parent()
            == Some(
                root()
                    .join("deliveries")
                    .join(text(ticket, "lead"))
                    .as_path()
            ),
        "封存目录与主工作不符"
    );
    audit_bound(ticket, exit, seal)
}

pub(super) fn audit_entry(ticket: &Value, exit: i32, snapshot: &Path) -> Result<Value> {
    ensure!(
        ticket["purpose"] == "team-recheck"
            && ticket["plan"]["id"] == desk::PLAN
            && ticket["plan"]["auditReplay"] == true
            && valid_id(text(ticket, "work"))
            && ticket["memberRev"].as_u64().is_some_and(|r| r > 1)
            && snapshot
                == root()
                    .join("work")
                    .join(text(ticket, "work"))
                    .join(format!("snapshot-{}", ticket["memberRev"])),
        "未授权或版本不符的入场复查"
    );
    audit_bound(ticket, exit, snapshot)
}

fn audit_bound(ticket: &Value, exit: i32, seal: &Path) -> Result<Value> {
    let attempt = text(ticket, "attempt");
    let base = folder(attempt)?;
    let (run, stamp) = document(&base.join("run.json"))?;
    ensure!(
        run["ticket"] == *ticket && run["exit"] == exit,
        "凭据过期、退出码或对象不符"
    );
    let suite = text(&run, "run");
    let copy = text(&run, "outer");
    ensure!(
        copy != suite && valid_id(copy) && valid_id(suite),
        "受管编号无效"
    );
    let output = base.join("suite");
    if ticket["plan"]["id"] == desk::PLAN {
        return desk::audit(ticket, &base, &run, exit, stamp);
    }
    let target = output.join(format!(".next-work-{suite}")).join(
        if output.to_string_lossy().chars().count() > 72 {
            "t"
        } else {
            "target"
        },
    );
    let command = json!([
        ticket["plan"]["tools"]["cargo"]["path"],
        "test",
        "--locked",
        "--offline",
        "--release",
        "--target-dir",
        target
    ]);
    ensure!(
        run["command"] == command
            && run["cwd"]
                == json!(
                    base.join("copy")
                        .join(format!(".next-work-{copy}"))
                        .join("p")
                        .join("next-forge")
                ),
        "套件命令或受测目录不符"
    );
    let (files, manifest) = document(&base.join("tested.json"))?;
    ensure!(
        hash(files.to_string()) == ticket["digest"],
        "清单与候选摘要不符"
    );
    let inner = receipts(
        &base,
        suite,
        "suite",
        if exit == 0 { "passed" } else { "failed" },
        attempt,
    )?;
    let outer = receipts(&base, copy, "copy", "passed", attempt)?;
    let bytes = host::read(&output.join("forge.log"), 64 << 20)?;
    let (state, reason, checks) = summarize(&String::from_utf8_lossy(&bytes), exit, &files, seal)?;
    Ok(
        json!({"state":state,"reason":reason,"run":suite,"exit":exit,"checks":checks,
      "stampSha256":stamp,"manifestSha256":manifest,"fileCount":files.as_object().context("清单损坏")?.len(),
      "logSha256":hash(bytes),"suite":inner,"copy":outer}),
    )
}
