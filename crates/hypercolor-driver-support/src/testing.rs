//! Helpers for tests of network code, behind the `testing` feature.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use socket2::{Domain, Protocol, Socket, Type};

/// A loopback TCP port that refuses every connection while this value lives.
///
/// The socket is bound but never listens, so a connect to it is refused, and
/// no other socket can take the port until this is dropped. Binding a
/// listener, reading its port and dropping the listener frees the port
/// instead: tests run as parallel processes, so a fake device in another test
/// can be handed that port and answer where the test expected silence.
#[derive(Debug)]
pub struct ClosedPort {
    _socket: Socket,
    addr: SocketAddr,
}

impl ClosedPort {
    /// Reserve a port on 127.0.0.1 that nothing answers.
    ///
    /// # Errors
    ///
    /// Returns the error from creating or binding the socket.
    pub fn new() -> io::Result<Self> {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        socket.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
        let addr = socket.local_addr()?.as_socket().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "bound socket has no IP address")
        })?;
        Ok(Self {
            _socket: socket,
            addr,
        })
    }

    /// The reserved address, on 127.0.0.1.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The reserved port.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.addr.port()
    }
}
