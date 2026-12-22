//! Cross-process exerciser. Never launches a model. stdout=data, stderr=live, stdin=control.
use next_native::{
    archive,
    live::{self, Cue, Kind, Sample},
};
use std::{
    env,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Result<T> = io::Result<T>;
fn err(s: &str) -> io::Error {
    io::Error::other(s)
}
const READY: u64 = 1;
const PROGRESS: u64 = 2;
const ACK: u64 = 3;
const END: u64 = 4;
const PERIOD: u64 = 50_000;
const SIZE: usize = 8192;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64
}
fn until(t: u64) {
    let n = now();
    if t > n {
        thread::sleep(Duration::from_micros(t - n))
    }
}
fn send(w: &mut impl Write, values: [u64; 4]) -> Result<()> {
    let mut bytes = [0; 32];
    for (v, d) in values.into_iter().zip(bytes.as_chunks_mut::<8>().0) {
        d.copy_from_slice(&v.to_le_bytes())
    }
    w.write_all(&bytes)?;
    w.flush()
}
fn recv(r: &mut impl Read) -> Result<[u64; 4]> {
    let mut bytes = [0; 32];
    r.read_exact(&mut bytes)?;
    Ok(std::array::from_fn(|i| {
        u64::from_le_bytes(bytes[8 * i..8 * i + 8].try_into().unwrap())
    }))
}

fn worker(lane: u64) -> Result<()> {
    let live = Arc::new(Mutex::new(io::stderr()));
    let mut control = io::stdin().lock();
    send(&mut *live.lock().unwrap(), [READY, lane, 0, 0])?;
    let [start, seconds, hz, _] = recv(&mut control)?;
    let events = live.clone();
    let ticks = thread::spawn(move || -> Result<()> {
        for i in 0..seconds * 1_000_000 / PERIOD {
            let due = start + i * PERIOD;
            until(due);
            send(&mut *events.lock().unwrap(), [PROGRESS, i, due, now()])?;
        }
        Ok(())
    });
    let bulk = thread::spawn(move || -> Result<()> {
        let mut dst = io::stdout().lock();
        let mut buf = [(lane + 33) as u8; SIZE];
        buf[8..16].copy_from_slice(&lane.to_le_bytes());
        for i in 0..hz * seconds {
            until(start + i * 1_000_000 / hz);
            buf[..8].copy_from_slice(&i.to_le_bytes());
            dst.write_all(&buf)?;
        }
        dst.flush()
    });
    loop {
        let [id, sent, _, _] = recv(&mut control)?;
        if id == 0 {
            break;
        }
        let got = now();
        send(&mut *live.lock().unwrap(), [ACK, id, sent, got])?;
    }
    ticks.join().map_err(|_| err("live failure"))??;
    bulk.join().map_err(|_| err("bulk failure"))??;
    send(&mut *live.lock().unwrap(), [END, lane, 0, 0])
}

struct Sink {
    trace: Option<File>,
    out: BufWriter<File>,
    stall: u64,
    delayed: bool,
    block_at: u64,
    t: u64,
}
impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        if !self.delayed && self.stall > 0 && self.t >= self.block_at {
            self.delayed = true;
            let began = now();
            thread::sleep(Duration::from_millis(self.stall));
            if let Some(trace) = &mut self.trace {
                writeln!(trace, "{began},{}", now())?;
            }
        }
        let n = self.out.write(b)?;
        self.t += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()?;
        self.out.get_ref().sync_all()
    }
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
type Job<T> = thread::JoinHandle<Result<T>>;
struct Lane {
    child: Process,
    signal: Job<()>,
    data: Job<archive::Count>,
    fast: live::Reader,
    slow: live::Reader,
}
fn launch(
    dir: &Path,
    i: u64,
    seconds: u64,
    hz: u64,
    stall: u64,
    ready: mpsc::Sender<u64>,
) -> Result<Lane> {
    let dst = File::create_new(dir.join(format!("lane-{i}.nx")))?;
    let mut cmd = Command::new(env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = Process(
        cmd.arg("--worker")
            .arg(i.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut wire = child.0.stderr.take().unwrap();
    let raw = child.0.stdout.take().unwrap();
    let (publisher, view) = live::channel(512);
    let signal = thread::spawn(move || {
        if recv(&mut wire)? != [READY, i, 0, 0] {
            return Err(err("worker protocol"));
        }
        ready.send(i).map_err(|_| err("startup abandoned"))?;
        loop {
            let [kind, id, base, born] = recv(&mut wire)?;
            if kind == END {
                return Ok(());
            }
            let kind = match kind {
                PROGRESS => Kind::Progress,
                ACK => Kind::Ack,
                _ => return Err(err("unknown message")),
            };
            publisher.emit(Cue {
                kind,
                revision: 1,
                tick: now(),
                reference: id,
                value: born,
            });
            // The progress deadline is derived from its id; ACK start is fixed by the main thread.
            if base > born {
                return Err(err("clock regression"));
            }
        }
    });
    let limit = seconds * hz * SIZE as u64;
    let trace = if stall > 0 {
        Some(File::create_new(dir.join("stall.csv"))?)
    } else {
        None
    };
    let data = thread::spawn(move || {
        archive::capture(
            raw,
            Sink {
                trace,
                out: BufWriter::with_capacity(131072, dst),
                stall,
                delayed: false,
                t: 0,
                block_at: limit / 3,
            },
            4,
            limit,
        )
    });
    Ok(Lane {
        child,
        signal,
        data,
        fast: view.subscribe(),
        slow: view.subscribe(),
    })
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Row {
    lane: usize,
    kind: Kind,
    id: u64,
    due: u64,
    born: u64,
    captured: u64,
    seen: u64,
}
fn monitor(
    reader: &mut live::Reader,
    i: usize,
    rows: &mut Vec<Row>,
    start: u64,
    commands: &[u64],
) -> Result<()> {
    let mut buf = [Sample::default(); 64];
    loop {
        let batch = reader.poll(&mut buf);
        let seen = now();
        if batch.skipped > 0 {
            return Err(err("subscriber gap"));
        }
        for sample in &buf[..batch.count] {
            let q = sample.cue;
            let due = if q.kind == Kind::Progress {
                start + q.reference * PERIOD
            } else {
                *commands
                    .get(q.reference as usize)
                    .ok_or_else(|| err("unknown control"))?
            };
            if due > q.value || q.value > q.tick || q.tick > seen {
                return Err(err("clock regression"));
            }
            rows.push(Row {
                lane: i,
                kind: q.kind,
                id: q.reference,
                due,
                born: q.value,
                captured: q.tick,
                seen,
            });
        }
        if batch.pending == 0 {
            return Ok(());
        }
    }
}
fn stats(name: &str, values: impl Iterator<Item = u64>) {
    let mut v: Vec<_> = values.collect();
    v.sort_unstable();
    let p = |n: usize| v[(v.len() * n).div_ceil(1000) - 1];
    println!(
        "{name} count={} p50={} p95={} p99={} p999={} max={} over1s={} us",
        v.len(),
        p(500),
        p(950),
        p(990),
        p(999),
        p(1000),
        v.iter().filter(|&&x| x > 1_000_000).count()
    );
}
fn data_check(path: &Path, lane: u64, total: u64) -> Result<()> {
    let mut pos = 0u64;
    let mut b = [0u8; SIZE];
    let mut filled = 0;
    let c = archive::verify(BufReader::new(File::open(path)?), |_, mut bytes| {
        while !bytes.is_empty() {
            let n = (SIZE - filled).min(bytes.len());
            b[filled..filled + n].copy_from_slice(&bytes[..n]);
            filled += n;
            bytes = &bytes[n..];
            if filled == SIZE {
                if b[..8] != pos.to_le_bytes()
                    || b[8..16] != lane.to_le_bytes()
                    || b[16..].iter().any(|x| *x != (lane + 33) as u8)
                {
                    return Err(err("output mismatch"));
                }
                filled = 0;
                pos += 1;
            }
        }
        Ok(())
    })?;
    if filled != 0 || pos != total || c.bytes != total * SIZE as u64 {
        return Err(err("incomplete output"));
    }
    Ok(())
}

fn bench(dir: &Path, n: usize, seconds: u64, hz: u64, stall: u64) -> Result<()> {
    if !(1..=32).contains(&n)
        || !(2..=900).contains(&seconds)
        || !(1..=4096).contains(&hz)
        || stall > 10000
    {
        return Err(err(
            "limits: 1..32 lanes, 2..900 seconds, 1..4096 blocks/sec, stall <=10000ms",
        ));
    }
    fs::create_dir(dir)?;
    let (tx, rx) = mpsc::channel();
    let mut lanes = Vec::new();
    for i in 0..n {
        lanes.push(launch(
            dir,
            i as u64,
            seconds,
            hz,
            if i == 0 { stall } else { 0 },
            tx.clone(),
        )?)
    }
    drop(tx);
    for _ in 0..n {
        rx.recv_timeout(Duration::from_secs(15))
            .map_err(|_| err("startup timed out"))?;
    }
    let start = now() + 300_000;
    let stop = start + seconds * 1_000_000;
    println!(
        "START lanes={n} seconds={seconds} blocks_per_sec={hz} stall_ms={stall} start_us={start}"
    );
    for lane in &mut lanes {
        send(
            lane.child.0.stdin.as_mut().unwrap(),
            [start, seconds, hz, 0],
        )?
    }
    let mut commands = vec![vec![0u64]; n];
    let mut fast = Vec::new();
    let mut slow = Vec::new();
    let mut next_slow = start;
    let mut next_command = start + 250_000;
    let mut stopped = false;
    let began = Instant::now();
    loop {
        let time = now();
        if time >= next_command && next_command < stop {
            for (i, lane) in lanes.iter_mut().enumerate() {
                let sent = now();
                let id = commands[i].len() as u64;
                commands[i].push(sent);
                send(lane.child.0.stdin.as_mut().unwrap(), [id, sent, 0, 0])?;
            }
            next_command += 500_000;
        }
        if time >= stop && !stopped {
            for lane in &mut lanes {
                send(lane.child.0.stdin.as_mut().unwrap(), [0; 4])?
            }
            stopped = true;
        }
        let done = stopped
            && lanes
                .iter()
                .all(|l| l.signal.is_finished() && l.data.is_finished());
        for (i, l) in lanes.iter_mut().enumerate() {
            monitor(&mut l.fast, i, &mut fast, start, &commands[i])?;
            if time >= next_slow || done {
                monitor(&mut l.slow, i, &mut slow, start, &commands[i])?;
            }
        }
        if time >= next_slow {
            next_slow = time + 2_500_000
        }
        if done {
            break;
        }
        if began.elapsed() > Duration::from_secs(seconds + 25) {
            return Err(err("drain timeout"));
        }
        thread::sleep(Duration::from_millis(2));
    }
    let elapsed = now() - start;
    for mut l in lanes {
        l.signal
            .join()
            .map_err(|_| err("signal thread panicked"))??;
        let c = l
            .data
            .join()
            .map_err(|_| err("archive thread panicked"))??;
        if c.bytes != seconds * hz * SIZE as u64 || !l.child.0.wait_with_limit()? {
            return Err(err("worker incomplete"));
        }
    }
    let key = |r: &Row| (r.lane, r.kind as u16, r.id);
    fast.sort_unstable_by_key(key);
    slow.sort_unstable_by_key(key);
    if fast.len() != slow.len()
        || fast
            .iter()
            .zip(&slow)
            .any(|(x, y)| Row { seen: y.seen, ..*x } != *y)
    {
        return Err(err("reader disagreement"));
    }
    let mut file = BufWriter::new(File::create_new(dir.join("events.csv"))?);
    writeln!(
        file,
        "lane,kind,id,due_us,source_us,captured_us,seen_us,slow_us"
    )?;
    for (x, y) in fast.iter().zip(&slow) {
        writeln!(
            file,
            "{},{:?},{},{},{},{},{},{}",
            x.lane, x.kind, x.id, x.due, x.born, x.captured, x.seen, y.seen
        )?;
    }
    file.flush()?;
    for i in 0..n {
        for k in [Kind::Progress, Kind::Ack] {
            let actual = fast
                .iter()
                .filter(|r| r.lane == i && r.kind == k)
                .map(|r| r.id);
            let expected = if k == Kind::Progress {
                0..seconds * 1_000_000 / PERIOD
            } else {
                1..seconds * 2 + 1
            };
            if !actual.eq(expected) {
                return Err(err("unexpected event IDs"));
            }
        }
        data_check(&dir.join(format!("lane-{i}.nx")), i as u64, hz * seconds)?;
    }
    let marks = || fast.iter().filter(|x| x.kind == Kind::Progress);
    let acks = || fast.iter().filter(|x| x.kind == Kind::Ack);
    stats("deadline_to_visible", marks().map(|x| x.seen - x.due));
    stats("sent_to_visible", marks().map(|x| x.seen - x.born));
    stats("captured_to_visible", marks().map(|x| x.seen - x.captured));
    stats("control_to_worker", acks().map(|x| x.born - x.due));
    stats("control_roundtrip", acks().map(|x| x.seen - x.due));
    println!(
        "PASS elapsed_us={elapsed} bytes={} verified exact data, fast and slow subscribers",
        n as u64 * seconds * hz * SIZE as u64
    );
    Ok(())
}
trait WaitLimit {
    fn wait_with_limit(&mut self) -> Result<bool>;
}
impl WaitLimit for Child {
    fn wait_with_limit(&mut self) -> Result<bool> {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(2) {
            if let Some(result) = self.try_wait()? {
                return Ok(result.success());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(false)
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    if args.len() == 3 && args[1] == "--worker" {
        return worker(args[2].parse().map_err(|_| err("lane"))?);
    }
    if args.len() != 6 {
        return Err(err(
            "next-load NEW_DIR LANES SECONDS BLOCKS_PER_SECOND STALL_FIRST_WRITER_MS",
        ));
    }
    let p = |i: usize| args[i].parse::<u64>().map_err(|_| err("expected number"));
    bench(Path::new(&args[1]), p(2)? as usize, p(3)?, p(4)?, p(5)?)
}
