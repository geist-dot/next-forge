//! Optional local compatibility test. This adapter does not touch the user's Codex account.
use super::*;
use next_native::archive;
use std::{
    io::{BufWriter, Read},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub(super) fn request(dir: &Path, exe: &Path, port: u16, work: &Assignment) -> Result<Vec<u8>> {
    require(
        exe.is_absolute() && exe.is_file() && port > 0,
        "expected absolute CLI path and local port",
    )?;
    let root = fs::canonicalize(dir)?.join(format!("revision-{}", work.revision()));
    fs::create_dir(&root)?;
    let home = root.join("home");
    let workspace = root.join("project");
    fs::create_dir(&home)?;
    fs::create_dir(&workspace)?;
    let prompt = format!(
        "NEXT revision={}\n{}\n{}\n仅给出公开计划，无需使用任何工具。",
        work.revision(),
        work.goal(),
        work.instruction()
    );
    fresh_file(&root.join("submitted.txt"), prompt.as_bytes())?;
    let provider = format!(
        "model_providers.nextlocal={{name='LocalFixture',base_url='http://127.0.0.1:{port}/v1',wire_api='responses',requires_openai_auth=false,request_max_retries=0,stream_max_retries=0}}"
    );
    let answer = root.join("result.txt");
    let mut cmd = Command::new(exe);
    cmd.env_clear();
    for name in [
        "SystemRoot",
        "WINDIR",
        "PATH",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    for name in [
        "CODEX_HOME",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        cmd.env(name, &home);
    }
    cmd.env("NO_PROXY", "127.0.0.1,localhost")
        .env("CODEX_DISABLE_UPDATE_CHECK", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.current_dir(&workspace)
        .args([
            "exec",
            "--ephemeral",
            "--ignore-rules",
            "--ignore-user-config",
            "--skip-git-repo-check",
            "--json",
            "--color",
            "never",
            "--sandbox",
            "read-only",
            "--model",
            "gpt-5.4",
            "-c",
            "model_provider='nextlocal'",
            "-c",
            &provider,
            "-c",
            "analytics.enabled=false",
            "-c",
            "feedback.enabled=false",
            "-c",
            "check_for_update_on_startup=false",
            "-c",
            "web_search='disabled'",
            "-o",
        ])
        .arg(&answer)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create_new(root.join("diagnostics.txt"))?);
    let mut events = BufWriter::new(File::create_new(root.join("public.nx"))?);
    let mut child = cmd.spawn()?;
    let raw = child.stdout.take().unwrap();
    let archive = thread::spawn(move || {
        let c = archive::capture(raw, &mut events, 4, 8 * 1024 * 1024)?;
        events.get_ref().sync_all()?;
        Ok::<_, io::Error>(c)
    });
    let clock = Instant::now();
    let sent = child.stdin.take().unwrap().write_all(prompt.as_bytes());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if sent.is_err() || clock.elapsed() > Duration::from_secs(40) {
            let _ = child.kill();
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let c = archive.join().map_err(|_| "archive failed")??;
    sent?;
    require(
        status.success() && c.bytes > 0,
        "local CLI failed, see diagnostics",
    )?;
    let mut data = Vec::new();
    File::open(answer)?.take(16385).read_to_end(&mut data)?;
    require(
        !data.is_empty() && data.len() <= 16384,
        "unexpected plan length",
    )?;
    Ok(data)
}
