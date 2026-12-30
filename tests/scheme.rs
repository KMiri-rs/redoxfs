//! Submit Redox scheme packets directly to the server. No live process manager
//! or scheme socket exists in this isolated fixture.
#![cfg(all(miri, feature = "std", feature = "log"))]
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
    let fs = pollster::block_on(FileSystem::create(DiskMemory::new(8 << 20), None, 1, 0)).unwrap();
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

#[test]
fn scheme_roundtrip() {
    let mut server = new_server();
    let root = server.scheme_root().unwrap();
    let mut state = SchemeState::new();
    let mut tag = 0;
    let mut send = |op: Opcode, fd: usize, buf: &mut [u8], arg: usize, uid: u32| -> Result<usize> {
        tag += 1;
        let sqe = Sqe {
            opcode: op as u8,
            caller: 1 + uid as u64,
            tag,
            args: [
                fd as u64,
                0,
                buf.len() as u64,
                arg as u64,
                0,
                uid as u64 | ((uid as u64) << 32),
            ],
            ..Sqe::default()
        };
        dispatch(&mut server, &mut state, sqe, buf).map(|(value, _)| value)
    };
    use syscall::{EACCES, EBADF, EEXIST, O_CREAT, O_EXCL, O_RDONLY, O_RDWR};
    let mut name = *b"private";
    let mut payload = *b"redox";
    let create = O_CREAT | O_EXCL | O_RDWR | 0o600;
    let writer = send(Opcode::OpenAt, root, &mut name, create, 0).unwrap();
    assert_eq!(
        send(Opcode::OpenAt, root, &mut name, create, 0)
            .unwrap_err()
            .errno,
        EEXIST
    );
    assert_eq!(
        send(Opcode::OpenAt, root, &mut name, O_RDONLY, 1000)
            .unwrap_err()
            .errno,
        EACCES
    );
    assert_eq!(send(Opcode::Write, writer, &mut payload, 0, 0).unwrap(), 5);
    send(Opcode::CloseMsg, writer, &mut [], 0, 0).unwrap();
    let mut out = [0; 5];
    assert_eq!(
        send(Opcode::Read, writer, &mut out, 0, 0)
            .unwrap_err()
            .errno,
        EBADF
    );
    let reader = send(Opcode::OpenAt, root, &mut name, O_RDONLY, 0).unwrap();
    assert_eq!(send(Opcode::Read, reader, &mut out, 0, 0).unwrap(), 5);
    assert_eq!(&out, b"redox");
    let second = send(Opcode::OpenAt, root, &mut name, O_RDONLY, 0).unwrap();
    assert_ne!(second, reader);
    assert_eq!(send(Opcode::Read, second, &mut out[..2], 3, 0).unwrap(), 2);
    assert_eq!(&out[..2], b"ox");
    assert_eq!(send(Opcode::Read, reader, &mut out[..2], 0, 0).unwrap(), 2);
    assert_eq!(&out[..2], b"re");
    send(Opcode::CloseMsg, second, &mut [], 0, 0).unwrap();
    assert_eq!(
        send(Opcode::UnlinkAt, root, &mut name, 0, 0)
            .unwrap_err()
            .errno,
        syscall::ENODEV
    );
    send(Opcode::CloseMsg, reader, &mut [], 0, 0).unwrap();
    send(Opcode::CloseMsg, root, &mut [], 0, 0).unwrap();
}

// Each capture is a complete request stream from one bootstrap session.
// Never dispatch a pointer supplied by the trace or assume its handles are
// the ones allocated by this FileScheme.
#[test]
#[ignore = "requires a scheme/record log via ./kmiri.sh replay LOG"]
fn replay_kernel_requests() {
    use syscall::{O_CREAT, O_EXCL, O_RDWR};
    use Opcode::{CloseMsg, OpenAt, Read, Write};
    let trace = option_env!("REDOX_KERNEL_TRACE").expect("run ./kmiri.sh replay LOG");
    let mut lines = trace.lines();
    let mut replies = Vec::new();
    for _ in 0..2 {
        let mut server = new_server();
        let mut state = SchemeState::new();
        let root = server.scheme_root().unwrap();
        let mut active = None;
        let mut creating = true;
        for (op, number, len) in [
            (OpenAt, 37, 4),
            (Write, 41, 5),
            (CloseMsg, 41, 0),
            (OpenAt, 37, 4),
            (Read, 42, 5),
            (CloseMsg, 42, 0),
            (CloseMsg, 37, 0),
        ] {
            let line = lines.next().unwrap();
            assert_eq!(line.len(), 138);
            let mut sqe = Sqe::default();
            let mut data = [0; 5];
            assert_eq!(sqe.len(), 64);
            for (i, out) in sqe.iter_mut().chain(data.iter_mut()).enumerate() {
                *out = u8::from_str_radix(&line[2 * i..2 * i + 2], 16).unwrap();
            }
            assert_eq!(sqe.opcode, op as u8);
            assert_eq!(sqe._rsvd, 0);
            assert_eq!(&sqe.args[..3], &[number, 0, len as u64]);
            sqe.args[0] = if number == 37 { root } else { active.unwrap() } as u64;
            match op {
                OpenAt => {
                    assert_eq!(&data, b"note\0");
                    assert!(active.is_none());
                    let flags = sqe.args[3] as usize;
                    assert_eq!(
                        flags,
                        if creating {
                            O_RDWR | O_CREAT | O_EXCL | 0o600
                        } else {
                            O_RDWR
                        }
                    );
                    creating = false;
                }
                Write | Read => {
                    assert_eq!(sqe.args[3], 0);
                    assert_eq!(
                        data,
                        if matches!(op, Write) {
                            *b"redox"
                        } else {
                            [0; 5]
                        }
                    );
                }
                CloseMsg => assert_eq!(data, [0; 5]),
                _ => unreachable!(),
            }
            let (value, reply) = dispatch(&mut server, &mut state, sqe, &mut data[..len]).unwrap();
            if let Some(cqe) = reply {
                // The kernel can consume the original completion bytes in a
                // separate run. Only Read has output data.
                let mut frame = [0; 21];
                frame[..16].copy_from_slice(&cqe);
                if matches!(op, Read) {
                    frame[16..].copy_from_slice(&data);
                }
                replies.push(frame);
            }
            match op {
                OpenAt => active = Some(value),
                Read | Write => {
                    assert_eq!(value, 5);
                    assert_eq!(&data, b"redox");
                }
                CloseMsg => {
                    assert_eq!(value, 0);
                    active = None;
                }
                _ => unreachable!(),
            }
        }
    }
    assert!(lines.next().is_none());
    assert_eq!(replies.len(), 8);
    assert_eq!(replies[..4], replies[4..]);
    let mut hex = String::new();
    for byte in replies[..4].iter().flatten() {
        use std::fmt::Write;
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    println!("\nREDOXFS_CQES {hex}");
}
