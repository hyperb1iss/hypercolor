use std::cell::Cell;
use std::collections::HashMap;
use std::io::Cursor;

use super::*;

const MIB: u64 = 1024 * 1024;

/// What the objects a rebuild read asked of their readers.
#[derive(Debug, Default)]
struct ReadLedger {
    largest_request: Cell<usize>,
    bytes_read: Cell<u64>,
}

/// A reader that tells its ledger every buffer it is asked to fill.
struct LedgerReader<'a, R> {
    inner: R,
    ledger: &'a ReadLedger,
}

impl<R: Read> Read for LedgerReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ledger
            .largest_request
            .set(self.ledger.largest_request.get().max(buf.len()));
        let read = self.inner.read(buf)?;
        self.ledger
            .bytes_read
            .set(self.ledger.bytes_read.get() + bytes_len(&buf[..read]));
        Ok(read)
    }
}

/// Write `byte_len` zero bytes at `path` without holding them in memory.
fn write_zero_object(path: &Path, byte_len: u64) {
    fs::create_dir_all(path.parent().expect("object shard")).expect("create shard");
    File::create(path)
        .expect("create object")
        .set_len(byte_len)
        .expect("size object");
}

fn zero_hash(byte_len: u64) -> String {
    let byte_len = usize::try_from(byte_len).expect("test object fits in memory");
    AssetLibrary::hash_bytes(&vec![0_u8; byte_len])
}

/// Rebuild a library holding one `byte_len` object under its own name and a
/// half-size object under the wrong name, reading every object through a
/// ledger.
fn rebuild_through_ledger(byte_len: u64) -> ReadLedger {
    let tempdir = tempfile::tempdir().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");

    let named_hash = zero_hash(byte_len);
    write_zero_object(
        &library.object_path_for_hash(&named_hash).expect("path"),
        byte_len,
    );
    let misnamed_len = byte_len / 2;
    let misnamed_hash = zero_hash(misnamed_len);
    let wrong_hash = "f".repeat(64);
    write_zero_object(
        &library.object_path_for_hash(&wrong_hash).expect("path"),
        misnamed_len,
    );

    let ledger = ReadLedger::default();
    library
        .reconcile_from_disk_with(false, &mut |path: &Path| {
            File::open(path).map(|inner| LedgerReader {
                inner,
                ledger: &ledger,
            })
        })
        .expect("rebuild index");

    let lengths: HashMap<&str, u64> = library
        .records()
        .iter()
        .map(|record| (record.hash_sha256.as_str(), record.byte_len))
        .collect();
    assert_eq!(lengths.get(named_hash.as_str()), Some(&byte_len));
    assert_eq!(lengths.get(misnamed_hash.as_str()), Some(&misnamed_len));
    let restaged = library
        .object_path_for_hash(&misnamed_hash)
        .expect("restaged path");
    assert_eq!(
        fs::metadata(restaged).expect("restaged object").len(),
        misnamed_len
    );
    // Every byte came through the ledger: the named object once, and the
    // misnamed one twice, to hash it and then to copy it.
    assert_eq!(ledger.bytes_read.get(), byte_len + 2 * misnamed_len);
    ledger
}

#[test]
fn rebuild_reads_objects_a_chunk_at_a_time_whatever_their_size() {
    let small = rebuild_through_ledger(MIB + 3);
    let large = rebuild_through_ledger(8 * MIB + 3);

    assert!(small.largest_request.get() <= OBJECT_CHUNK_BYTES);
    assert_eq!(
        large.largest_request.get(),
        small.largest_request.get(),
        "an eight times larger object must not ask for a larger buffer"
    );
}

#[test]
fn restaging_lands_an_object_under_the_hash_of_what_it_copied() {
    let tempdir = tempfile::tempdir().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let wrong_hash = "e".repeat(64);
    let misnamed_path = library.object_path_for_hash(&wrong_hash).expect("path");
    fs::create_dir_all(misnamed_path.parent().expect("shard")).expect("shard");
    fs::write(&misnamed_path, b"what discovery hashed").expect("write object");
    let rewritten = b"what the copy read".to_vec();

    // The object changes between the pass that hashes it and the copy.
    let opens = Cell::new(0_u32);
    let events = library
        .reconcile_from_disk_with(false, &mut |path: &Path| {
            opens.set(opens.get() + 1);
            let bytes = if opens.get() == 1 {
                fs::read(path)?
            } else {
                rewritten.clone()
            };
            Ok(Cursor::new(bytes))
        })
        .expect("rebuild index");

    let copied_hash = AssetLibrary::hash_bytes(&rewritten);
    let copied_path = library.object_path_for_hash(&copied_hash).expect("path");
    assert_eq!(fs::read(copied_path).expect("copied object"), rewritten);
    assert!(
        !library
            .object_path_for_hash(&AssetLibrary::hash_bytes(b"what discovery hashed"))
            .expect("path")
            .exists(),
        "nothing lands under a hash its bytes do not have"
    );
    assert_eq!(library.records().len(), 1);
    assert_eq!(library.records()[0].hash_sha256, copied_hash);
    assert_eq!(library.records()[0].byte_len, bytes_len(&rewritten));
    assert!(matches!(events.as_slice(), [AssetEvent::Added { .. }]));
}
