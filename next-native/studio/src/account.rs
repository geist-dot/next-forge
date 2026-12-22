//! Local personal application. Only the SIWC grant can reach the Responses endpoint.
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;
const AUTH: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com/v1";
const PERM: &str = "chatgpt.tokens.use.direct";
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| anyhow!("system randomness unavailable"))?;
    Ok(b)
}
fn secret() -> Result<String> {
    Ok(B64.encode(random::<32>()?))
}
fn host() -> Result<String> {
    let mut b = random::<16>()?;
    b[6] = b[6] & 15 | 64;
    b[8] = b[8] & 63 | 128;
    let h = format!("{:032x}", u128::from_be_bytes(b));
    Ok(format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}
fn field<'a>(v: &'a V, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {key}"))
}
#[cfg(windows)]
fn protect(bytes: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut dst = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI borrows src during the call. On success it allocates dst with LocalAlloc.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        ensure!(
            ok != 0 && !dst.pbData.is_null(),
            "Windows DPAPI unavailable"
        );
        let raw = std::slice::from_raw_parts_mut(dst.pbData, dst.cbData as usize);
        let result = raw.to_vec();
        raw.fill(0);
        LocalFree(dst.pbData.cast());
        Ok(result)
    }
}
#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Result<Vec<u8>> {
    bail!("Windows profile required")
}
#[cfg(windows)]
fn browser(url: &str) -> Result<()> {
    let wide: Vec<_> = url.encode_utf16().chain([0]).collect();
    // The URL is generated here, never supplied by the model or a task.
    let code = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    ensure!(code as usize > 32, "cannot open default browser");
    Ok(())
}
#[cfg(not(windows))]
fn browser(_: &str) -> Result<()> {
    bail!("Windows required")
}
#[cfg(windows)]
fn root() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)
            .join("NEXT Native")
            .join("SIWC"),
    )
}
#[cfg(not(windows))]
fn root() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .context("HOME")?;
    Ok(base.join("next-native").join("siwc"))
}
fn lock() -> Result<(PathBuf, File, V)> {
    let d = root()?;
    fs::create_dir_all(&d)?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(d.join("profile.lock"))?;
    guard.lock()?;
    let path = d.join("connection.dpapi");
    let v = if path.try_exists()? {
        serde_json::from_slice(&protect(&fs::read(&path)?, false)?)?
    } else {
        json!({"host":host()?})
    };
    Ok((path, guard, v))
}
fn save(path: &Path, v: &V) -> Result<()> {
    let tmp = path.with_extension(secret()?);
    let mut file = File::create_new(&tmp)?;
    file.write_all(&protect(&serde_json::to_vec(v)?, true)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)?;
    Ok(())
}
fn agent() -> ureq::Agent {
    static HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(180)))
            .build()
            .new_agent()
    })
    .clone()
}
fn read(mut response: ureq::http::Response<ureq::Body>) -> Result<V> {
    ensure!(response.status().is_success(), "HTTP {}", response.status());
    let b = response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()?;
    Ok(serde_json::from_slice(&b)?)
}
pub fn discovery() -> Result<V> {
    let d = read(
        agent()
            .get(format!("{AUTH}/.well-known/openid-configuration"))
            .call()?,
    )?;
    for (k, p) in [
        ("issuer", ""),
        ("token_endpoint", "/api/accounts/oauth/token"),
        ("authorization_endpoint", "/api/accounts/authorize"),
        ("jwks_uri", "/.well-known/jwks.json"),
        ("revocation_endpoint", "/api/accounts/oauth/revoke"),
    ] {
        ensure!(d[k] == format!("{AUTH}{p}"), "discovery mismatch {k}")
    }
    let keys = read(
        agent()
            .get(format!("{AUTH}/.well-known/jwks.json"))
            .call()?,
    )?;
    ensure!(
        keys["keys"]
            .as_array()
            .is_some_and(|ks| ks.iter().any(|k| k["kty"] == "RSA")),
        "no signing keys"
    );
    Ok(keys)
}
fn validate(jwt: &str, keys: &V, client: &str, nonce: &str) -> Result<String> {
    let mut split = jwt.split('.');
    let h = split.next().context("header")?;
    let b = split.next().context("claims")?;
    let sig = split.next().context("signature")?;
    ensure!(split.next().is_none(), "token shape");
    let hdr: V = serde_json::from_slice(&B64.decode(h)?)?;
    ensure!(hdr["alg"] == "RS256", "id token algorithm");
    let kid = field(&hdr, "kid")?;
    let key = keys["keys"]
        .as_array()
        .context("jwks")?
        .iter()
        .find(|k| k["kid"] == kid && k["kty"] == "RSA")
        .context("unknown signing key")?;
    let rsa = signature::RsaPublicKeyComponents {
        n: B64.decode(field(key, "n")?)?,
        e: B64.decode(field(key, "e")?)?,
    };
    rsa.verify(
        &signature::RSA_PKCS1_2048_8192_SHA256,
        format!("{h}.{b}").as_bytes(),
        &B64.decode(sig)?,
    )
    .map_err(|_| anyhow!("id token signature"))?;
    let c: V = serde_json::from_slice(&B64.decode(b)?)?;
    let aud = &c["aud"];
    ensure!(aud==client||aud.as_array().is_some_and(|a|a.contains(&json!(client))&&(a.len()==1||c["azp"]==client)),"audience");
    ensure!(
        c["iss"] == AUTH
            && c["nonce"] == nonce
            && c["exp"].as_u64().unwrap_or(0) > now()
            && c["nbf"].as_u64().unwrap_or(0) <= now() + 30,
        "issuer, nonce or expiry"
    );
    Ok(field(&c, "sub")?.to_owned())
}
fn update(v: &mut V, t: &V) -> Result<()> {
    if let Some(s) = t["scope"].as_str() {
        v["scope"] = json!(s)
    }
    ensure!(
        field(v, "scope")?
            .split_ascii_whitespace()
            .any(|s| s == PERM),
        "ChatGPT 套餐权限未授予。未切换计费方式"
    );
    v["access"] = json!(field(t, "access_token")?);
    if let Some(tok) = t["refresh_token"].as_str() {
        v["refresh"] = json!(tok)
    }
    v["expiry"] = json!(
        now()
            + t["expires_in"]
                .as_u64()
                .filter(|s| *s < 31536000)
                .context("expiry")?
    );
    Ok(())
}
fn receive(listener: TcpListener, state: &str) -> Result<Url> {
    listener.set_nonblocking(true)?;
    let until = Instant::now() + Duration::from_secs(300);
    while Instant::now() < until {
        let mut conn = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        conn.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut line = String::new();
        use std::io::Read;
        if BufReader::new((&conn).take(16384))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let Some(path) = line
            .strip_prefix("GET ")
            .and_then(|l| l.split_ascii_whitespace().next())
            .filter(|s| s.starts_with("/auth/callback?"))
        else {
            continue;
        };
        let url = Url::parse(&format!("http://127.0.0.1{path}"))?;
        let valid = url
            .query_pairs()
            .filter(|(k, _)| k == "state")
            .map(|(_, v)| v)
            .eq([state]);
        if !valid {
            continue;
        }
        let _=conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to NEXT Native to check the result. You can close this tab.");
        return Ok(url);
    }
    bail!("authorization timed out")
}
pub fn login() -> Result<()> {
    let keys = discovery()?;
    let (path, guard, mut v) = lock()?;
    save(&path, &v)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let callback = format!(
        "http://127.0.0.1:{}/auth/callback",
        listener.local_addr()?.port()
    );
    let state = secret()?;
    let nonce = secret()?;
    let verifier = secret()?;
    let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(&format!("{AUTH}/api/accounts/authorize"))?;
    let known = v["client"].as_str().map(str::to_owned);
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        (
            "client_id",
            known.as_deref().unwrap_or("dynamic_agent_client"),
        ),
        ("ext_agent_host_id", field(&v, "host")?),
        ("redirect_uri", &callback),
        ("resource", API),
        (
            "scope",
            "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
        ),
        ("nonce", &nonce),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    if known.is_none() {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "NEXT Native");
    }
    drop(guard);
    browser(url.as_str())?;
    println!("请在系统浏览器中确认 NEXT Native 的登录和套餐授权。");
    let ret = receive(listener, &state)?;
    let mut params = std::collections::HashMap::new();
    for (k, v) in ret.query_pairs() {
        ensure!(
            params.insert(k.to_string(), v.to_string()).is_none(),
            "duplicate parameter"
        )
    }
    ensure!(!params.contains_key("error"), "未完成授权");
    let code = params.get("code").context("missing callback code")?;
    let id = params
        .get("client_id")
        .or(known.as_ref())
        .context("missing issued client id")?;
    ensure!(
        !id.is_empty() && id != "dynamic_agent_client" && known.as_ref().is_none_or(|k| k == id),
        "wrong client"
    );
    let (path, _guard, current) = lock()?;
    ensure!(v == current, "profile changed, start again");
    v["client"] = json!(id);
    save(&path, &v)?;
    let t = read(
        agent()
            .post(format!("{AUTH}/api/accounts/oauth/token"))
            .send_form([
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("client_id", id.as_str()),
                ("code_verifier", &verifier),
                ("redirect_uri", &callback),
                ("resource", API),
            ])?,
    )?;
    let sub = validate(field(&t, "id_token")?, &keys, id, &nonce)?;
    ensure!(v["sub"].is_null() || v["sub"] == sub, "different account");
    v["sub"] = json!(sub);
    v["id_token"] = t["id_token"].clone();
    field(&t, "scope")?;
    field(&t, "refresh_token")?;
    update(&mut v, &t)?;
    save(&path, &v)?;
    println!("NEXT Native 已获得套餐授权。");
    Ok(())
}
fn access() -> Result<String> {
    let (path, _guard, mut v) = lock()?;
    ensure!(
        v["sub"].is_string() && v["access"].is_string(),
        "NEXT 尚未获得 ChatGPT 套餐授权。使用 login，不会自动使用 API key"
    );
    if v["expiry"].as_u64().unwrap_or(0) <= now() + 90 {
        let t = read(
            agent()
                .post(format!("{AUTH}/api/accounts/oauth/token"))
                .send_form([
                    ("grant_type", "refresh_token"),
                    ("client_id", field(&v, "client")?),
                    ("refresh_token", field(&v, "refresh")?),
                    ("resource", API),
                ])?,
        )?;
        update(&mut v, &t)?;
        save(&path, &v)?;
    }
    Ok(field(&v, "access")?.to_owned())
}
pub fn status() -> Result<()> {
    let p = root()?.join("connection.dpapi");
    if !p.try_exists()? {
        println!("NOT_CONNECTED  未授权。无 API key 回退。");
        return Ok(());
    }
    let v: V = serde_json::from_slice(&protect(&fs::read(p)?, false)?)?;
    println!(
        "registered={} granted={} refresh_available={}",
        v["client"].is_string(),
        v["access"].is_string(),
        v["refresh"].is_string()
    );
    Ok(())
}
pub fn logout() -> Result<()> {
    let (path, _guard, v) = lock()?;
    if let Some(refresh) = v["refresh"].as_str() {
        let r = agent()
            .post(format!("{AUTH}/api/accounts/oauth/revoke"))
            .send_form([
                ("client_id", field(&v, "client")?),
                ("token", refresh),
                ("token_type_hint", "refresh_token"),
            ])?;
        ensure!(r.status().is_success(), "revoke failed")
    }
    save(
        &path,
        &json!({"host":v["host"],"client":v["client"],"sub":v["sub"]}),
    )?;
    Ok(())
}
pub fn models() -> Result<Vec<String>> {
    let r = read(
        agent()
            .get(format!("{API}/models"))
            .header("Authorization", format!("Bearer {}", access()?))
            .call()?,
    )?;
    Ok(r["models"]
        .as_array()
        .context("missing model catalog")?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| m["slug"].as_str().map(str::to_owned))
        .collect())
}
#[derive(Debug)]
pub struct BeforeSend(pub bool);
impl std::fmt::Display for BeforeSend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 {
            "inference connection timed out before send"
        } else {
            "inference not sent"
        })
    }
}
pub fn stream(payload: &[u8]) -> Result<ureq::Body> {
    let response = agent()
        .post(format!("{API}/responses"))
        .header(
            "Authorization",
            format!("Bearer {}", access().context(BeforeSend(false))?),
        )
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .send(payload)
        .map_err(|e| {
            if matches!(e, ureq::Error::Timeout(ureq::Timeout::Connect)) {
                anyhow::Error::new(e).context(BeforeSend(true))
            } else {
                anyhow::Error::new(e)
            }
        })?;
    ensure!(
        response.status().is_success(),
        "inference HTTP {}",
        response.status()
    );
    Ok(response.into_body())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn protect_roundtrip() {
        let c = protect(b"roundtrip", true).unwrap();
        assert_ne!(c, b"roundtrip");
        assert_eq!(protect(&c, false).unwrap(), b"roundtrip");
    }
    #[cfg(not(windows))]
    #[test]
    fn protect_fails_closed_off_windows() {
        assert!(protect(b"roundtrip", true).is_err());
    }
    #[test]
    fn require_direct_scope() {
        let mut v = json!({});
        assert!(
            update(
                &mut v,
                &json!({"scope":"openid","access_token":"invalid","expires_in":60})
            )
            .is_err()
        );
    }
}
