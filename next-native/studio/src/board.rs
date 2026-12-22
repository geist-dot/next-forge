//! Domain state for an isolated, single-user host. Owner authority is never sent to a model.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
mod access;
mod context;
#[cfg(windows)]
mod handles;
mod pages;
mod project;
mod routing;
mod store;
#[cfg(test)]
mod tests;
mod turn;
pub use project::{apply, snapshot};
pub use store::*;

pub const USER: &str = "@owner";
#[cfg(any(feature = "online", test))]
pub struct Request<'a> {
    pub ticket: &'a str,
    pub who: &'a str,
    pub scope: &'a str,
    pub budget: usize,
    pub pull: &'a [String],
    pub prompt: &'a str,
    pub trigger: Option<&'a str>,
}
const RIGHTS: &[&str] = &[
    "read", "request", "post", "inspect", "write", "review", "decide", "connect", "delegate",
    "assign", "activate", "adopt", "release", "create",
];
const TYPES: &[&str] = &[
    "fact", "source", "plan", "progress", "risk", "review", "decision", "answer", "question",
    "artifact", "test", "summary", "request",
];
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
pub fn hash(b: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(b.as_ref()))
}
pub fn field<'a>(v: &'a V, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|t| !t.trim().is_empty())
        .with_context(|| format!("missing {k}"))
}
fn name(s: &str) -> Result<String> {
    ensure!(
        s.len() <= 100
            && !s.is_empty()
            && s.chars().all(|x| x.is_alphanumeric() || "_-.".contains(x))
            && s != "."
            && s != "..",
        "invalid id"
    );
    Ok(s.to_owned())
}
fn id(v: &V, k: &str) -> Result<String> {
    name(field(v, k)?)
}
fn bounded(s: &str) -> Result<String> {
    ensure!(s.len() <= 16384 && !s.contains('\0'), "text too long");
    Ok(s.into())
}
fn words(v: &V, k: &str) -> Result<Vec<String>> {
    if v.get(k).is_none() {
        return Ok(vec![]);
    }
    serde_json::from_value(v[k].clone()).with_context(|| format!("list expected for {k}"))
}
fn positive(v: &V, k: &str, default: u64, max: u64) -> Result<u64> {
    let n = match v.get(k) {
        None => default,
        Some(x) => x.as_u64().context("expected unsigned number")?,
    };
    ensure!(n >= 1 && n <= max, "invalid {k}");
    Ok(n)
}
fn flag(v: &V, k: &str) -> Result<bool> {
    match v.get(k) {
        None => Ok(false),
        Some(b) => b.as_bool().context("expected bool"),
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Identity {
    prompt: String,
    version: String,
    digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Session {
    identity: String,
    active: bool,
    epoch: u64,
}
#[derive(Clone, Serialize, Deserialize)]
struct Duty {
    #[serde(default)]
    required: Set<String>,
    brief: String,
    epoch: u64,
    active: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Area {
    goal: String,
    constraints: String,
    #[serde(default)]
    directive: String,
    ceiling: Set<String>,
    files: Set<String>,
    must: Vec<V>,
    gate: String,
    rev: u64,
    lead: Option<String>,
    duties: Map<String, Duty>,
    limit: u64,
    used: u64,
    reserve: u64,
    capacity: u64,
    review_on_risk: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    issuer: String,
    target: String,
    scope: String,
    rights: Set<String>,
    parent: Option<String>,
    valid: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Link {
    src: String,
    dst: String,
    scope: String,
    dest: String,
    since: u64,
    kinds: Set<String>,
    pick: Set<String>,
    mode: String,
    wake: bool,
    cap: usize,
    enabled: bool,
    issuer: String,
    authority: Option<String>,
    #[serde(default)]
    priority: u8,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Blob {
    pub sha: String,
    pub bytes: usize,
}
#[derive(Clone, Serialize, Deserialize)]
struct Item {
    author: String,
    scope: String,
    kind: String,
    seq: u64,
    time: u64,
    data: Blob,
    version: u64,
    topic: String,
    deps: Vec<String>,
    via: Vec<String>,
    active: bool,
    late: bool,
    path: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Delivery {
    link: String,
    item: String,
    seq: u64,
    states: Map<String, u64>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Flight {
    session: String,
    scope: String,
    rev: u64,
    epoch: u64,
    duty: u64,
    operation: String,
    grant: String,
    seq: u64,
    inputs: Vec<String>,
    via: Vec<String>,
    status: String,
    manifest: V,
}
#[derive(Clone, Serialize, Deserialize)]
struct Selected {
    item: String,
    by: String,
    rev: u64,
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Board {
    seq: u64,
    identities: Map<String, Identity>,
    sessions: Map<String, Session>,
    areas: Map<String, Area>,
    grants: Map<String, Grant>,
    links: Map<String, Link>,
    items: Map<String, Item>,
    mail: Map<String, Delivery>,
    flights: Map<String, Flight>,
    pub base: Map<String, Blob>,
    pub original: Option<PathBuf>,
    chosen: Map<String, Selected>,
    proof: Map<String, String>,
    releases: Map<String, V>,
    #[serde(default)]
    rules: Map<String, V>,
    pub events: Vec<V>,
    pub receipts: Map<String, (String, V)>,
    pub pending_write: Option<V>,
}
impl Board {
    pub fn seq(&self) -> u64 {
        self.seq
    }
    fn sid(&self, s: &str) -> Result<&Session> {
        self.sessions.get(s).context("unknown session")
    }
    fn area(&self, s: &str) -> Result<&Area> {
        self.areas.get(s).context("unknown scope")
    }
    fn duty(&self, who: &str, scope: &str) -> Result<&Duty> {
        self.area(scope)?
            .duties
            .get(who)
            .filter(|x| x.active)
            .context("not assigned")
    }
    fn grant_ok(&self, key: &str) -> bool {
        let mut cursor = Some(key);
        for _ in 0..=self.grants.len() {
            let Some(k) = cursor else { return true };
            let Some(g) = self.grants.get(k) else {
                return false;
            };
            if !g.valid || self.duty(&g.target, &g.scope).is_err() {
                return false;
            }
            cursor = g.parent.as_deref();
        }
        false
    }
    fn right(&self, who: &str, scope: &str, action: &str) -> Result<String> {
        let a = self.area(scope)?;
        ensure!(
            a.ceiling.contains(action),
            "forbidden by user ceiling: {action}"
        );
        if who == USER {
            return Ok(String::new());
        }
        ensure!(self.sid(who)?.active, "session suspended");
        self.duty(who, scope)?;
        self.grants
            .iter()
            .find(|(k, g)| {
                g.target == who && g.scope == scope && g.rights.contains(action) && self.grant_ok(k)
            })
            .map(|(k, _)| k.clone())
            .with_context(|| format!("no {action} grant for {who} in {scope}"))
    }
    fn witness(&self, who: &str, scope: &str) -> Vec<String> {
        self.grants
            .iter()
            .filter(|(k, g)| g.target == who && g.scope == scope && self.grant_ok(k))
            .map(|(k, _)| k.clone())
            .collect()
    }
    fn allowed(&self, who: &str, scope: &str, op: &str) -> bool {
        self.grants.iter().any(|(k, g)| {
            g.target == who && g.scope == scope && g.rights.contains(op) && self.grant_ok(k)
        })
    }
    pub fn state(&self) -> V {
        json!({"sequence":self.seq,"sessions":self.sessions,"scopes":self.areas,"relations":self.links,
        "grants":self.grants,"active_grants":self.grants.keys().filter(|x|self.grant_ok(x)).collect::<Vec<_>>(),
        "rules":self.rules,"mail":self.mail,"selected":self.chosen,"tests":self.proof,"releases":self.releases,
        "flights":self.flights,"items":self.items,"pending_write":self.pending_write,
        "identities":self.identities.iter().map(|(key,v)|(key,json!({"version":v.version,"sha256":v.digest}))).collect::<Map<_,_>>()})
    }
    pub fn execute(&mut self, home: &Path, actor: &str, v: &V) -> Result<V> {
        let op = field(v, "op")?;
        let key = if let Some(s) = v.get("key") {
            Some(format!("{actor}/{}", name(s.as_str().context("key")?)?))
        } else {
            None
        };
        let digest = hash(serde_json::to_vec(v)?);
        if let Some(k) = &key
            && let Some((old, out)) = self.receipts.get(k)
        {
            ensure!(old == &digest, "operation key conflict");
            return Ok(out.clone());
        }
        if actor != USER {
            ensure!(self.sid(actor)?.active, "session suspended")
        }
        if let Some(n) = v.get("at") {
            ensure!(n.as_u64() == Some(self.seq), "stale revision")
        }
        ensure!(self.pending_write.is_none(), "resolve pending write first");
        self.seq += 1;
        let seq = self.seq;
        let res = match op {
            "watch" | "unwatch" | "compress" | "salvage" => self.manage(home, actor, op, v)?,
            "create_session" | "identity" | "scope" | "activate" | "suspend" | "resume"
            | "assign" | "unassign" | "connect" | "subscribe" | "share_context" | "disconnect"
            | "grant" | "delegate" | "revoke" | "handoff" | "restrict" | "redirect" => {
                self.control(actor, op, v)?
            }
            "post" | "ack" | "invalidate" | "start" | "finish" | "recover" | "abort" => {
                self.communication(home, actor, op, v)?
            }
            "adopt" | "verify" | "release" | "propose" => self.project(home, actor, op, v)?,
            _ => bail!("unknown command {op}"),
        };
        let out = json!({"seq":seq,"op":op,"result":res});
        let flight = v["ticket"].as_str().and_then(|k| self.flights.get(k));
        let lane = flight
            .map(|f| f.session.as_str())
            .or(v["session"].as_str())
            .unwrap_or(actor);
        let scope = flight.map(|f| f.scope.as_str()).or(v["scope"].as_str());
        self.events.push(json!({"seq":seq,"time":now(),"actor":actor,"lane":lane,"op":op,"scope":scope,"target":v["session"],"reference":res.get("id"),"digest":digest}));
        if let Some(k) = key {
            self.receipts.insert(k, (digest, out.clone()));
        }
        Ok(out)
    }
}
