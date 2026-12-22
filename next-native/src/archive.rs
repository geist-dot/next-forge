//! Private per-stream byte path. Sequence, length and CRC-32 in little endian.
//! Only an explicit seal followed by EOF represents a complete stream.
use std::{
    io::{self, Read, Write},
    sync::mpsc::sync_channel,
    thread,
};

const MAGIC: &[u8; 8] = b"NXRAW001";
pub const BLOCK: usize = 65536;
const fn table() -> [u32; 256] {
    let mut t = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut i = 0;
        while i < 8 {
            c = if c & 1 != 0 {
                0xedb88320 ^ (c >> 1)
            } else {
                c >> 1
            };
            i += 1
        }
        t[n] = c;
        n += 1
    }
    t
}
const TABLE: [u32; 256] = table();
fn crc(data: &[u8]) -> u32 {
    !data
        .iter()
        .fold(u32::MAX, |c, &x| TABLE[((c as u8) ^ x) as usize] ^ (c >> 8))
}
fn bad(note: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, note)
}
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Count {
    pub blocks: u64,
    pub bytes: u64,
}
fn header(seq: u64, len: u32, hash: u32) -> [u8; 16] {
    let mut b = [0; 16];
    b[..8].copy_from_slice(&seq.to_le_bytes());
    b[8..12].copy_from_slice(&len.to_le_bytes());
    b[12..].copy_from_slice(&hash.to_le_bytes());
    b
}
enum Packet {
    Data(Box<[u8]>, usize),
    Seal,
}
/// Read directly into a recycled block. Only the archive thread computes checksums.
/// A full pool backpressures this source alone. No disk or global queue is on the control path.
pub fn capture<R: Read, W: Write + Send>(
    mut input: R,
    mut out: W,
    slots: usize,
    limit: u64,
) -> io::Result<Count> {
    if !(1..=128).contains(&slots) {
        return Err(bad("invalid pool size"));
    }
    let (free, pool) = sync_channel(slots);
    let (push, ready) = sync_channel(slots);
    for _ in 0..slots {
        free.send(vec![0u8; BLOCK].into_boxed_slice()).unwrap();
    }
    thread::scope(|scope| {
        let writer = scope.spawn(move || -> io::Result<Count> {
            let mut count = Count::default();
            out.write_all(MAGIC)?;
            for frame in ready {
                match frame {
                    Packet::Data(b, n) => {
                        out.write_all(&header(count.blocks, n as u32, crc(&b[..n])))?;
                        out.write_all(&b[..n])?;
                        count.blocks += 1;
                        count.bytes += n as u64;
                        let _ = free.send(b);
                    }
                    Packet::Seal => {
                        out.write_all(&header(count.blocks, 0, crc(&count.bytes.to_le_bytes())))?;
                        out.flush()?;
                        return Ok(count);
                    }
                }
            }
            Err(bad("stream aborted before seal"))
        });
        let received = (|| -> io::Result<()> {
            let mut bytes = 0u64;
            while let Ok(mut b) = pool.recv() {
                let n = loop {
                    match input.read(&mut b) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        r => break r?,
                    }
                };
                if n == 0 {
                    let _ = push.send(Packet::Seal);
                    break;
                }
                bytes = bytes
                    .checked_add(n as u64)
                    .filter(|&x| x <= limit)
                    .ok_or_else(|| bad("archive byte limit reached"))?;
                if push.send(Packet::Data(b, n)).is_err() {
                    break;
                }
            }
            Ok(())
        })();
        drop(push);
        drop(pool);
        let written = writer
            .join()
            .map_err(|_| io::Error::other("archive writer failed"))?;
        received?;
        written
    })
}

/// The visitor observes individually checked blocks. Commit derived results only on Ok.
pub fn verify(
    mut input: impl Read,
    mut visit: impl FnMut(u64, &[u8]) -> io::Result<()>,
) -> io::Result<Count> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(bad("unknown stream"));
    }
    let mut c = Count::default();
    let mut b = vec![0; BLOCK];
    loop {
        let mut h = [0; 16];
        input.read_exact(&mut h)?;
        let seq = u64::from_le_bytes(h[..8].try_into().unwrap());
        let n = u32::from_le_bytes(h[8..12].try_into().unwrap()) as usize;
        let expected = u32::from_le_bytes(h[12..].try_into().unwrap());
        if seq != c.blocks || n > BLOCK {
            return Err(bad("wrong sequence or length"));
        }
        if n == 0 {
            if expected != crc(&c.bytes.to_le_bytes()) || input.read(&mut b[..1])? != 0 {
                return Err(bad("invalid stream seal"));
            }
            return Ok(c);
        }
        input.read_exact(&mut b[..n])?;
        if crc(&b[..n]) != expected {
            return Err(bad("checksum mismatch"));
        }
        visit(seq, &b[..n])?;
        c.blocks += 1;
        c.bytes += n as u64;
    }
}
