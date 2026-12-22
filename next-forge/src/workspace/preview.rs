//! Targeted review for a path already compared by the local operator.
//! Content stays out of the journal, advisor interface and merge tokens.
use super::*;
use rusqlite::Connection;
const CAP: u64 = 2 * 1024 * 1024;
enum FileView {
    Missing,
    Opaque,
    Text(String),
}
fn read(base: &Path, name: &str, expected: &Value) -> Result<FileView> {
    let p = deploy::checked_target(base, name, false)?;
    if expected.is_null() {
        ensure!(
            fs::symlink_metadata(&p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "文件已出现，请重新核对"
        );
        return Ok(FileView::Missing);
    }
    let meta = safe_file(&p)?;
    ensure!(meta.is_file(), "只能查看普通文件");
    if meta.len() > CAP {
        return Ok(FileView::Opaque);
    }
    let mut bytes = Vec::new();
    fs::File::open(&p)?.take(CAP + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= CAP && hash(&bytes) == *expected,
        "文件已变化，请重新核对"
    );
    Ok(match String::from_utf8(bytes) {
        Ok(s) if !s.contains('\0') => FileView::Text(s),
        _ => FileView::Opaque,
    })
}
fn first(a: &FileView, b: &FileView) -> usize {
    match (a, b) {
        (FileView::Text(x), FileView::Text(y)) => x
            .split_inclusive('\n')
            .zip(y.split_inclusive('\n'))
            .take_while(|(a, b)| a == b)
            .count(),
        _ => 0,
    }
}
fn excerpt(view: &FileView, start: usize) -> Value {
    match view {
        FileView::Missing => json!({"state":"absent"}),
        FileView::Opaque => json!({"state":"unavailable"}),
        FileView::Text(s) => {
            let mut lines = s.split_inclusive('\n').skip(start);
            let mut visible = String::new();
            let mut clipped = false;
            for line in lines.by_ref().take(10) {
                let l = line.trim_end_matches(['\n', '\r']);
                clipped |= l.len() > 512;
                visible.push_str(&clip(&clean(l), 512));
                visible.push('\n');
            }
            json!({"state":"text","excerpt":visible,"partial":start>0||clipped||lines.next().is_some()})
        }
    }
}
pub fn inspect(c: &Connection, q: &Value) -> Result<Value> {
    let w = store::load(c, text(q, "id"))?;
    ensure!(
        w.mode == "copy" && w.rev == q["rev"] && w.status == "done" && !w.digest.is_empty(),
        "当前轮次无法查看文件对照"
    );
    ensure!(source(&w.project)? == w.project, "原项目位置已改变");
    let name = text(q, "path");
    ensure!(
        q.get("original").is_some() && q.get("copy").is_some() && q["original"] != q["copy"],
        "需要两边不同的文件摘要"
    );
    let a = read(Path::new(&w.project), name, &q["original"])?;
    let b = read(Path::new(&w.path), name, &q["copy"])?;
    let first = first(&a, &b);
    let start = first.saturating_sub(2);
    Ok(
        json!({"path":name,"line":first+1,"from":start+1,"original":excerpt(&a,start),"copy":excerpt(&b,start)}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_excerpt_and_preserve_line_endings() {
        let a = FileView::Text("a\nb\n".into());
        let b = FileView::Text("a\nb\r\n".into());
        assert_eq!(first(&a, &b), 1);
        let c = FileView::Text("密码\npassword=hidden\n".repeat(25));
        let v = excerpt(&c, 0);
        assert_eq!(v["partial"], true);
        assert!(!text(&v, "excerpt").contains("hidden"));
        assert_eq!(text(&v, "excerpt").lines().count(), 10);
    }
}
