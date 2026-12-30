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
