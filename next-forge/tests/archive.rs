#![cfg(windows)]
use forge_observer::archive::{PAGE, Reader, State, Writer};
use std::fs;
use uuid::Uuid;

#[test]
fn binary_round_trip_and_archive_identity() -> std::io::Result<()> {
    let instance = Uuid::new_v4().simple().to_string();
    let dir = std::env::temp_dir().join(format!("forge-page-test-{instance}"));
    fs::create_dir(&dir)?;
    let mut seed = 587842742u32;
    let mut binary = vec![0; PAGE * 2 + 31];
    for b in &mut binary {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *b = seed as u8;
    }
    binary[PAGE - 1..PAGE + 2].copy_from_slice("世".as_bytes());
    let mut writer = Writer::create(&dir, &instance, 1)?;
    assert!(Writer::create(&dir, &instance, 1).is_err());
    assert!(Writer::create(&dir, "../", 1).is_err());
    assert!(writer.put(&[]).is_err());
    assert!(writer.put(&binary).is_err());
    for chunk in binary.chunks(PAGE) {
        writer.put(chunk)?;
    }
    assert!(writer.put(&[0]).is_err());
    let mut receipt = writer.seal(State::Sealed)?;
    assert!(receipt.stored > receipt.bytes);
    let source = dir.join(format!("{instance}-1.farc"));
    let copy = dir.join(format!("{instance}-2.farc"));
    {
        let mut reader = Reader::open(&dir, &instance, &receipt)?;
        reader.verify()?;
        assert_eq!(reader.read_at((PAGE - 1) as u64, 3)?, "世".as_bytes());
        assert_eq!(
            reader.read_at((PAGE + 5) as u64, PAGE)?,
            binary[PAGE + 5..2 * PAGE + 5]
        );
        assert!(reader.read_at(u64::MAX, 1).is_err());
        assert!(reader.read_at(0, PAGE + 1).is_err());
        assert!(fs::write(&source, []).is_err());
    }
    fs::copy(&source, &copy)?;
    receipt.number = 2;
    assert!(Reader::open(&dir, &instance, &receipt)?.verify().is_err());
    fs::remove_file(&copy)?;
    fs::remove_file(&source)?;
    let empty = Writer::create(&dir, &instance, 1)?.seal(State::Sealed)?;
    let mut reader = Reader::open(&dir, &instance, &empty)?;
    reader.verify()?;
    assert!(reader.read_at(0, PAGE)?.is_empty());
    drop(reader);
    fs::remove_file(source)?;
    fs::remove_dir(dir)
}
