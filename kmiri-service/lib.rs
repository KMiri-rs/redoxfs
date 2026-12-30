//! In-memory RedoxFS server for a Rust user flow. Paths and data are copied
//! out of user mappings before synchronous dispatch.
include!("dispatch.rs");

pub struct Mount {
    server: Server,
    state: SchemeState,
    pub root: usize,
}

impl Mount {
    pub fn new() -> Self {
        let mut server = new_server();
        let root = server.scheme_root().unwrap();
        Self {
            server,
            state: SchemeState::new(),
            root,
        }
    }

    /// Populate both paths as uid 0 before handing the root to two readers.
    pub fn prepare_readers(&mut self) {
        for (mut path, mode) in [(*b"note", 0o644), (*b"deny", 0o600)] {
            let mut send = |op: Opcode, id: usize, buf: &mut [u8], arg: usize| {
                let sqe = Sqe {
                    opcode: op as u8,
                    args: [id as u64, 0, buf.len() as u64, arg as u64, 0, 0],
                    ..Sqe::default()
                };
                dispatch(&mut self.server, &mut self.state, sqe, buf)
                    .unwrap()
                    .0
            };
            let fd = send(
                Opcode::OpenAt,
                self.root,
                &mut path,
                syscall::O_CREAT | syscall::O_EXCL | syscall::O_RDWR | mode,
            );
            assert_eq!(send(Opcode::Write, fd, &mut b"redox".clone(), 0), 5);
            send(Opcode::CloseMsg, fd, &mut [], 0);
        }
    }

    pub fn handle(&mut self, packet: [u8; 64], buf: &mut [u8]) -> Option<[u8; 16]> {
        let mut sqe = Sqe::default();
        sqe.copy_from_slice(&packet);
        let tag = sqe.tag;
        let response = match dispatch(&mut self.server, &mut self.state, sqe, buf) {
            Ok((_, reply)) => reply?,
            Err(err) => Cqe {
                flags: CqeOpcode::RespondRegular as u8,
                tag,
                result: Error::mux(Err(err)) as u64,
                ..Cqe::default()
            },
        };
        Some(response[..].try_into().unwrap())
    }
}
