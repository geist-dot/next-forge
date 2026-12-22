//! Closed, metadata-only contract shared by the execution core and the local collector.
//! A source number orders records within exactly one process instance.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod archive;
pub const SCHEMA: u8 = 1;
pub const LIMIT: u64 = 8192;
pub const PATH_ENV: &str = "NEXT_FORGE_JOURNAL";
pub const INSTANCE_ENV: &str = "NEXT_FORGE_INSTANCE";
pub fn digest(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn path_key(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    let local = s.strip_prefix(r"\\?\").unwrap_or(&s);
    digest(local.replace('\\', "/").as_bytes())
}
pub fn ident(s: &str) -> String {
    if s.len() <= 192
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b))
    {
        s.to_owned()
    } else {
        format!("hashed-{}", digest(s.as_bytes()))
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Direct,
    Plaintext,
    CodeMode,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
    Error,
    Aborted,
    Dropped,
    Rejected,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Http,
    Websocket,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Yielded,
    Terminated,
    Failed,
    Completed,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseState {
    Created,
    Completed,
    Failed,
    Dropped,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Allowed,
    Forbidden,
    ApprovalFailed,
    PatchRejected,
    RetryAllowed,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct InputPart {
    pub item: u64,
    pub part: u64,
    pub role: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StreamCount {
    pub bytes: u64,
    pub chunks: u64,
    pub sha256: String,
}
#[derive(Clone, Default)]
pub struct StreamMeter {
    bytes: u64,
    chunks: u64,
    hash: Sha256,
}
impl StreamMeter {
    pub fn add(&mut self, bytes: &[u8]) {
        self.bytes += bytes.len() as u64;
        self.chunks += 1;
        self.hash.update(bytes);
    }
    pub fn count(&self) -> StreamCount {
        StreamCount {
            bytes: self.bytes,
            chunks: self.chunks,
            sha256: self
                .hash
                .clone()
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fact {
    Hello {
        core: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive_mib: Option<u64>,
    },
    TurnStarted,
    TurnEnded {
        aborted: bool,
    },
    Dispatched {
        tool: String,
        origin: Origin,
    },
    ToolDecision {
        sha256: String,
        allowed: bool,
    },
    GenerationSlot {
        number: u64,
        limit: u64,
        allowed: bool,
    },
    Admitted {
        parallel: bool,
    },
    HandlerEntered,
    HandlerExited {
        outcome: Outcome,
    },
    Policy {
        decision: Policy,
    },
    AttemptStarted,
    AttemptReturned {
        ok: bool,
    },
    CellOpened {
        cell: String,
    },
    CellMember {
        cell: String,
        runtime: String,
    },
    CellObserved {
        cell: String,
        state: CellState,
        items: u64,
    },
    PollSession {
        session: i32,
        original: String,
    },
    PatchEffect {
        target: String,
        before: Option<String>,
        after: Option<String>,
    },
    ContextIndex {
        request: u64,
        offset: u64,
        total: u64,
        entries: Vec<InputPart>,
    },
    RequestShape {
        request: u64,
        previous: Option<String>,
        items: u64,
        outputs: u64,
    },
    Response {
        request: u64,
        state: ResponseState,
        fingerprint: Option<String>,
    },
    Proposal {
        request: u64,
        proposed: String,
        tool: String,
    },
    ProcessOpened {
        session: i32,
    },
    StreamOpened {
        channel: String,
    },
    StreamMeasured {
        channel: String,
        collected: StreamCount,
        received: StreamCount,
        emitted: StreamCount,
        public_text: StreamCount,
        lagged: u64,
        closed: bool,
        lossy: bool,
        limited: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive: Option<archive::Receipt>,
    },
    CommandOutput {
        exit_code: Option<i32>,
        pending: bool,
        bytes: u64,
        omitted: u64,
    },
    PatchStarted,
    PatchReturned {
        ok: bool,
        changes: u64,
        exact: bool,
    },
    Result {
        outcome: Outcome,
    },
    HistoryReturned {
        revision: u64,
    },
    RequestEncoded {
        transport: Transport,
        bytes: u64,
        sha256: String,
        parsed: bool,
    },
    Included {
        request: u64,
    },
    StreamReturned {
        request: u64,
        ok: bool,
    },
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub schema: u8,
    pub instance: String,
    pub pid: u32,
    pub seq: u64,
    pub elapsed_us: u64,
    pub unix_ms: u64,
    pub previous: String,
    pub thread: String,
    pub turn: String,
    pub call: String,
    pub span: u64,
    pub fact: Fact,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub frame: Frame,
    pub checksum: String,
}
impl Frame {
    pub fn checksum(&self) -> Result<String, serde_json::Error> {
        serde_json::to_vec(self).map(|b| digest(&b))
    }
}
