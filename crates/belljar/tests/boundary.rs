//! The boundary port (ADR nz4h): the default refuses every crossing and makes no socket, a
//! caller's port sees each connection with its address, and a world keeps the port it was given.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

use belljar::World;
use belljar::boundary::{Address, Boundary, Closed, Crossing, Decision, EACCES};

fn connect(port: u16) -> Crossing {
    Crossing::Connect {
        address: Address::Inet {
            ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        },
    }
}

fn refused(decision: Decision) -> Option<i32> {
    match decision {
        Decision::Refuse { errno } => Some(errno),
        Decision::Link(_) => None,
    }
}

#[test]
fn closed_refuses_every_crossing_with_eacces() {
    assert_eq!(refused(Closed.decide(&connect(80))), Some(EACCES));
    let unix = Crossing::Connect {
        address: Address::Unix {
            path: b"/run/relay.sock".to_vec(),
        },
    };
    assert_eq!(refused(Closed.decide(&unix)), Some(EACCES));
}

#[test]
fn a_world_with_no_port_is_closed_and_refuses_every_crossing() {
    let world = World::new(b"program".to_vec());
    assert!(!world.boundary.is_open());
    assert_eq!(refused(world.boundary.decide(&connect(80))), Some(EACCES));
}

/// A port that records each crossing it is asked about, and refuses each with `ECONNREFUSED`.
#[derive(Clone, Default)]
struct Recorder {
    seen: Arc<Mutex<Vec<Crossing>>>,
}

impl Boundary for Recorder {
    fn decide(&self, crossing: &Crossing) -> Decision {
        self.seen.lock().unwrap().push(crossing.clone());
        Decision::Refuse { errno: 111 }
    }
}

#[test]
fn a_callers_port_is_open_and_sees_each_connection_with_its_address() {
    let recorder = Recorder::default();
    let world = World::new(b"program".to_vec()).boundary(recorder.clone());
    assert!(world.boundary.is_open());
    assert_eq!(refused(world.boundary.decide(&connect(8080))), Some(111));
    assert_eq!(*recorder.seen.lock().unwrap(), vec![connect(8080)]);
}

#[test]
fn a_world_keeps_its_port_when_it_is_cloned_and_equal_ports_are_the_same_one() {
    let world = World::new(b"program".to_vec()).boundary(Recorder::default());
    let copy = world.clone();
    assert_eq!(world.boundary, copy.boundary);
    let other = World::new(b"program".to_vec()).boundary(Recorder::default());
    assert_ne!(world.boundary, other.boundary);
}

#[cfg(unix)]
#[test]
fn a_link_carries_the_hosts_stream_it_was_made_from() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let (ours, theirs) = UnixStream::pair().unwrap();
    let link = belljar::boundary::Link::from(theirs);
    let mut stream = UnixStream::from(link.into_fd());
    stream.write_all(b"ping").unwrap();
    let mut got = [0u8; 4];
    (&ours).read_exact(&mut got).unwrap();
    assert_eq!(&got, b"ping");
}
