//! Exercise the Redox resource implementation without registering a mount.
#![cfg(feature = "std")]
extern crate alloc;
pub use redoxfs::{Disk, Node, Transaction, TreePtr, BLOCK_SIZE};
use redoxfs::{DiskMemory, FileSystem};

#[path = "../src/mount/redox/resource.rs"]
pub mod resource;
use resource::{FileResource, Fmaps, Resource};
use syscall::{EBADF, O_APPEND, O_RDONLY, O_RDWR, O_WRONLY};

// Keep timestamps deterministic without asking the isolated interpreter for host time.
fn now() -> std::time::Duration {
    std::time::Duration::from_secs(2)
}

#[test]
fn independent_file_handles() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| pollster::block_on(scenario()))
        .unwrap()
        .join()
        .unwrap();
}

async fn scenario() {
    let mut fs = FileSystem::create(DiskMemory::new(8 << 20), None, 1, 0)
        .await
        .unwrap();
    let root = TreePtr::root();
    let ptr = fs
        .tx(async |tx| {
            Ok(tx
                .create_node(root, "entry", Node::MODE_FILE, 1, 0)
                .await?
                .ptr())
        })
        .await
        .unwrap();
    let handle = |flags| FileResource::new("entry".into(), Some(root), ptr, flags, 0);
    let mut maps = Fmaps::new();
    let mut writer = handle(O_RDWR);
    let mut reader = handle(O_RDONLY);
    let mut append = handle(O_WRONLY | O_APPEND);
    let mut buf = [0; 6];
    fs.tx(async |tx| {
        assert_eq!(writer.write(&mut maps, b"abcd", 0, tx)?, 4);
        assert_eq!(reader.read(&mut maps, &mut buf[..2], 1, tx)?, 2);
        assert_eq!(&buf[..2], b"bc");
        assert_eq!(
            reader.write(&mut maps, b"no", 0, tx).unwrap_err().errno,
            EBADF
        );
        assert_eq!(
            append.read(&mut maps, &mut buf, 0, tx).unwrap_err().errno,
            EBADF
        );
        assert_eq!(append.write(&mut maps, b"ef", 0, tx)?, 2);
        assert_eq!(writer.write(&mut maps, b"Z", 2, tx)?, 1);
        assert_eq!(reader.fsize(tx)?, 6);
        Ok(())
    })
    .await
    .unwrap();
    let mut fs = FileSystem::open(fs.disk, None, Some(0), false)
        .await
        .unwrap();
    fs.tx(async |tx| {
        let node = tx.find_node(root, "entry").await?;
        let mut reopened = FileResource::new("entry".into(), Some(root), node.ptr(), O_RDONLY, 0);
        assert_eq!(reopened.read(&mut maps, &mut buf, 0, tx)?, 6);
        assert_eq!(&buf, b"abZdef");
        assert_eq!(reopened.read(&mut maps, &mut buf, 6, tx)?, 0);
        Ok(())
    })
    .await
    .unwrap();
}
