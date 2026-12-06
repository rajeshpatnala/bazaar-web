//! Mock servers on 127.0.0.1 only; no call leaves the machine. Shared by the client tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

pub(crate) use wiremock::matchers::{header, method, path, query_param};
pub(crate) use wiremock::{Mock, MockServer, ResponseTemplate};

/// A server that sends `reply` exactly, then holds the socket open for `hold_ms`.
pub(crate) fn raw_server(reply: String, hold_ms: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _read = socket.read(&mut [0; 4096]).unwrap();
        socket.write_all(reply.as_bytes()).unwrap();
        thread::sleep(Duration::from_millis(hold_ms));
    });
    base
}
