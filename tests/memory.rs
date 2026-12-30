//! Disk-backed transactions without FUSE, host files or a Redox kernel.
use redoxfs::{DiskMemory, FileSystem, Node, TreePtr, BLOCK_SIZE};
use syscall::error::{EEXIST, ENOENT};

#[test]
fn reopen_after_rename_and_delete() {
    // The unoptimized async transaction state includes several block buffers.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| pollster::block_on(scenario()))
        .unwrap()
        .join()
        .unwrap();
}

async fn scenario() {
    let disk = DiskMemory::new(8 * 1024 * 1024);
    let mut fs = FileSystem::create(disk, None, 1, 0).await.unwrap();
    let root = TreePtr::root();
    let free = fs.allocator().free();
    let dir = fs
        .tx(async |tx| {
            Ok(tx
                .create_node(root, "dir", Node::MODE_DIR, 1, 0)
                .await?
                .ptr())
        })
        .await
        .unwrap();
    let file = fs
        .tx(async |tx| {
            Ok(tx
                .create_node(dir, "old", Node::MODE_FILE, 1, 0)
                .await?
                .ptr())
        })
        .await
        .unwrap();
    let before = fs.allocator().free();
    let duplicate = fs
        .tx(async |tx| tx.create_node(dir, "old", Node::MODE_FILE, 1, 0).await)
        .await;
    assert_eq!(duplicate.unwrap_err().errno, EEXIST);
    assert_eq!(fs.allocator().free(), before);
    let offset = BLOCK_SIZE - 3;
    let data = b"across blocks";
    assert_eq!(
        fs.tx(async |tx| tx.write_node(file, offset, data, 2, 0).await)
            .await
            .unwrap(),
        data.len()
    );
    fs.tx(async |tx| tx.rename_node(dir, "old", dir, "new").await)
        .await
        .unwrap();
    assert!(fs.allocator().free() < free);

    let mut fs = FileSystem::open(fs.disk, None, Some(0), false)
        .await
        .unwrap();
    fs.tx(async |tx| {
        let dir = tx.find_node(root, "dir").await?.ptr();
        assert_eq!(tx.find_node(dir, "old").await.unwrap_err().errno, ENOENT);
        let file = tx.find_node(dir, "new").await?;
        assert_eq!(file.data().size(), offset + data.len() as u64);
        let mut out = [0; 13];
        assert_eq!(
            tx.read_node(file.ptr(), offset, &mut out, 3, 0).await?,
            data.len()
        );
        assert_eq!(&out, data);
        tx.remove_node(dir, "new", Node::MODE_FILE).await?;
        Ok(())
    })
    .await
    .unwrap();
    let mut fs = FileSystem::open(fs.disk, None, Some(0), false)
        .await
        .unwrap();
    assert_eq!(
        fs.tx(async |tx| tx.find_node(dir, "new").await)
            .await
            .unwrap_err()
            .errno,
        ENOENT
    );
}
