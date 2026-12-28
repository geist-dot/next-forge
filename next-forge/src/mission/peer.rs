//! External text is stored as data. Never write to a project or execute it.
use super::*;
use std::{
    io::{ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const MAX: usize = 128 * 1024;
const INDEX: &str = "PEER.json";

fn key(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn filename(s: &str) -> Result<()> {
    ensure!(
        s.len() <= 128
            && !s.contains(['/', '\\'])
            && !s.starts_with('.')
            && scope::relative(s).as_deref() == Some(s)
            && !s.eq_ignore_ascii_case(INDEX)
            && !s.eq_ignore_ascii_case("MANIFEST.json"),
        "请指定单个安全文件名，最长 128 字节"
    );
    let ext = s
        .rsplit_once('.')
        .map_or("", |(_, ext)| ext)
        .to_ascii_lowercase();
    ensure!(
        matches!(
            ext.as_str(),
            "md" | "txt"
                | "rst"
                | "csv"
                | "tsv"
                | "json"
                | "jsonl"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "html"
                | "css"
                | "sql"
                | "diff"
                | "patch"
                | "rs"
                | "py"
                | "js"
                | "ts"
                | "jsx"
                | "tsx"
                | "c"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "java"
                | "go"
                | "swift"
                | "kt"
                | "dart"
                | "rb"
                | "lua"
                | "vue"
                | "svelte"
        ),
        "外部成果限文本、数据或代码样例，其他类型请以 .txt 提交"
    );
    Ok(())
}

// Hold each validated directory without delete sharing until all operations
// below it finish. Never follow an existing junction or create nested parents
// in one unchecked create_dir_all call.
struct Folder {
    path: PathBuf,
    handles: Vec<fs::File>,
}
impl Folder {
    fn base(base: &Path) -> Result<Self> {
        ensure!(base.is_absolute(), "数据目录须为绝对路径");
        let mut folder = Self {
            path: base.to_owned(),
            handles: vec![],
        };
        folder.lock()?;
        Ok(folder)
    }
    fn lock(&mut self) -> Result<()> {
        let handle = fs::OpenOptions::new()
            .read(true)
            // Allow creating and renaming entries while keeping this directory
            // itself pinned (no FILE_SHARE_DELETE).
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        let meta = handle.metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "外部成果路径含链接、联接或非目录"
        );
        self.handles.push(handle);
        Ok(())
    }
    fn enter(&mut self, name: &str, create: bool) -> Result<()> {
        self.path.push(name);
        if create
            && let Err(e) = fs::create_dir(&self.path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        self.lock()
    }
    fn versions(base: &Path, mission: &str, create: bool) -> Result<Self> {
        ensure!(key(mission), "委托编号无效");
        let mut folder = Self::base(base)?;
        for part in ["missions", mission, "versions"] {
            folder.enter(part, create)?;
        }
        Ok(folder)
    }
}

fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (1..=MAX as u64).contains(&meta.len()),
        "外部文件类型或大小已变化"
    );
    let mut data = Vec::with_capacity(meta.len() as usize);
    f.take(MAX as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == meta.len() && std::str::from_utf8(&data).is_ok() && !data.contains(&0),
        "成果必须为完整 UTF-8 文本"
    );
    Ok(data)
}
pub(super) fn submit(m: &Mission, q: &Value) -> Result<Value> {
    submit_at(&root(), m, q)
}
fn submit_at(base: &Path, m: &Mission, q: &Value) -> Result<Value> {
    ensure!(m.peer, "本委托没有外部交付");
    let name = text(q, "name");
    filename(name)?;
    let body = text(q, "text").as_bytes();
    ensure!(
        (1..=MAX).contains(&body.len()) && !body.contains(&0),
        "请提交 1 至 131072 字节 UTF-8 文本，不能含空字符"
    );
    let version = id();
    let mut folder = Folder::versions(base, &m.id, true)?;
    fs::create_dir(folder.path.join(&version))?;
    folder.enter(&version, false)?;
    let path = folder.path.join(name);
    write_new(&path, body)?;
    ensure!(read_file(&path)? == body, "存档后内容不一致");
    Ok(json!({"name":name,"version":version,"path":path,"sha256":hash(body),"bytes":body.len()}))
}

fn source(base: &Path, m: &Mission) -> Result<Option<Vec<u8>>> {
    if !m.peer {
        ensure!(m.submission.is_null(), "未启用协作却存在外部成果");
        return Ok(None);
    }
    let s = &m.submission;
    let version = text(s, "version");
    let name = text(s, "name");
    ensure!(key(version), "尚未收到有效的外部版本");
    filename(name)?;
    let mut folder = Folder::versions(base, &m.id, false)?;
    folder.enter(version, false)?;
    let path = folder.path.join(name);
    ensure!(s["path"] == json!(path), "外部成果路径与登记版本不符");
    let data = read_file(&path)?;
    ensure!(
        s["bytes"] == data.len() && s["sha256"] == hash(&data),
        "外部成果已变化，请重新提交并复核"
    );
    Ok(Some(data))
}
pub(super) fn read_text(m: &Mission) -> Result<String> {
    String::from_utf8(source(&root(), m)?.context("交付材料缺失")?).context("成果文本损坏")
}
pub(super) fn attach(m: &Mission, w: &Work) -> Result<()> {
    attachment(&root(), m, w, true)
}
pub(super) fn verify_attached(m: &Mission, w: &Work) -> Result<()> {
    attachment(&root(), m, w, false)
}
// Watch the validated versions tree, including replacement of the selected
// version directory. Never take a watch path from submission["path"].
pub(super) fn versions_dir(m: &Mission) -> Result<PathBuf> {
    Ok(Folder::versions(&root(), &m.id, false)?.path)
}
fn publish(dir: &Path, name: &str, data: &[u8], index: &[u8]) -> Result<()> {
    let tmp = dir.join(format!(".peer-{}", id()));
    fs::create_dir(&tmp)?;
    {
        let _guard = Folder::base(&tmp)?;
        write_new(&tmp.join(name), data)?;
        write_new(&tmp.join(INDEX), index)?;
    }
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    // Do not replace a target that appeared while we were writing.
    if unsafe {
        MoveFileExW(
            wide(&tmp).as_ptr(),
            wide(&dir.join("peer")).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
fn attachment(base: &Path, m: &Mission, w: &Work, create: bool) -> Result<()> {
    let Some(data) = source(base, m)? else {
        return Ok(());
    };
    ensure!(
        key(&w.id) && w.id == m.lead && w.mission == m.id && w.candidate_seq > 0,
        "外部成果与候选工作不匹配"
    );
    let folder_name = Path::new(&w.published)
        .file_name()
        .and_then(|p| p.to_str())
        .context("未封存候选")?;
    ensure!(
        folder_name.starts_with(&format!("r{}-", w.rev))
            && scope::relative(folder_name).as_deref() == Some(folder_name),
        "封存路径不匹配"
    );
    let mut folder = Folder::base(base)?;
    for part in ["deliveries", w.id.as_str()] {
        folder.enter(part, false)?;
    }
    ensure!(
        folder.path.join(folder_name).as_os_str() == Path::new(&w.published).as_os_str(),
        "候选不在此工作的交付目录"
    );
    folder.enter(folder_name, false)?;
    let s = &m.submission;
    let name = text(s, "name");
    let index = serde_json::to_vec_pretty(&json!({"schema":1,"mission":m.id,"work":w.id,
        "rev":w.rev,"candidate":w.candidate_seq,"digest":w.digest,
        "version":s["version"],"name":name,"sha256":s["sha256"],"bytes":s["bytes"]}))?;
    if create && let Err(e) = folder.path.join("peer").symlink_metadata() {
        if e.kind() != ErrorKind::NotFound {
            return Err(e.into());
        }
        publish(&folder.path, name, &data, &index)?;
    }
    folder.enter("peer", false)?;
    let mut count = 0;
    for item in fs::read_dir(&folder.path)? {
        let file = item?.file_name();
        ensure!(file == name || file == INDEX, "候选附件存在未登记文件");
        count += 1;
    }
    ensure!(
        count == 2
            && read_file(&folder.path.join(INDEX))? == index
            && read_file(&folder.path.join(name))? == data,
        "候选附件与当前版本不一致，不允许覆盖"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_name_and_size_are_checked_before_creating_an_archive() {
        for s in [
            "",
            "../escape.md",
            "a/b.txt",
            r"a\b.md",
            "a:bad.txt",
            "AUX.md",
            "NUL.json",
            "PEER.JSON",
            "manifest.json",
            "app.exe",
            "hidden.md.",
            "a\u{202e}.txt",
        ] {
            assert!(filename(s).is_err(), "{s}");
        }
        assert!(filename("回放样例.rs").is_ok());
        let base = env::temp_dir().join(id());
        let mut m = Mission {
            id: id(),
            ..Mission::default()
        };
        assert!(source(&base, &m).unwrap().is_none());
        assert!(submit_at(&base, &m, &json!({"name":"a.md","text":"x"})).is_err());
        m.peer = true;
        assert!(source(&base, &m).is_err());
        for s in ["".to_owned(), "x\0".to_owned(), "x".repeat(MAX + 1)] {
            assert!(submit_at(&base, &m, &json!({"name":"a.md","text":s})).is_err());
        }
        assert!(!base.exists());
    }
    #[test]
    fn versions_are_immutable_and_candidate_attachment_is_exact() -> Result<()> {
        let base = env::temp_dir().join(format!("forge-peer-{}", id()));
        fs::create_dir(&base)?;
        let mut m = Mission {
            id: id(),
            lead: id(),
            peer: true,
            ..Mission::default()
        };
        let package = base.join("deliveries").join(&m.lead).join("r2-case");
        fs::create_dir_all(package.join("project"))?;
        write_new(&package.join("MANIFEST.json"), b"original")?;
        let mut w = Work {
            id: m.lead.clone(),
            mission: m.id.clone(),
            rev: 2,
            candidate_seq: 42,
            published: package.display().to_string(),
            digest: hash("project"),
            ..Work::default()
        };
        let q = json!({"name":"case.md","text":"测试样例\r\n"});
        let first = submit_at(&base, &m, &q)?;
        m.submission = first.clone();
        assert!(attachment(&base, &m, &w, false).is_err());
        attachment(&base, &m, &w, true)?;
        attachment(&base, &m, &w, true)?;
        attachment(&base, &m, &w, false)?;
        let peer = package.join("peer");
        assert_eq!(fs::read_to_string(peer.join("case.md"))?, text(&q, "text"));
        assert_eq!(fs::read(package.join("MANIFEST.json"))?, b"original");
        assert!(fs::read_dir(package.join("project"))?.next().is_none());
        w.candidate_seq += 1;
        assert!(attachment(&base, &m, &w, true).is_err());
        w.candidate_seq -= 1;
        let second = submit_at(&base, &m, &q)?;
        assert_ne!(first["version"], second["version"]);
        m.submission = second.clone();
        assert!(attachment(&base, &m, &w, false).is_err());
        m.submission["path"] = first["path"].clone();
        assert!(source(&base, &m).is_err());
        m.submission = first.clone();
        attachment(&base, &m, &w, false)?;
        fs::write(peer.join("case.md"), b"changed")?;
        assert!(attachment(&base, &m, &w, true).is_err());
        assert_eq!(fs::read(peer.join("case.md"))?, b"changed");
        fs::write(text(&first, "path"), b"damaged")?;
        assert!(source(&base, &m).is_err());
        for v in [&first, &second] {
            let path = Path::new(text(v, "path"));
            fs::remove_file(path)?;
            fs::remove_dir(path.parent().unwrap())?;
        }
        fs::remove_file(peer.join("case.md"))?;
        fs::remove_file(peer.join(INDEX))?;
        fs::remove_file(package.join("MANIFEST.json"))?;
        let mission = base.join("missions").join(&m.id);
        for d in [
            peer,
            package.join("project"),
            package,
            base.join("deliveries").join(&w.id),
            base.join("deliveries"),
            mission.join("versions"),
            mission,
            base.join("missions"),
            base,
        ] {
            fs::remove_dir(d)?;
        }
        Ok(())
    }
}
