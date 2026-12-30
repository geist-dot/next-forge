//! Bounded lexical matches, not a call graph. No source excerpts leave here.
use super::*;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};

const MAX_ANCHORS: usize = 12;
const MAX_SPAN: usize = 24;
const MAX_LINES: usize = 120_000;
const MAX_LINKS: usize = 8;
const MAX_HITS: usize = 16;

pub(super) struct Anchor {
    file: String,
    first: usize,
    last: usize,
    check: usize,
}
pub(super) struct ResultSet {
    pub locations: Vec<Value>,
    pub limited: bool,
}

pub(super) fn supported(path: &str) -> bool {
    family(path) != 0
}

fn family(path: &str) -> u8 {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("rs") => 1,
        Some("py") => 2,
        Some("js" | "ts" | "tsx" | "jsx") => 3,
        _ => 0,
    }
}

pub(super) fn anchors(checks: &Value) -> Vec<Anchor> {
    static SITE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"([\p{L}0-9_./\\-]+\.(?:rs|py|tsx?|jsx?))(?::|#L)([0-9]{1,7})(?:[-–]L?([0-9]{1,7}))?",
        )
        .unwrap()
    });
    let mut out = Vec::new();
    for (i, item) in checks.as_array().into_iter().flatten().enumerate() {
        if !matches!(text(item, "status"), "fail" | "untested") {
            continue;
        }
        for body in [text(item, "evidence"), text(item, "actual")] {
            for m in SITE.captures_iter(body) {
                let Some(file) = scope::relative(&m[1]) else {
                    continue;
                };
                let first = m[2].parse::<usize>().unwrap_or(0);
                let last = m
                    .get(3)
                    .and_then(|v| v.as_str().parse::<usize>().ok())
                    .unwrap_or(first);
                if first == 0 || last < first || last - first >= MAX_SPAN {
                    continue;
                }
                out.push(Anchor {
                    file,
                    first,
                    last,
                    check: i + 1,
                });
                if out.len() == MAX_ANCHORS {
                    return out;
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Site<'a> {
    file: &'a str,
    line: usize,
}
impl Site<'_> {
    fn value(&self) -> Value {
        json!({"file":self.file,"line":self.line})
    }
}

fn code(line: &str) -> std::borrow::Cow<'_, str> {
    // Suppress common examples, documentation and string literals. Results
    // remain leads to inspect even when a language has more complex syntax.
    static SKIP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\x60[^\x60]*\x60|//.*|#.*|/\*.*?\*/"#)
            .unwrap()
    });
    SKIP.replace_all(line, " ")
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Field,
    Call,
    Variant,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Variant => "sameVariant",
            Self::Field => "sameField",
            Self::Call => "sameCall",
        }
    }
}

fn symbols(line: &str, mut visit: impl FnMut(Kind, &str)) {
    static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"\b([A-Z][A-Za-z0-9_]+::[A-Z][A-Za-z0-9_]+)\b|\b([A-Za-z_][A-Za-z0-9_]{4,63})\s*\(|\.([a-z_][A-Za-z0-9_]{4,63})\b").unwrap()
    });
    for c in SYMBOL.captures_iter(line) {
        if let Some(e) = c.get(1) {
            if !e.as_str().starts_with("Value::") {
                visit(Kind::Variant, e.as_str())
            }
        } else if let Some(call) = c.get(2) {
            if !matches!(
                call.as_str(),
                "clone"
                    | "unwrap"
                    | "unwrap_or"
                    | "unwrap_or_default"
                    | "is_some"
                    | "is_empty"
                    | "is_none"
                    | "is_null"
                    | "as_str"
                    | "as_ref"
                    | "as_mut"
                    | "to_owned"
                    | "to_string"
                    | "insert"
                    | "contains"
                    | "collect"
                    | "filter"
                    | "extend"
                    | "value"
                    | "print"
                    | "match"
                    | "format"
                    | "error"
                    | "default"
                    | "return"
                    | "String"
                    | "is_some_and"
                    | "context"
                    | "and_then"
                    | "assert"
                    | "starts_with"
                    | "ends_with"
                    | "split"
                    | "replace"
                    | "strip"
                    | "append"
                    | "Result"
            ) {
                visit(Kind::Call, call.as_str());
            }
        } else if let Some(field) = c.get(3)
            && !line[field.end()..].trim_start().starts_with('(')
        {
            visit(Kind::Field, field.as_str());
        }
    }
}

fn definition(line: &str) -> Option<&str> {
    static DEF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^\s*(?:(?:pub(?:\([^)]*\))?|async|const|unsafe|export|static)\s+)*(?:fn|def|function)\s+([a-zA-Z_][a-zA-Z_0-9]{1,63})\b").unwrap()
    });
    DEF.captures(line)?.get(1).map(|v| v.as_str())
}

struct Hit<'a> {
    kind: Kind,
    check: usize,
    from: Site<'a>,
    target: Site<'a>,
    function: Option<String>,
    caller: Option<Site<'a>>,
}

pub(super) fn find<'a>(
    mut anchors: Vec<Anchor>,
    entries: &'a BTreeMap<String, &str>,
    read: impl Fn(&str, usize) -> Option<String>,
) -> Option<ResultSet> {
    let mut limited = anchors.len() == MAX_ANCHORS;
    anchors.retain_mut(|a| {
        let suffix = format!("/{}", a.file);
        let mut candidates = entries
            .keys()
            .filter(|f| **f == a.file || f.ends_with(&suffix));
        let full = candidates.next();
        if let Some(path) = full
            && candidates.next().is_none()
        {
            a.file = path.to_owned();
            true
        } else {
            limited = true;
            false
        }
    });
    if anchors.is_empty() {
        return None;
    }
    let mut paths = entries
        .keys()
        .map(String::as_str)
        .filter(|p| anchors.iter().any(|a| family(p) == family(&a.file)))
        .collect::<Vec<_>>();
    paths.sort_by_key(|p| {
        (
            !anchors.iter().any(|a| a.file == *p),
            p.contains("test") || p.contains("/qa/"),
        )
    });
    let mut files = BTreeMap::new();
    let mut remaining = MAX_TOTAL;
    let mut lines = MAX_LINES;
    limited |= paths.len() > MAX_FILES;
    for file in paths.into_iter().take(MAX_FILES) {
        if remaining == 0 || lines == 0 {
            limited = true;
            break;
        }
        let Some(body) = read(file, remaining.min(MAX_FILE)) else {
            limited = true;
            continue;
        };
        remaining = remaining.saturating_sub(body.len());
        let count = body.lines().count();
        if count > lines || body.contains('\0') {
            limited = true;
            continue;
        }
        lines -= count;
        files.insert(file, body);
    }
    let cited = |s: Site<'_>| {
        anchors
            .iter()
            .any(|a| a.file == s.file && (a.first..=a.last).contains(&s.line))
    };
    // Only symbols present on an explicitly cited failing line can seed a match.
    let mut seeds = BTreeMap::<(u8, Kind, String), (Site<'a>, usize)>::new();
    for a in &anchors {
        let Some((&file, body)) = files.get_key_value(a.file.as_str()) else {
            continue;
        };
        for (n, line) in body.lines().enumerate().take(a.last).skip(a.first - 1) {
            if line.len() > 2048 {
                limited = true;
                continue;
            }
            symbols(&code(line), |kind, name| {
                if seeds.len() < 64 {
                    seeds
                        .entry((family(file), kind, name.to_owned()))
                        .or_insert((Site { file, line: n + 1 }, a.check));
                } else {
                    limited = true;
                }
            });
        }
    }
    if seeds.is_empty() {
        return None;
    }
    let mut hits = HashMap::new();
    for (&file, body) in &files {
        let mut enclosing = None;
        let language = family(file);
        for (n, line) in body.lines().enumerate() {
            if line.len() > 2048 {
                limited = true;
                continue;
            }
            let line = code(line);
            let indent = line.len() - line.trim_start().len();
            if let Some(name) = definition(&line) {
                enclosing = Some((indent, name.to_owned()));
            } else if !line.trim().is_empty()
                && enclosing.as_ref().is_some_and(|(i, _)| indent <= *i)
            {
                enclosing = None;
            }
            let target = Site { file, line: n + 1 };
            if cited(target) {
                continue;
            }
            symbols(&line, |kind, name| {
                let key = (language, kind, name.to_owned());
                if let Some(&(from, check)) = seeds.get(&key) {
                    let group = hits.entry(key).or_insert_with(Vec::new);
                    if group.len() <= MAX_HITS {
                        group.push(Hit {
                            kind,
                            check,
                            from,
                            target,
                            function: enclosing.as_ref().map(|(_, s)| s.clone()),
                            caller: None,
                        });
                    }
                }
            });
        }
    }
    let mut chosen = Vec::new();
    for group in hits.into_values() {
        if group.len() <= MAX_HITS {
            chosen.extend(group)
        } else {
            limited = true;
        }
    }
    // A single unambiguous use of a containing function can expose a
    // different input route. Do not chase more than one hop.
    let mut names = HashMap::<u8, HashMap<String, (usize, Vec<Site<'a>>)>>::new();
    for h in &chosen {
        if let Some(f) = &h.function {
            names
                .entry(family(h.target.file))
                .or_default()
                .entry(f.clone())
                .or_default();
        }
    }
    for (&file, body) in &files {
        let Some(functions) = names.get_mut(&family(file)) else {
            continue;
        };
        for (n, line) in body
            .lines()
            .enumerate()
            .filter(|(_, line)| line.len() <= 2048)
        {
            let line = code(line);
            let def = definition(&line);
            if let Some(name) = def
                && let Some((count, _)) = functions.get_mut(name)
            {
                *count += 1;
            }
            symbols(&line, |kind, name| {
                if kind == Kind::Call
                    && def != Some(name)
                    && let Some((_, calls)) = functions.get_mut(name)
                    && calls.len() < 2
                {
                    calls.push(Site { file, line: n + 1 });
                }
            });
        }
    }
    for h in &mut chosen {
        if let Some(f) = &h.function
            && let Some((1, calls)) = names[&family(h.target.file)].get(f)
            && let [site] = calls.as_slice()
            && !cited(*site)
            && site.file != h.target.file
        {
            h.caller = Some(*site);
        }
    }
    chosen.sort_by_key(|h| {
        (
            h.caller.is_none(),
            std::cmp::Reverse(h.kind),
            h.target.file.contains("test"),
            h.check,
            h.target,
            h.from,
        )
    });
    let mut seen = BTreeSet::new();
    let mut seen_callers = BTreeSet::new();
    let mut locations = vec![];
    for h in chosen {
        if !seen.insert(h.target) || h.caller.is_some_and(|c| !seen_callers.insert(c)) {
            continue;
        }
        if locations.len() >= MAX_LINKS {
            limited = true;
            break;
        }
        let mut v = json!({"check":h.check,"kind":h.kind.name(),"from":h.from.value(),"target":h.target.value()});
        if let Some(site) = h.caller {
            v["caller"] = site.value();
        }
        locations.push(v);
    }
    (!locations.is_empty()).then_some(ResultSet { locations, limited })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn match_text(files: &[(&str, &str)], evidence: &str) -> Option<ResultSet> {
        let entries = files.iter().map(|(p, _)| (p.to_string(), "")).collect();
        let seeds = anchors(&json!([{"status":"fail","evidence":evidence}]));
        find(seeds, &entries, |p, _| {
            files
                .iter()
                .find(|(k, _)| *k == p)
                .map(|(_, s)| s.to_string())
        })
    }

    #[test]
    fn ambiguous_or_overly_common_signals_are_not_locations() {
        let files = [
            ("src/rule.rs", "accept(Public::Visible);\n"),
            ("old/rule.rs", "accept(Public::Visible);\n"),
        ];
        assert!(match_text(&files, "rule.rs:1").is_none());
        assert!(match_text(&files, "src/rule.rs:1").is_some());
        let many = "accept(Public::Visible);\n".repeat(24);
        assert!(match_text(&[("source.rs", &many)], "source.rs:1").is_none());
        assert!(anchors(&json!([{"status":"pass","evidence":"src/rule.rs:1"}])).is_empty());
        assert!(anchors(&json!([{"status":"blocked","actual":"src/rule.rs:1"}])).is_empty());
    }

    #[test]
    fn distinct_languages_multiple_definitions_and_repeated_callers_stay_separate() {
        let files = [
            ("p.rs", "decide(Flag::Active);\n"),
            (
                "gate.rs",
                "fn handle() {\n if enabled { decide(Flag::Active); }\n if other { check(Flag::Active); }\n}\n",
            ),
            ("gate.py", "def handle():\n  decide(Flag::Active)"),
            ("caller.rs", "gate::handle();"),
        ];
        let a = match_text(&files, "p.rs:1").unwrap();
        assert_eq!(a.locations.len(), 1);
        assert_eq!(a.locations[0]["caller"]["file"], "caller.rs");
        let mut same = files.to_vec();
        same.push(("elsewhere.rs", "fn handle() {}"));
        let b = match_text(&same, "p.rs:1").unwrap();
        assert!(b.locations.iter().all(|r| r.get("caller").is_none()));
    }

    #[test]
    fn related_calls_span_files_but_do_not_quote_the_text() -> Result<()> {
        for ext in ["rs", "py", "ts", "js", "jsx", "tsx"] {
            let path = format!("src/plan.{ext}");
            let other = format!("src/mail.{ext}");
            let files = [
                (path.as_str(), "check_visible(plan)"),
                (
                    other.as_str(),
                    "// check_visible(fake)\ncheck_visible(message)\n",
                ),
            ];
            let report = match_text(&files, &format!("{path}#L1")).unwrap();
            assert_eq!(report.locations.len(), 1);
            assert_eq!(
                report.locations[0]["target"],
                json!({"file":other,"line":2})
            );
            assert!(!report.locations[0].to_string().contains("check_visible"));
        }
        // A managed replay may stage one previously sealed source set in
        // Run.work. Only coordinates and the input digest enter Run.output.
        if let Some(file) = env::var_os("LAB")
            .map(PathBuf::from)
            .map(|p| p.join("related-input.json"))
            .filter(|p| p.is_file())
        {
            let raw = fs::read(file)?;
            let case: Value = serde_json::from_slice(&raw)?;
            let source = case["text"].as_object().context("缺少源码样本")?;
            let entries = source
                .keys()
                .filter_map(|k| scope::relative(k).map(|p| (p, k.as_str())))
                .collect();
            let start = std::time::Instant::now();
            let results = find(anchors(&case["checks"]), &entries, |name, limit| {
                source[entries[name]]
                    .as_str()
                    .filter(|v| v.len() <= limit)
                    .map(str::to_owned)
            })
            .context("复盘未发现关联位置")?;
            let trace = json!({"input":hash(&raw),"seq":case["serial"],"digest":case["digest"],
                "files":entries.len(),"locations":results.locations,"limited":results.limited,
                "elapsedMs":start.elapsed().as_millis()});
            let out = PathBuf::from(env::var_os("NEXT_EVIDENCE").context("缺少受管证据目录")?);
            fs::write(
                out.join(format!("related-replay-{}.json", id())),
                serde_json::to_vec_pretty(&trace)?,
            )?;
        }
        Ok(())
    }
}
