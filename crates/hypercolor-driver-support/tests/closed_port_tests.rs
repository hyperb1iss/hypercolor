//! A held `ClosedPort` refuses connections and keeps its port from others.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpListener, TcpStream};

use hypercolor_driver_support::testing::ClosedPort;

#[test]
fn a_closed_port_refuses_connections() {
    let closed = ClosedPort::new().expect("a closed port should reserve");
    assert_eq!(closed.addr().ip(), Ipv4Addr::LOCALHOST);
    assert_eq!(closed.addr().port(), closed.port());

    let error = TcpStream::connect(closed.addr()).expect_err("nothing should answer");
    assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
}

#[test]
fn no_listener_can_take_a_held_closed_port() {
    let closed = ClosedPort::new().expect("a closed port should reserve");

    let error = TcpListener::bind(closed.addr()).expect_err("the port is held");
    assert_eq!(error.kind(), ErrorKind::AddrInUse);
}
