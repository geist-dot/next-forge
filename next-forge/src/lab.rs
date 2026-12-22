//! A local Responses fixture. Only a loopback port, an isolated CLI home and synthetic tool requests.
use crate::*;
use anyhow::bail;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use store::{Work, db, record};
pub struct Lab(Arc<AtomicBool>);
impl Drop for Lab {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub fn configure(cmd: &mut Command, w: &Work, dev: &str) -> Result<Lab> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let profile = w.dir().join("user");
    let home = profile.join(".codex");
    let sys = env::var("SystemRoot")?;
    for p in ["", "app", "local", "tmp", ".codex"] {
        fs::create_dir_all(profile.join(p))?;
    }
    let path = env::join_paths([
        PathBuf::from(&sys).join("System32"),
        PathBuf::from(&sys),
        PathBuf::from(&sys).join("System32/WindowsPowerShell/v1.0"),
    ])?;
    cmd.env_clear()
        .env("PATH", path)
        .env("SystemRoot", &sys)
        .env("WINDIR", &sys)
        .env("COMSPEC", format!(r"{sys}\System32\cmd.exe"))
        .env("USERPROFILE", &profile)
        .env("HOME", &profile)
        .env("APPDATA", profile.join("app"))
        .env("LOCALAPPDATA", profile.join("local"))
        .env("TEMP", profile.join("tmp"))
        .env("TMP", profile.join("tmp"))
        .env("CODEX_HOME", &home)
        .env("CODEX_DISABLE_TELEMETRY", "1")
        .env("CODEX_DISABLE_UPDATE_CHECK", "1")
        .env("NO_PROXY", "127.0.0.1,localhost");
    for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(k, "http://127.0.0.1:1");
    }
    let segment = id();
    fs::write(
        home.join("config.toml"),
        format!(
            r#"model_provider="fixture"
check_for_update_on_startup=false
cli_auth_credentials_store="file"
[windows]
sandbox="unelevated"
[analytics]
enabled=false
[feedback]
enabled=false
[model_providers.fixture]
name="Forge local fixture"
base_url="http://127.0.0.1:{port}/{segment}/v1"
wire_api="responses"
"#
        ),
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let dev = dev.to_owned();
    let w = w.clone();
    thread::spawn(move || {
        let mut n = 0;
        while !flag.load(Ordering::Acquire) {
            if let Ok((s, _)) = listener.accept() {
                n += 1;
                let (w, dev, seg) = (w.clone(), dev.clone(), segment.clone());
                thread::spawn(move || {
                    let _ = serve(s, &w, &dev, &seg, n);
                });
            } else {
                thread::sleep(Duration::from_millis(15))
            }
        }
    });
    Ok(Lab(stop))
}
fn serve(mut stream: TcpStream, w: &Work, dev: &str, seg: &str, n: usize) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    let mut r = BufReader::new(&stream);
    let mut h = String::new();
    r.read_line(&mut h)?;
    if !h.starts_with(&format!("POST /{seg}/v1/responses ")) {
        bail!("unexpected path")
    }
    let mut len = 0;
    loop {
        h.clear();
        if r.read_line(&mut h)? == 0 {
            bail!("eof")
        }
        if h.trim().is_empty() {
            break;
        }
        if let Some(s) = h.to_lowercase().strip_prefix("content-length:") {
            len = s.trim().parse::<usize>()?;
        }
    }
    ensure!(len > 0 && len < 16_000_000, "payload");
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let data: Value = serde_json::from_slice(&buf)?;
    let input = data["input"].as_array().context("input")?;
    let seen = |needle: &str| {
        input.iter().any(|m| {
            m["content"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| text(x, "text").contains(needle)))
        })
    };
    let marker = format!("forge_{}_{}", w.id, w.rev);
    let plan_id = format!("{marker}_plan");
    let patch_id = format!("{marker}_patch");
    let command_id = format!("{marker}_exec");
    let streaming = env::var("NEXT_FORGE_LAB_STREAM").unwrap_or_default();
    let probe = env::var("NEXT_FORGE_LAB_COMMAND").as_deref() == Ok("1")
        || matches!(streaming.as_str(), "burst" | "quota");
    let executed = input
        .iter()
        .any(|v| text(v, "call_id") == command_id && text(v, "type").ends_with("output"));
    let plan = input
        .iter()
        .any(|v| text(v, "call_id") == plan_id && text(v, "type").ends_with("output"));
    let patch = input
        .iter()
        .any(|v| text(v, "call_id") == patch_id && text(v, "type").ends_with("output"));
    let req = json!({"request":n,"mode":"仅本地合成服务","bodySha256":hash(&buf),"bytes":len,"goalPresent":seen(&w.goal),"taskPresent":seen(&w.prompt),"developerPresent":seen(dev)||text(&data,"instructions").contains(dev),"planResult":plan,"planAccepted":input.iter().any(|v|text(v,"call_id")==plan_id&&v.to_string().contains("published")),"patchResult":patch,"items":input.len()});
    record(&db()?, w, "request.observed", req)?;
    let response = format!("resp_{marker}_{n}");
    // Write headers before starting SSE.

    stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n")?;
    let mut emit = |v: Value| -> Result<()> {
        writeln!(stream, "data: {v}\n")?;
        stream.flush()?;
        Ok(())
    };
    emit(json!({"type":"response.created","response":{"id":response}}))?;
    let item = if !plan && !patch && n <= 4 {
        thread::sleep(Duration::from_millis(1400));
        json!({"type":"function_call","name":"forge_publish_plan","id":format!("fc{n}"),"call_id":plan_id,"status":"completed","arguments":json!({"plan":"核对桌面演示目标，记录联机挂起是否必要这一待核实前提。下一步生成一份检查记录。"}).to_string()})
    } else if probe && !executed && n <= 4 {
        thread::sleep(Duration::from_millis(350));
        let command = match streaming.as_str() {
            "burst" => {
                r#"Write-Output 'FORGE_STREAM_START'; $line='x'*8192; for($i=0;$i -lt 512;$i++){Write-Output $line; if($i%4 -eq 0){Start-Sleep -Milliseconds 8}}; Write-Output 'FORGE_STREAM_END'"#
            }
            "quota" => {
                r#"Write-Output 'FORGE_STREAM_START'; $line='q'*8192; for($i=0;$i -lt 12288;$i++){Write-Output $line; if($i%16 -eq 0){Start-Sleep -Milliseconds 8}}; Write-Output 'FORGE_STREAM_END'"#
            }
            _ => "echo FORGE_EXIT_TEST; exit 7",
        };
        json!({"type":"function_call","name":"exec_command","id":format!("fc{n}"),"call_id":command_id,"status":"completed","arguments":json!({"cmd":command,"yield_time_ms":if streaming.is_empty(){3000}else{30000}}).to_string()})
    } else if !patch && n <= 6 {
        thread::sleep(Duration::from_millis(3400));
        json!({"type":"custom_tool_call","name":"apply_patch","status":"completed","call_id":patch_id,"id":format!("ctc{n}"),"input":format!("*** Begin Patch\n*** Add File: checkpoint-{}.md\n+# 桌面演示 · 核验 {}\n+\n+演练产物。联机挂起尚无需求依据，不能直接作为前置条件。\n*** End Patch",w.rev,w.rev)})
    } else {
        thread::sleep(Duration::from_millis(1200));
        json!({"id":format!("msg{n}"),"type":"message","role":"assistant","content":[{"type":"output_text","text":"本地演练到达终点。请在文件栏核对实际变更，并在请求记录里检查目标和方案。回复来自固定脚本，未调用真实模型。"}]})
    };
    emit(json!({"type":"response.output_item.done","item":item}))?;
    emit(
        json!({"type":"response.completed","response":{"id":response,"status":"completed","output":[]}}),
    )
}
use anyhow::Context;

// The Windows sandbox stages a full CLI binary in each private lab home.
// Only release the specific temporary copy after its Job has closed.
pub fn reclaim(w: &Work) {
    if w.mode != "lab" || w.id.len() != 32 || !w.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    if let Ok(Some(bytes)) = reclaim_inner(w) {
        let _ = db().and_then(|c| {
            record(
                &c,
                w,
                "lab.reclaimed",
                json!({"bytes":bytes,"instance":w.instance}),
            )
        });
    }
}
fn reclaim_inner(w: &Work) -> Result<Option<u64>> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TEMPORARY,
    };
    let mut path = root();
    for part in ["work", &w.id, "user", ".codex", ".sandbox-bin", "codex.exe"] {
        path.push(part);
        if path.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(None);
        }
    }
    let staged = path.symlink_metadata()?;
    if !staged.is_file() || staged.file_attributes() & FILE_ATTRIBUTE_TEMPORARY == 0 {
        return Ok(None);
    }
    let binary = codex()?;
    if path.canonicalize()? == binary.canonicalize()? {
        return Ok(None);
    }
    let bytes = staged.len();
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut copy = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)?;
        let mut original = fs::File::open(binary)?;
        if bytes == 0 || bytes != original.metadata()?.len() || copy.metadata()?.len() != bytes {
            return Ok(None);
        }
        let mut a = vec![0; 256 * 1024];
        let mut b = vec![0; 256 * 1024];
        let mut rest = bytes;
        while rest > 0 {
            let n = (rest as usize).min(a.len());
            copy.read_exact(&mut a[..n])?;
            original.read_exact(&mut b[..n])?;
            if a[..n] != b[..n] {
                return Ok(None);
            }
            rest -= n as u64;
        }
    }
    fs::remove_file(&path)?;
    Ok(Some(bytes))
}
