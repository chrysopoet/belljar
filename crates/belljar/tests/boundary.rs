//! The boundary port (ADR nz4h): the default refuses every crossing, a caller's port sees each one
//! with its kind and address, and a world keeps the port it was given.

use std::sync::{Arc, Mutex};

use belljar::World;
use belljar::boundary::{Boundary, Closed, Crossing, Decision, EACCES};

fn socket(domain: u64) -> Crossing {
    Crossing::Socket {
        domain,
        kind: 1,
        protocol: 0,
    }
}

#[test]
fn closed_refuses_every_crossing_with_eacces() {
    let closed = Closed;
    assert_eq!(
        closed.decide(&socket(2)),
        Decision::Refuse { errno: EACCES }
    );
    assert_eq!(
        closed.decide(&socket(10)),
        Decision::Refuse { errno: EACCES }
    );
}

#[test]
fn a_world_with_no_port_refuses_every_crossing() {
    let world = World::new(b"program".to_vec());
    assert_eq!(
        world.boundary.decide(&socket(2)),
        Decision::Refuse { errno: EACCES }
    );
}

/// A port that records each crossing it is asked about, and allows the ones to `allowed`.
#[derive(Clone, Default)]
struct Recorder {
    seen: Arc<Mutex<Vec<Crossing>>>,
    allowed: Option<u64>,
}

impl Boundary for Recorder {
    fn decide(&self, crossing: &Crossing) -> Decision {
        self.seen.lock().unwrap().push(crossing.clone());
        match crossing {
            Crossing::Socket { domain, .. } if Some(*domain) == self.allowed => Decision::Allow,
            _ => Decision::Refuse { errno: 111 },
        }
    }
}

#[test]
fn a_callers_port_sees_each_crossing_with_its_kind_and_address() {
    let recorder = Recorder {
        allowed: Some(2),
        ..Recorder::default()
    };
    let world = World::new(b"program".to_vec()).boundary(recorder.clone());
    assert_eq!(world.boundary.decide(&socket(2)), Decision::Allow);
    assert_eq!(
        world.boundary.decide(&socket(10)),
        Decision::Refuse { errno: 111 }
    );
    assert_eq!(*recorder.seen.lock().unwrap(), vec![socket(2), socket(10)]);
}

#[test]
fn a_world_keeps_its_port_when_it_is_cloned_and_equal_ports_are_the_same_one() {
    let recorder = Recorder::default();
    let world = World::new(b"program".to_vec()).boundary(recorder);
    let copy = world.clone();
    assert_eq!(world.boundary, copy.boundary);
    let other = World::new(b"program".to_vec()).boundary(Recorder::default());
    assert_ne!(world.boundary, other.boundary);
}
