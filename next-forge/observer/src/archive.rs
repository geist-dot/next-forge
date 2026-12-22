//! Opt-in exact byte storage, separate from the metadata journal.
//! A page is verified against the journal-pinned table before DPAPI sees it.
use crate::{StreamMeter, digest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

pub const ENV: &str = "NEXT_FORGE_ARCHIVE_MIB";
pub const MAX_MIB: u64 = 16384;
pub const PAGE: usize = 256 * 1024;
const ENTRY: usize = 36;
const MAX_STORED: usize = PAGE + 16384;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Sealed,
    Budget,
    Interrupted,
    Error,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub number: u64,
    pub state: State,
    pub bytes: u64,
    pub stored: u64,
    pub sha256: String,
    pub index_sha256: String,
}
impl Receipt {
    pub fn failed(number: u64) -> Self {
        Self {
            number,
            state: State::Error,
            bytes: 0,
            stored: 0,
            sha256: digest(&[]),
            index_sha256: digest(&[]),
        }
    }
    pub fn valid(&self) -> bool {
        let hash = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let count = self.bytes.div_ceil(PAGE as u64);
        self.number > 0
            && self.bytes <= MAX_MIB << 20
            && self.stored >= count * (ENTRY + 1) as u64
            && self.stored <= count * (MAX_STORED + ENTRY) as u64
            && hash(&self.sha256)
            && hash(&self.index_sha256)
    }
}
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid output archive")
}
fn name(instance: &str, number: u64) -> io::Result<String> {
    if instance.len() != 32 || !instance.bytes().all(|b| b.is_ascii_hexdigit()) || number == 0 {
        return Err(bad());
    }
    Ok(format!("{instance}-{number}.farc"))
}

#[cfg(windows)]
fn transform(input: &[u8], context: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let blob = |v: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: v.len() as u32,
        pbData: v.as_ptr().cast_mut(),
    };
    let src = blob(input);
    let entropy = blob(context);
    let mut dst = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // Both input buffers are borrowed through the synchronous Windows call.
    // The returned buffer is allocated by DPAPI and released once by LocalFree.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &src,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if dst.pbData.is_null() {
        return Err(bad());
    }
    let out = unsafe { std::slice::from_raw_parts(dst.pbData, dst.cbData as usize).to_vec() };
    unsafe {
        LocalFree(dst.pbData.cast());
    }
    Ok(out)
}
#[cfg(not(windows))]
fn transform(_: &[u8], _: &[u8], _: bool) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}
pub fn available() -> bool {
    let probe = b"forge-output-v1";
    transform(probe, probe, true)
        .and_then(|b| transform(&b, probe, false))
        .is_ok_and(|v| v == probe)
}

pub struct Writer {
    file: File,
    label: String,
    number: u64,
    table: Vec<u8>,
    meter: StreamMeter,
    short: bool,
    bytes: u64,
}
impl Writer {
    pub fn create(dir: &Path, instance: &str, number: u64) -> io::Result<Self> {
        let label = name(instance, number)?;
        let mut opt = OpenOptions::new();
        opt.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opt.share_mode(0);
        }
        let file = opt.open(dir.join(&label))?;
        Ok(Self {
            file,
            label,
            number,
            table: Vec::new(),
            meter: Default::default(),
            short: false,
            bytes: 0,
        })
    }
    pub fn put(&mut self, chunk: &[u8]) -> io::Result<()> {
        if self.short
            || chunk.is_empty()
            || chunk.len() > PAGE
            || self.bytes + chunk.len() as u64 > MAX_MIB << 20
        {
            return Err(bad());
        }
        self.short = chunk.len() < PAGE;
        let packed = miniz_oxide::deflate::compress_to_vec(chunk, 1);
        let (tag, data) = if packed.len() < chunk.len() {
            (1, packed.as_slice())
        } else {
            (0, chunk)
        };
        let mut input = Vec::with_capacity(data.len() + 1);
        input.push(tag);
        input.extend_from_slice(data);
        let entropy = format!(
            "forge-output-v1/{}/{}",
            self.label,
            self.table.len() / ENTRY
        );
        let stored = transform(&input, entropy.as_bytes(), true)?;
        if stored.len() > MAX_STORED {
            return Err(bad());
        }
        self.file.write_all(&stored)?;
        self.table
            .extend_from_slice(&(stored.len() as u32).to_le_bytes());
        self.table.extend_from_slice(&Sha256::digest(&stored));
        self.meter.add(chunk);
        self.bytes += chunk.len() as u64;
        Ok(())
    }
    pub fn seal(mut self, state: State) -> io::Result<Receipt> {
        self.file.write_all(&self.table)?;
        self.file.sync_all()?;
        let count = self.meter.count();
        Ok(Receipt {
            number: self.number,
            state,
            bytes: count.bytes,
            stored: self.file.metadata()?.len(),
            sha256: count.sha256,
            index_sha256: digest(&self.table),
        })
    }
}

pub struct Reader {
    file: File,
    label: String,
    receipt: Receipt,
    table: Vec<u8>,
    offsets: Vec<u64>,
}
impl Reader {
    pub fn open(dir: &Path, instance: &str, r: &Receipt) -> io::Result<Self> {
        if !r.valid() || r.state == State::Error {
            return Err(bad());
        }
        let label = name(instance, r.number)?;
        let mut opt = OpenOptions::new();
        opt.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            };
            opt.share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let mut file = opt.open(dir.join(&label))?;
        let meta = file.metadata()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(bad());
            }
        }
        if !meta.is_file() || meta.len() != r.stored {
            return Err(bad());
        }
        let entries = r.bytes.div_ceil(PAGE as u64) as usize;
        let mut table = vec![0; entries * ENTRY];
        let tail = r.stored - table.len() as u64;
        file.seek(SeekFrom::Start(tail))?;
        file.read_exact(&mut table)?;
        if digest(&table) != r.index_sha256 {
            return Err(bad());
        }
        let mut offsets = vec![0u64];
        let mut pos = 0;
        for item in table.chunks_exact(ENTRY) {
            let n = u32::from_le_bytes(item[..4].try_into().unwrap()) as usize;
            if !(1..=MAX_STORED).contains(&n) {
                return Err(bad());
            }
            pos += n as u64;
            offsets.push(pos);
        }
        if pos != tail {
            return Err(bad());
        }
        Ok(Self {
            file,
            label,
            receipt: r.clone(),
            table,
            offsets,
        })
    }
    fn page(&mut self, n: usize) -> io::Result<Vec<u8>> {
        let start = self.offsets[n];
        let mut stored = vec![0; (self.offsets[n + 1] - start) as usize];
        self.file.seek(SeekFrom::Start(start))?;
        self.file.read_exact(&mut stored)?;
        if Sha256::digest(&stored)[..] != self.table[n * ENTRY + 4..(n + 1) * ENTRY] {
            return Err(bad());
        }
        let entropy = format!("forge-output-v1/{}/{n}", self.label);
        let plain = transform(&stored, entropy.as_bytes(), false)?;
        let size = (self.receipt.bytes - n as u64 * PAGE as u64).min(PAGE as u64) as usize;
        let data = match plain.split_first() {
            Some((0, b)) => b.to_vec(),
            Some((1, b)) => {
                miniz_oxide::inflate::decompress_to_vec_with_limit(b, size).map_err(|_| bad())?
            }
            _ => return Err(bad()),
        };
        if data.len() != size {
            return Err(bad());
        }
        Ok(data)
    }
    pub fn read_at(&mut self, offset: u64, limit: usize) -> io::Result<Vec<u8>> {
        if offset > self.receipt.bytes || !(1..=PAGE).contains(&limit) {
            return Err(bad());
        }
        let mut left = (self.receipt.bytes - offset).min(limit as u64) as usize;
        let mut result = Vec::with_capacity(left);
        let mut at = offset;
        while left > 0 {
            let page = self.page((at / PAGE as u64) as usize)?;
            let from = (at % PAGE as u64) as usize;
            let n = left.min(page.len() - from);
            result.extend_from_slice(&page[from..from + n]);
            at += n as u64;
            left -= n;
        }
        Ok(result)
    }
    pub fn verify(&mut self) -> io::Result<()> {
        let mut meter = StreamMeter::default();
        for i in 0..self.offsets.len() - 1 {
            meter.add(&self.page(i)?)
        }
        if meter.count().sha256 != self.receipt.sha256 {
            return Err(bad());
        }
        Ok(())
    }
}
