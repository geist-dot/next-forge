//! One immutable catalogue per submitting process. A short publication in
//! Forge's existing WAL database carries a validated revision to other clients.
//! Readers check just the revision, using the already-open creation connection.
//! Engine workers consume the saved work/mission and never open this cache.
use super::*;
use crate::store;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{Arc, LazyLock, RwLock};

struct State {
    revision: i64,
    value: Result<Arc<Catalog>, String>,
}

struct Library {
    path: PathBuf,
    key: String,
    state: RwLock<State>,
}

static LIBRARY: LazyLock<Result<Library, String>> =
    LazyLock::new(|| Library::open().map_err(|e| format!("{e:#}")));

fn library() -> Result<&'static Library> {
    LIBRARY
        .as_ref()
        .map_err(|message| anyhow::anyhow!("{message}"))
}

fn revision(c: &Connection, key: &str) -> Result<i64> {
    Ok(c.query_row(
        "SELECT revision FROM profile_catalogs WHERE source=?",
        [key],
        |row| row.get(0),
    )
    .optional()?
    .unwrap_or(0))
}

impl Library {
    fn open() -> Result<Self> {
        let path = source()?;
        // Separate source directories (including isolated test stores) and formats.
        let key = hash(format!("forge-profiles-v1/{}", path.display()));
        let db = store::db()?;
        // A cold launch with a broken source must not revive a stale disk copy.
        let state = RwLock::new(State {
            revision: revision(&db, &key)?,
            value: Err("方案库尚未就绪".into()),
        });
        let library = Self { path, key, state };
        if let Err(e) = library.publish(&db, false) {
            library.state.write().unwrap().value = Err(format!("{e:#}"));
        }
        Ok(library)
    }

    fn publish(&self, db: &Connection, explicit: bool) -> Result<Arc<Catalog>> {
        // Serialize refreshes across processes. Do not hold a database writer
        // or the state write lock while reading, validating or assembling.
        let lock = fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(crate::root().join("profile-refresh.lock"))?;
        lock.lock()?;
        let raw = fs::read_to_string(&self.path)
            .with_context(|| format!("无法读取 {}", self.path.display()))?;
        let rows = compile(&raw)?;
        let bytes = serde_json::to_vec(&rows)?;
        let digest = hash(&bytes);
        let catalog = Arc::new(Catalog::from_rows(rows));
        let old = db
            .query_row(
                "SELECT revision,digest FROM profile_catalogs WHERE source=?",
                [&self.key],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let revision = match old {
            Some((n, previous)) if !explicit && previous == digest => n,
            _ => db.query_row(
                "INSERT INTO profile_catalogs(source,revision,digest,body) VALUES(?1,1,?2,?3)
                 ON CONFLICT(source) DO UPDATE SET revision=revision+1,
                    digest=excluded.digest,body=excluded.body RETURNING revision",
                params![self.key, digest, bytes],
                |row| row.get(0),
            )?,
        };
        *self.state.write().unwrap() = State {
            revision,
            value: Ok(catalog.clone()),
        };
        Ok(catalog)
    }
}

// Preload failure is local to the library. Manual input and embedded Goal still work.
pub fn preload() {
    let _ = library();
}

pub fn refresh() -> Result<Vec<Entry>> {
    Ok(library()?.publish(&store::db()?, true)?.entries.clone())
}

pub(super) fn current(c: &Connection) -> Result<Arc<Catalog>> {
    let lib = library()?;
    let seen = revision(c, &lib.key)?;
    {
        let state = lib.state.read().unwrap();
        if seen <= state.revision {
            return state.value.clone().map_err(anyhow::Error::msg);
        }
    }
    // Another client published. Read one consistent row, even if the source
    // file has since been edited or removed. A racing older read cannot roll back.
    let (version, digest, bytes) = c.query_row(
        "SELECT revision,digest,body FROM profile_catalogs WHERE source=?",
        [&lib.key],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        },
    )?;
    ensure!(hash(&bytes) == digest, "共享方案库校验失败，请刷新");
    let value = Arc::new(Catalog::from_rows(serde_json::from_slice(&bytes)?));
    let mut state = lib.state.write().unwrap();
    if version > state.revision {
        *state = State {
            revision: version,
            value: Ok(value),
        };
    }
    state.value.clone().map_err(anyhow::Error::msg)
}
