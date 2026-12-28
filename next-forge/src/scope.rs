//! Immutable path restrictions for one work line. Operates on relative names,
//! never resolves user-supplied paths against a live tree. The direct patch
//! check is an early diagnostic. Final enforcement compares file manifests.
use crate::*;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Scope {
    pub trees: Vec<String>,
    pub files: Vec<String>,
}
fn component(part: &str) -> bool {
    let name = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        name.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        name.strip_prefix(p).is_some_and(|s| {
            s.chars().count() == 1
                && s.contains([
                    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                ])
        })
    });
    !part.is_empty() && part==part.trim() && !part.ends_with('.') && !device && !workspace::ignored(part)
        && part.chars().all(|v|!v.is_control() && !matches!(v,':'|'*'|'?'|'~'|'"'|'<'|'>'|'|'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
pub(crate) fn relative(s: &str) -> Option<String> {
    if s.len() > 1024 {
        return None;
    }
    let value = s.replace('\\', "/");
    value.split('/').all(component).then_some(value)
}
impl Scope {
    pub(crate) fn from_request(q: &Value) -> Result<Option<Self>> {
        let Some(raw) = q.get("changeScope") else {
            return Ok(None);
        };
        let mut value: Self =
            serde_json::from_value(raw.clone()).context("请指定 changeScope 的 trees 或 files")?;
        ensure!(
            (1..=64).contains(&(value.trees.len() + value.files.len()))
                && raw.to_string().len() <= 4096,
            "请列出 1 至 64 个文件或目录，合计不超过 4096 字节"
        );
        let mut seen = BTreeSet::new();
        for p in value.trees.iter_mut().chain(&mut value.files) {
            *p = relative(p).context(
                "范围必须是受管的项目相对路径，不能含通配符、上级目录、保留名或链接别名",
            )?;
            ensure!(
                seen.insert(p.to_lowercase()),
                "范围条目重复或存在大小写冲突"
            );
        }
        value.trees.sort();
        value.files.sort();
        Ok(Some(value))
    }
    fn contains(&self, name: &str) -> bool {
        self.files.iter().any(|s| s == name)
            || self.trees.iter().any(|s| {
                name.strip_prefix(s)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
    }
    pub fn permits(&self, path: &str) -> bool {
        relative(path).is_some_and(|s| self.contains(&s))
    }
    pub fn fingerprint(&self) -> String {
        hash(json!(self).to_string())
    }
    fn targets(&self, input: &str) -> Result<Vec<String>> {
        ensure!(input.len() <= 12288, "incomplete");
        let mut lines = input.trim().lines();
        ensure!(
            lines.next() == Some("*** Begin Patch") && lines.next_back() == Some("*** End Patch"),
            "format"
        );
        let mut paths = BTreeSet::new();
        let mut update = false;
        for line in lines {
            if !line.trim_start().starts_with("***") {
                if !line.trim().is_empty() {
                    update = false;
                }
                continue;
            }
            // Reject indented and unknown directives, including alternate environments.
            if line == "*** End of File" {
                update = false;
                continue;
            }
            let Some((header, path)) = line.split_once(": ") else {
                bail!("directive")
            };
            match header {
                "*** Update File" => update = true,
                "*** Add File" | "*** Delete File" => update = false,
                "*** Move to" if update => update = false,
                _ => bail!("directive"),
            }
            let target = relative(path).context("path")?;
            ensure!(paths.insert(target), "duplicate");
        }
        ensure!(!paths.is_empty(), "empty");
        Ok(paths.into_iter().collect())
    }
    pub fn assess(&self, patch: &str) -> Value {
        let fingerprint = self.fingerprint();
        let Ok(paths) = self.targets(patch) else {
            return json!({"state":"unverified","policy":fingerprint});
        };
        let outside = paths.iter().filter(|p| !self.contains(p)).count();
        json!({"state":if outside>0 {"outside"} else {"inside"},"targets":paths.len(),"outside":outside,"policy":fingerprint})
    }
}
pub(crate) fn permits(w: &store::Work, path: &str) -> bool {
    w.change_scope.as_ref().is_none_or(|s| s.permits(path))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> Scope {
        Scope::from_request(
            &json!({"changeScope":{"trees":["src/ui","说明"],"files":["README.md"]}}),
        )
        .unwrap()
        .unwrap()
    }
    #[test]
    fn anchored_paths_only() {
        let s = policy();
        for p in [
            "src/ui/main.rs",
            r"src\ui\x.js",
            "说明/报告.md",
            "README.md",
        ] {
            assert!(s.permits(p), "{p}");
        }
        for p in [
            "src/ui",
            "SRC/ui/z",
            "src/ui2/x",
            "README.md/foo",
            "src/ui/a/.git/c",
            "src/ui/.env",
            "src/ui/../server",
            "src/ui//x",
            "src/ui/./x",
            "src/ui/a. ",
            "src/ui/NUL.log",
            "src/ui/COM1",
            "src/ui/file:data",
            "src/ui/a~1",
            "/src/ui/q",
            r"C:\src\ui\a",
            "src/ui/a\u{202e}x",
        ] {
            assert!(!s.permits(p), "{p}");
        }
        for v in [
            json!({}),
            json!({"trees":["."]}),
            json!({"trees":["src","SRC"]}),
            json!({"file":["foo"]}),
            json!(null),
        ] {
            assert!(Scope::from_request(&json!({"changeScope":v})).is_err());
        }
    }
    #[test]
    fn patch_checks_source_destination_and_all_files() {
        let s = policy();
        let assess = |body: &str| s.assess(&format!("*** Begin Patch\n{body}\n*** End Patch"));
        assert_eq!(
            assess("*** Add File: src/ui/a\n+*** Add File: outside")["state"],
            "inside"
        );
        assert_eq!(
            assess("*** Update File: src/ui/a\n*** Move to: server/a\n@@\n-a\n+b")["state"],
            "outside"
        );
        assert_eq!(
            assess("*** Update File: server/a\n*** Move to: src/ui/b")["state"],
            "outside"
        );
        assert_eq!(
            assess("*** Add File: src/ui/a\n+ok\n*** Delete File: other")["outside"],
            1
        );
        for body in [
            "*** Add File: ../x",
            "*** Add File: src/ui/a\n *** Delete File: x",
            "*** Move to: x",
            "*** Update File: src/ui/a\n*** Environment: other",
            "*** Add File: src/ui/a\n*** Add File: src/ui/a",
            "",
        ] {
            assert_eq!(assess(body)["state"], "unverified");
        }
    }
}
