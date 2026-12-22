//! Append-only per-request telemetry. The model reader never waits for a controller.
use anyhow::{Result, ensure};
#[cfg(feature = "online")]
use next_native::live::Sample;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
pub const STRIDE: usize = 32;
#[cfg(feature = "online")]
pub fn append(file: &mut File, ms: &[Sample], read: u64) -> Result<()> {
    use std::io::Write;
    let mut bytes = [0u8; 64 * STRIDE];
    for (slot, s) in bytes.as_chunks_mut::<STRIDE>().0.iter_mut().zip(ms) {
        for (word, num) in
            slot.as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip([s.seq, s.cue.tick, read, s.cue.kind as u64])
        {
            word.copy_from_slice(&num.to_le_bytes());
        }
    }
    file.write_all(&bytes[..ms.len() * STRIDE])?;
    Ok(())
}
/// First eight bytes are a zero-based record offset, followed by a UTF-8 ticket.
pub fn window(home: &Path, input: &[u8]) -> Result<Vec<u8>> {
    let (k, offset) = cursor(input)?;
    let mut f = File::open(home.join(format!("{k}.nxl")))?;
    read_page(&mut f, offset)
}
fn cursor(input: &[u8]) -> Result<(&str, u64)> {
    ensure!((9..=108).contains(&input.len()), "wrong cursor size");
    let k = std::str::from_utf8(&input[8..])?;
    ensure!(
        k.starts_with("t-") && k.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c)),
        "invalid ticket"
    );
    let offset = u64::from_le_bytes(input[..8].try_into()?)
        .checked_mul(STRIDE as u64)
        .ok_or_else(|| anyhow::anyhow!("invalid offset"))?;
    Ok((k, offset))
}
fn read_page(f: &mut File, offset: u64) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    f.take((STRIDE * 256) as u64).read_to_end(&mut bytes)?;
    bytes.truncate(bytes.len() / STRIDE * STRIDE);
    Ok(bytes)
}

/// Persistent binary observer. The caller owns all offsets and can retry the whole
/// page after disconnect without losing progress. No background work when idle.
#[derive(Default)]
pub struct Observer(std::collections::BTreeMap<String, File>);
impl Observer {
    pub fn pages(&mut self, home: &Path, mut input: &[u8]) -> Result<Vec<u8>> {
        let mut cursors = std::collections::BTreeMap::new();
        let mut order = Vec::new();
        while !input.is_empty() {
            let n = input[0] as usize;
            ensure!(n < input.len() && order.len() < 32, "invalid cursor frame");
            let (key, pos) = cursor(&input[1..=n])?;
            ensure!(cursors.insert(key, pos).is_none(), "duplicate cursor");
            order.push(key);
            input = &input[n + 1..];
        }
        self.0.retain(|k, _| cursors.contains_key(k.as_str()));
        let mut out = Vec::new();
        for key in order {
            if !self.0.contains_key(key) {
                self.0
                    .insert(key.into(), File::open(home.join(format!("{key}.nxl")))?);
            }
            let f = self.0.get_mut(key).unwrap();
            let bytes = read_page(f, cursors[key])?;
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
        }
        Ok(out)
    }
}
