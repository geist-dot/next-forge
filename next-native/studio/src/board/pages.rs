//! Immutable scope pages. The atomic, checksummed index is the only commit point.
//! All programs coordinate through writer.lock. Readers never use an unvalidated page.
use super::*;
use std::io::{Read, Seek, SeekFrom};
pub(super) const THRESHOLD: usize = 256 * 1024;
pub(super) const MAGIC: &[u8] = b"NEXTDB03";
#[derive(Deserialize, Serialize)]
struct Page {
    at: u64,
    size: usize,
    digest: String,
    peers: Set<String>,
    keys: usize,
    #[serde(skip)]
    fingerprints: Vec<u8>,
}
#[derive(Deserialize, Serialize, Default)]
struct Catalog {
    pack: u64,
    pages: Map<String, Page>,
}
impl Catalog {
    fn file(&self, h: &Path) -> PathBuf {
        h.join(if self.pack == 0 {
            "pages.nx".into()
        } else {
            format!("pages-{}.nx", self.pack)
        })
    }
}
pub(super) struct View {
    catalog: Catalog,
    projected: bool,
    prior: Set<(u8, String)>,
}
#[derive(Serialize, Deserialize)]
struct Root {
    shared: Board,
    index: Catalog,
}
fn unpack(bytes: &[u8]) -> Result<Root> {
    ensure!(bytes.len() >= 8, "short root");
    let n = usize::try_from(u64::from_le_bytes(bytes[..8].try_into()?))?;
    let raw = bytes[8..].get(..n).context("missing root")?;
    let mut head: Root = serde_json::from_slice(raw)?;
    let mut keys = &bytes[8 + n..];
    for page in head.index.pages.values_mut() {
        let size = page.keys.checked_mul(8).context("key size")?;
        page.fingerprints = keys.get(..size).context("missing fingerprints")?.to_vec();
        keys = &keys[size..];
    }
    ensure!(keys.is_empty(), "index payload trailing bytes");
    Ok(head)
}
fn key(tag: u8, id: &str) -> u64 {
    let mut h = Sha256::new();
    h.update([tag]);
    h.update(id.as_bytes());
    u64::from_le_bytes(h.finalize()[..8].try_into().unwrap())
}
fn ids(b: &Board) -> Set<u64> {
    b.items
        .keys()
        .map(|id| key(0, id))
        .chain(b.flights.keys().map(|id| key(1, id)))
        .collect()
}
fn piece(f: &mut File, p: &Page, name: &str) -> Result<Board> {
    f.seek(SeekFrom::Start(p.at))?;
    let mut data = vec![0; p.size];
    f.read_exact(&mut data)?;
    ensure!(hash(&data) == p.digest, "scope page damaged: {name}");
    let b: Board = serde_json::from_slice(&data)?;
    ensure!(
        b.areas.len() == 1 && b.areas.contains_key(name),
        "misdirected page"
    );
    Ok(b)
}
pub(super) fn read(h: &Path, bytes: &[u8], scope: Option<&str>) -> Result<(Board, View)> {
    let Root { mut shared, index } = unpack(bytes)?;
    let mut file = File::open(index.file(h))?;
    let mut selected = Set::new();
    if let Some(name) = scope {
        let mut visit = vec![name];
        while let Some(n) = visit.pop() {
            if !selected.insert(n.to_owned()) {
                continue;
            }
            let page = index.pages.get(n).context("unknown scope")?;
            visit.extend(page.peers.iter().map(String::as_str));
        }
    }
    let mut prior = Set::new();
    for (name, p) in &index.pages {
        if scope.is_some() && !selected.contains(name) {
            continue;
        }
        let part = piece(&mut file, p, name)?;
        if scope.is_some() {
            prior.extend(part.items.keys().map(|s| (0, s.clone())));
            prior.extend(part.flights.keys().map(|s| (1, s.clone())));
        }
        shared.areas.extend(part.areas);
        shared.grants.extend(part.grants);
        shared.items.extend(part.items);
        shared.flights.extend(part.flights);
        shared.events.extend(part.events);
        shared.mail.extend(part.mail);
        shared.proof.extend(part.proof);
        shared.releases.extend(part.releases);
    }
    shared.events.sort_unstable_by_key(|e| e["seq"].as_u64());
    Ok((
        shared,
        View {
            catalog: index,
            projected: scope.is_some(),
            prior,
        },
    ))
}
fn links_for(b: &Board) -> Map<String, Set<String>> {
    let mut shared: Map<String, Set<String>> = Map::new();
    let mut connect = |a: &str, c: &str| {
        if a != c {
            shared.entry(a.to_owned()).or_default().insert(c.to_owned());
            shared.entry(c.to_owned()).or_default().insert(a.to_owned());
        }
    };
    let mut paths = Map::new();
    for (name, a) in &b.areas {
        for p in &a.files {
            if let Some(other) = paths.insert(p, name.as_str()) {
                connect(name, other);
            }
        }
    }
    for l in b.links.values() {
        connect(&l.scope, &l.dest);
    }
    for item in b.items.values() {
        for id in &item.deps {
            if let Some(parent) = b.items.get(id) {
                connect(&item.scope, &parent.scope);
            }
        }
    }
    for f in b.flights.values() {
        for id in &f.inputs {
            if let Some(parent) = b.items.get(id) {
                connect(&f.scope, &parent.scope);
            }
        }
    }
    shared
}
fn split(b: &mut Board) -> Result<Map<String, Board>> {
    let mut map = Map::new();
    for (k, v) in std::mem::take(&mut b.areas) {
        let mut t = Board::default();
        t.areas.insert(k.clone(), v);
        map.insert(k, t);
    }
    for (k, v) in std::mem::take(&mut b.grants) {
        map.get_mut(&v.scope)
            .context("grant scope")?
            .grants
            .insert(k, v);
    }
    for (k, v) in std::mem::take(&mut b.items) {
        map.get_mut(&v.scope)
            .context("item scope")?
            .items
            .insert(k, v);
    }
    for (k, v) in std::mem::take(&mut b.flights) {
        map.get_mut(&v.scope)
            .context("flight scope")?
            .flights
            .insert(k, v);
    }
    for (k, v) in std::mem::take(&mut b.mail) {
        let dst = &b.links.get(&v.link).context("mail route")?.dest;
        map.get_mut(dst).context("mail scope")?.mail.insert(k, v);
    }
    for (k, v) in std::mem::take(&mut b.proof) {
        map.get_mut(&k).context("proof scope")?.proof.insert(k, v);
    }
    for (k, v) in std::mem::take(&mut b.releases) {
        map.get_mut(field(&v, "scope")?)
            .context("release scope")?
            .releases
            .insert(k, v);
    }
    for v in std::mem::take(&mut b.events) {
        if let Some(part) = v["scope"].as_str().and_then(|x| map.get_mut(x)) {
            part.events.push(v)
        } else {
            b.events.push(v)
        }
    }
    Ok(map)
}
fn check_keys(
    index: &Catalog,
    name: &str,
    part: &Board,
    before: &Set<(u8, String)>,
    file: &mut File,
) -> Result<()> {
    for (tag, k) in part
        .items
        .keys()
        .map(|k| (0, k))
        .chain(part.flights.keys().map(|k| (1, k)))
    {
        if before.contains(&(tag, k.clone())) {
            continue;
        }
        let fingerprint = key(tag, k);
        for (other, p) in &index.pages {
            if other == name {
                continue;
            }
            if p.fingerprints
                .chunks_exact(8)
                .any(|s| s == fingerprint.to_le_bytes())
            {
                // A fingerprint may collide. Confirm with the actual identifier.
                let actual = piece(file, p, other)?;
                ensure!(
                    !(if tag == 0 {
                        actual.items.contains_key(k)
                    } else {
                        actual.flights.contains_key(k)
                    }),
                    "duplicate global id"
                );
            }
        }
    }
    Ok(())
}
pub(super) fn sizes(h: &Path, raw: &[u8], name: Option<&str>) -> Result<V> {
    let Root { index, .. } = unpack(raw)?;
    let path = index.file(h);
    let bytes = fs::metadata(&path)?.len();
    let live = index.pages.values().map(|p| p.size as u64).sum::<u64>();
    let mut seen = Set::new();
    let mut todo = if let Some(n) = name {
        vec![n]
    } else {
        index.pages.keys().map(String::as_str).collect()
    };
    let mut read = 0;
    while let Some(n) = todo.pop() {
        if !seen.insert(n) {
            continue;
        }
        let p = index.pages.get(n).context("unknown scope")?;
        read += p.size;
        todo.extend(p.peers.iter().map(String::as_str));
    }
    Ok(
        json!({"format":"NEXTDB03","rootBytes":raw.len()+40,"liveBytes":live,"packBytes":bytes,"unusedBytes":bytes.saturating_sub(live),"pack":path.file_name().unwrap().to_string_lossy(),"pages":index.pages.len(),"loadedPages":seen.len(),"pageReadBytes":read}),
    )
}
pub(super) fn publish(h: &Path, mut b: Board, view: Option<View>, repack: bool) -> Result<()> {
    let state = view.unwrap_or(View {
        catalog: Catalog::default(),
        projected: false,
        prior: Set::new(),
    });
    // Local commands cannot create relations or change scope membership.
    // A failed tool batch reloads the complete board, which must be committed as a whole.
    let projected = state.projected && b.areas.len() < state.catalog.pages.len();
    let mut links = if projected { Map::new() } else { links_for(&b) };
    let mut index = state.catalog;
    if repack {
        index = Catalog {
            pack: now(),
            pages: Map::new(),
        };
    }
    let parts = split(&mut b)?;
    let mut file = File::options()
        .read(true)
        .create(!repack)
        .create_new(repack)
        .append(true)
        .open(index.file(h))?;
    if projected {
        for (name, part) in &parts {
            check_keys(&index, name, part, &state.prior, &mut file)?;
        }
    }
    let mut pos = file.seek(SeekFrom::End(0))?;
    let mut changed = false;
    for (name, part) in parts {
        let data = serde_json::to_vec(&part)?;
        let digest = hash(&data);
        let peers = if projected {
            index.pages[&name].peers.clone()
        } else {
            links.remove(&name).unwrap_or_default()
        };
        if let Some(old) = index.pages.get_mut(&name)
            && old.digest == digest
        {
            old.peers = peers;
            continue;
        }
        let sig = ids(&part);
        let fingerprints = sig.iter().flat_map(|k| k.to_le_bytes()).collect::<Vec<_>>();
        let page = Page {
            at: pos,
            size: data.len(),
            digest,
            peers,
            keys: sig.len(),
            fingerprints,
        };
        file.write_all(&data)?;
        changed = true;
        pos = pos
            .checked_add(data.len() as u64)
            .context("pack overflow")?;
        index.pages.insert(name, page);
    }
    if changed {
        file.sync_all()?;
    }
    let head = Root { shared: b, index };
    let json = serde_json::to_vec(&head)?;
    let mut raw = Vec::from((json.len() as u64).to_le_bytes());
    raw.extend_from_slice(&json);
    for p in head.index.pages.values() {
        raw.extend_from_slice(&p.fingerprints);
    }
    store::commit_bytes(h, MAGIC, &raw)
}
