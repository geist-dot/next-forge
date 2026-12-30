//! The host, never the candidate, selects the interpreter and toolchain.
//! The runner and both QA modules are compiled into the trusted package.
use super::*;
use std::{
    io::Write,
    os::windows::{fs::MetadataExt, io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::JobObjects::*,
};

pub(super) const PLAN: &str = "forge-offline-v1";
const RUNNER: &str = include_str!("../../../qa/verification/runner.py");
const ENTRY: &str = include_str!("../../../../next-native-isolated/qa/run_tests.py");
pub(super) const LIFE: &str = include_str!("../../../../next-native-isolated/qa/test_lifecycle.py");

pub(super) fn plain(path: &Path, directory: bool) -> Result<()> {
    ensure!(path.is_absolute(), "非本机绝对路径");
    for node in path.ancestors() {
        let meta = node
            .symlink_metadata()
            .with_context(|| format!("缺失 {}", node.display()))?;
        ensure!(
            meta.file_attributes() & 1024 == 0
                && if directory || node != path {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
            "有链接或类型异常 {}",
            node.display()
        );
    }
    Ok(())
}
pub(super) fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    plain(path, false)?;
    ensure!(path.metadata()?.len() <= max, "材料过大");
    Ok(fs::read(path)?)
}
pub(super) fn installed() -> Result<PathBuf> {
    #[cfg(test)]
    if TEST_ROOT.with_borrow(Option::is_some) {
        return Ok(root().join("fixture.json"));
    }
    Ok(env::current_exe()?.with_file_name(format!("{PLAN}.json")))
}
pub(super) fn installation() -> Result<(Value, Value)> {
    let bytes = read(&installed()?, 16384).context("本机未安装复验方案")?;
    let config: Value = serde_json::from_slice(&bytes)?;
    ensure!(config["id"] == PLAN, "复验方案配置不匹配");
    let plan = json!({"id":PLAN,"version":1,"configuration":hash(bytes),"runner":hash(RUNNER),
        "entry":hash(ENTRY),"lifecycle":hash(LIFE),"suite":"run_tests.py forge",
        "requiredChecks":hash(REQUIRED),"tools":config["tools"]});
    Ok((plan, config))
}

pub(super) fn local(p: &Path, project: &Path) -> Result<()> {
    let absolute = p.canonicalize()?;
    ensure!(
        !absolute.starts_with(project.canonicalize()?)
            && !absolute.starts_with(root().canonicalize()?),
        "可信安装不能在工程或 Forge 数据目录内"
    );
    Ok(())
}
pub(super) fn tools(config: &Value, project: &Path) -> Result<()> {
    let system = config["system"].as_object().context("缺系统安装路径")?;
    ensure!(system.contains_key("SystemRoot"), "缺 SystemRoot");
    for (key, val) in system {
        ensure!(
            matches!(
                key.as_str(),
                "SystemRoot"
                    | "ProgramFiles"
                    | "ProgramFiles(x86)"
                    | "ProgramW6432"
                    | "ProgramData"
            ),
            "不允许的环境项"
        );
        plain(Path::new(val.as_str().context("系统目录错误")?), true)?;
    }
    let registry = Path::new(text(config, "registry"));
    plain(registry, true).context("缺离线缓存")?;
    local(registry, project)?;
    for key in ["python", "cargo", "rustc", "rustdoc", "linker"] {
        let tool = &config["tools"][key];
        let path = Path::new(text(tool, "path"));
        ensure!(
            tool["sha256"] == hash(read(path, 512 << 20).with_context(|| format!("缺工具 {key}"))?),
            "复验工具 {key} 摘要不符"
        );
        local(path, project)?;
    }
    Ok(())
}

const LOCK: &str = "66dba21c07fb5a5a70b221e70ef536906dc4e73b7b116813759a1a2830448f3c";
const CARGO: &str = "ec55f44fe7c6bd249e888fd34a93c29e877deeba8deac3827a5ba0d4a8b19243";
const OBSERVER: &str = "754fde5741714809c417bfdae3827e0a28fe80ab9c864b1e7d4019c0b76bddfb";
pub(in crate::mission) fn inputs(files: &Value) -> Result<()> {
    let map = files.as_object().context("缺少受测清单")?;
    for k in map.keys() {
        let path = scope::relative(k).context("非安全相对路径")?.to_lowercase();
        ensure!(
            !path.split('/').any(|s| matches!(
                s,
                ".cargo" | "rust-toolchain" | "rust-toolchain.toml" | "build.rs"
            )) && ![".exe", ".com", ".dll", ".bat", ".cmd", ".pyd", ".pyc"]
                .iter()
                .any(|ext| path.ends_with(ext))
                && path != "cargo.toml",
            "不接受构建入口或可执行夹带：{k}"
        );
    }
    for (file, sha) in [
        (r"next-native-isolated\qa\run_tests.py", hash(ENTRY)),
        (r"next-native-isolated\qa\test_lifecycle.py", hash(LIFE)),
        (r"next-forge\Cargo.toml", CARGO.into()),
        (r"next-forge\Cargo.lock", LOCK.into()),
        (r"next-forge\observer\Cargo.toml", OBSERVER.into()),
        (
            r"next-forge\src\mission\verification\required.txt",
            hash(REQUIRED),
        ),
    ] {
        ensure!(files[file].is_string(), "复验缺少输入 {file}");
        ensure!(files[file] == sha, "受信入口、依赖或编译清单不符 {file}");
    }
    for file in [
        r"companion-rust\crates\runtime\src\prompts.rs",
        r"companion-rust\profiles\goal\Goal.txt",
        r"companion-rust\profiles\native-blocks.json",
        r"companion-rust\profiles\profiles.json",
        r"next-forge\src\lib.rs",
        r"next-forge\src\main.rs",
        r"next-forge\src\bin\forge.rs",
        r"next-forge\observer\src\lib.rs",
        r"next-forge\qa\io_relay.rs",
        r"next-forge\tests\archive.rs",
        r"next-forge\qa\verification\runner.py",
    ] {
        ensure!(files[file].is_string(), "复验缺少工程输入 {file}");
    }
    Ok(())
}

// A new engine can observe a live descendant even after the previous engine
// lost its process handle. Never adopt the old exit code or reuse its folder.
struct Job(HANDLE);
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Job {
    fn exclusive(attempt: &str) -> Result<Self> {
        let name: Vec<_> = format!("Local\\ForgeVerify-{attempt}\0")
            .encode_utf16()
            .collect();
        unsafe {
            let job = Self(CreateJobObjectW(std::ptr::null(), name.as_ptr()));
            let error = GetLastError();
            ensure!(
                !job.0.is_null() && error != ERROR_ALREADY_EXISTS,
                "复验进程仍在运行或无法核清：{attempt}"
            );
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            ensure!(
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of_val(&limits) as u32
                ) != 0,
                "无法建立复验进程租约"
            );
            Ok(job)
        }
    }
}

pub(super) fn for_work(m: &Mission, w: &Work) -> Result<(Value, Value)> {
    if m.verification["id"] == desk::PLAN {
        ensure!(
            m.team.is_some() && w.mode == "copy" && m.review,
            "受管题目复验范围已改变"
        );
        desk::installation(Path::new(&w.project))
    } else {
        installation()
    }
}

pub(super) fn launch(c: &Connection, m: &Mission, w: &Work, ticket: &Value) -> Result<Value> {
    let (plan, config) = for_work(m, w)?;
    ensure!(
        m.verification == plan,
        "本机复验方案已换版，请恢复创建时的受信安装"
    );
    let project = Path::new(&w.project);
    let desk_check = plan["id"] == desk::PLAN;
    if !desk_check {
        tools(&config, project)?;
    }
    let seal = Path::new(&w.published);
    ensure!(
        seal.parent() == Some(root().join("deliveries").join(&w.id).as_path()),
        "封存路径越界"
    );
    let manifest: Value = serde_json::from_slice(&read(&seal.join("MANIFEST.json"), 64 << 20)?)?;
    let files = &manifest["files"];
    ensure!(hash(files.to_string()) == w.digest, "候选文件摘要已过期");
    if desk_check {
        desk::inputs(&plan, files)?;
    } else {
        inputs(files)?;
    }
    let mut previous = vec![];
    for row in c
        .prepare("SELECT id FROM verification_runs WHERE mission=? AND id<>?")?
        .query_map(params![m.id, m.attempt], |r| r.get::<_, String>(0))?
    {
        let old = row?;
        let path = folder(&old)?;
        Job::exclusive(&old)?;
        previous.push(path);
    }
    execute(c, m, ticket, &config, seal, files, &previous, None)
}

// The only non-sealed caller is the opt-in synthetic recheck path.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    c: &Connection,
    m: &Mission,
    ticket: &Value,
    config: &Value,
    seal: &Path,
    files: &Value,
    previous: &[PathBuf],
    guest: Option<&Work>,
) -> Result<Value> {
    let desk_check = m.verification["id"] == desk::PLAN;
    let attempt = text(ticket, "attempt");
    let base = folder(attempt)?;
    let parent = base.parent().unwrap();
    fs::create_dir_all(parent)?;
    plain(parent, true)?;
    fs::create_dir(&base)?;
    let job = Job::exclusive(attempt)?;
    let entry = if desk_check { desk::TEMPLATE } else { ENTRY };
    let payload = json!({"ticket":ticket,"config":config,"seal":seal,"files":files,
      "base":base,"previous":previous,"run_tests":entry,"test_lifecycle":LIFE});
    let mut cmd = Command::new(text(&config["tools"]["python"], "path"));
    let log = fs::File::create_new(base.join("driver.log"))?;
    let runner = if desk_check { desk::RUNNER } else { RUNNER };
    cmd.args(["-I", "-S", "-B", "-X", "utf8", "-c", runner])
        .current_dir(&base)
        .env_clear()
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log);
    for (k, v) in config["system"].as_object().unwrap() {
        cmd.env(k, v.as_str().unwrap());
    }
    let system = Path::new(text(&config["system"], "SystemRoot"));
    cmd.env("WINDIR", system)
        .env("COMSPEC", system.join("System32/cmd.exe"))
        .env("PATH", system.join("System32"))
        .env("USERPROFILE", &base)
        .env("TEMP", &base)
        .env("TMP", &base);
    // Recheck after tool discovery, before any executable receives input.
    let latest = load(c, &m.id)?;
    if let Some(entrant) = guest {
        super::entry::current(c, &latest, entrant, ticket)?;
    } else {
        ensure!(
            latest.phase == "verifying" && latest.attempt == m.attempt && !store::paused(c)?,
            "启动前已暂停或换版"
        );
    }
    let mut child = cmd.spawn().context("无法启动受信解释器")?;
    if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
        let _ = child.kill();
        let _ = child.wait();
        bail!("无法绑定复验进程树")
    }
    let start = Instant::now();
    let pid = child.id();
    let mut pipe = child.stdin.take().context("无法建立复验输入")?;
    let sent = std::thread::spawn(move || pipe.write_all(payload.to_string().as_bytes()));
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(if guest.is_some() { 90 } else { 3600 }) {
            drop(job);
            let _ = child.wait();
            return Ok(
                json!({"state":"unknown","reason":"复验超时，已关闭进程租约，重验前核对残留","pid":pid}),
            );
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    drop(job);
    let exit = status.code().context("复验退出结果未知")?;
    if let Ok(bytes) = read(&base.join("problem.json"), 16384) {
        let v: Value = serde_json::from_slice(&bytes)?;
        return Ok(json!({"state":"unavailable","exit":exit,"pid":pid,
            "reason":clean(&format!("受管复验不可用：{}",text(&v,"why")))}));
    }
    if !matches!(sent.join(), Ok(Ok(()))) || !base.join("run.json").is_file() {
        return Ok(json!({"state":"unknown","exit":exit,"pid":pid,
            "reason":"启动器中断或无结束凭据；请核对 driver.log、进程与清理登记"}));
    }
    let receipt = if guest.is_some() {
        super::evidence::audit_entry(ticket, exit, seal)?
    } else {
        super::evidence::audit(ticket, exit, seal)?
    };
    Ok(
        json!({"state":receipt["state"],"reason":receipt["reason"],"receipt":receipt,"exit":exit,"pid":pid}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_forge_layout_and_trusted_entry_are_required() -> Result<()> {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = json!({});
        for path in [
            r"next-native-isolated\qa\run_tests.py",
            r"next-native-isolated\qa\test_lifecycle.py",
            r"next-forge\Cargo.toml",
            r"next-forge\Cargo.lock",
            r"next-forge\observer\Cargo.toml",
            r"next-forge\src\mission\verification\required.txt",
            r"companion-rust\crates\runtime\src\prompts.rs",
            r"companion-rust\profiles\goal\Goal.txt",
            r"companion-rust\profiles\native-blocks.json",
            r"companion-rust\profiles\profiles.json",
            r"next-forge\src\lib.rs",
            r"next-forge\src\main.rs",
            r"next-forge\src\bin\forge.rs",
            r"next-forge\observer\src\lib.rs",
            r"next-forge\qa\io_relay.rs",
            r"next-forge\tests\archive.rs",
            r"next-forge\qa\verification\runner.py",
        ] {
            files[path] = json!(hash(fs::read(project.join(path))?));
        }
        inputs(&files)?;
        for key in files.as_object().unwrap().keys() {
            let mut missing = files.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(inputs(&missing).is_err(), "{key}");
        }
        let mut replaced = files.clone();
        replaced[r"next-forge\src\mission\verification\required.txt"] = json!(hash("substitute"));
        assert!(inputs(&replaced).is_err());
        files[r"next-native-isolated\qa\test_lifecycle.py"] = json!(hash("replacement"));
        assert!(inputs(&files).is_err());
        Ok(())
    }
    #[test]
    fn live_job_is_not_reclaimed_and_incomplete_tools_do_not_resolve_from_path() -> Result<()> {
        let attempt = id();
        let job = Job::exclusive(&attempt)?;
        assert!(Job::exclusive(&attempt).is_err());
        drop(job);
        Job::exclusive(&attempt)?;
        let project = env::temp_dir().join(id());
        fs::create_dir(&project)?;
        let dir = env::temp_dir().join(id());
        fs::create_dir(&dir)?;
        TEST_ROOT.set(Some(dir));
        let mut config = json!({"system":{"SystemRoot":env::temp_dir()},"registry":env::temp_dir(),"tools":{
            "python":{"path":"python.exe","sha256":hash("missing")}}});
        assert!(
            tools(&config, &project)
                .unwrap_err()
                .to_string()
                .contains("python")
        );
        config["system"]["PATH"] = json!(project);
        assert!(
            tools(&config, &project)
                .unwrap_err()
                .to_string()
                .contains("环境")
        );
        Ok(())
    }
}
