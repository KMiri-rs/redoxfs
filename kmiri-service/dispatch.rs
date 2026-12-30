extern crate alloc;
use redox_scheme::{
    scheme::{SchemeState, SchemeSync},
    Request, RequestKind, Response, Socket,
};
use redoxfs::DiskMemory;
pub use redoxfs::{Disk, FileSystem, Node, Transaction, TreeData, TreePtr, BLOCK_SIZE};
use syscall::{
    schemev2::{Cqe, CqeOpcode, NewFdFlags, Opcode, Sqe},
    Error, Result,
};

#[path = "../src/mount/redox/resource.rs"]
pub mod resource;
#[path = "../src/mount/redox/scheme.rs"]
pub mod scheme;

pub struct Services<'a>(core::marker::PhantomData<&'a Socket>);
impl Services<'_> {
    fn socket(&self) -> Result<&Socket> {
        Err(Error::new(syscall::ENODEV))
    }
    fn credentials(&self) -> Result<&libredox::Fd> {
        Err(Error::new(syscall::ENODEV))
    }
}
fn now() -> std::time::Duration {
    std::time::Duration::from_secs(2)
}

type Server = scheme::FileScheme<'static, DiskMemory>;

fn new_server() -> Server {
    #[cfg(not(miri))]
    let fs = pollster::block_on(FileSystem::create(DiskMemory::new(8 << 20), None, 1, 0)).unwrap();
    #[cfg(miri)]
    let fs = pollster::block_on(FileSystem::create_test_volume(
        DiskMemory::new(8 << 20),
        *b"RedoxFS test vol",
    ))
    .unwrap();
    scheme::FileScheme::new(
        "disk".into(),
        "/scheme/disk".into(),
        fs,
        Services(core::marker::PhantomData),
    )
    .unwrap()
}

// Only these operations have a single byte buffer (or none). Bind the
// pointer here, after validating the operation and length, for every caller.
fn dispatch(
    server: &mut Server,
    state: &mut SchemeState,
    mut sqe: Sqe,
    buf: &mut [u8],
) -> Result<(usize, Option<Cqe>)> {
    let op = Opcode::try_from_raw(sqe.opcode).unwrap();
    assert_eq!(sqe.args[2], buf.len() as u64);
    match op {
        Opcode::OpenAt | Opcode::UnlinkAt => {
            core::str::from_utf8(buf).unwrap();
        }
        Opcode::CloseMsg => assert!(buf.is_empty()),
        Opcode::StdFsCall => {
            use syscall::StdFsCallKind::{Fsync, Ftruncate};
            assert!(buf.is_empty());
            assert!(sqe.args[3] == Fsync as u64 || sqe.args[3] == Ftruncate as u64);
        }
        Opcode::Read | Opcode::Write => (),
        _ => panic!("unsupported request"),
    }
    assert!(sqe.sqe_flags.is_empty());
    sqe.args[1] = buf.as_mut_ptr() as u64;
    let tag = sqe.tag;
    // SAFETY: Request and Response are transparent wrappers in redox-scheme 0.12.
    // Each packet has a live, exclusive buffer until synchronous
    // dispatch completes. All OpenAt inputs below are UTF-8.
    let request = unsafe { core::mem::transmute::<Sqe, Request>(sqe) };
    match request.kind() {
        RequestKind::Call(call) => {
            let response = call.handle_sync(server, state);
            let cqe = unsafe { core::mem::transmute::<Response, Cqe>(response) };
            assert_eq!(cqe.tag, tag);
            assert_eq!(cqe.flags, CqeOpcode::RespondRegular as u8);
            let result = Error::demux(cqe.result as usize)?;
            if matches!(op, Opcode::OpenAt) {
                assert_eq!(cqe.extra_raw[0], NewFdFlags::POSITIONED.bits());
            }
            Ok((result, Some(cqe)))
        }
        RequestKind::OnClose { id, .. } => {
            server.on_close(id);
            Ok((0, None))
        }
        _ => panic!("unexpected request kind"),
    }
}
