//! The first program's standard streams as links the caller gave (ADR hf8d), and `readv`. The
//! memory is one slice; that the host reads and writes the caller's streams is tested there.

mod rig;

use poet_vm_linux::{Memory, Step, errno, nr};
use rig::*;

const SOL_SOCKET: u64 = 1;
const SO_TYPE: u64 = 3;
const ENOTSOCK: i64 = 88;
const S_IFMT: u32 = 0o170000;

#[test]
fn readv_reads_into_its_first_buffer_that_is_not_empty() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let mut table = Vec::new();
    for (base, len) in [(buf, 0u64), (buf + 8, 16), (buf + 32, 16)] {
        table.extend(base.to_le_bytes());
        table.extend(len.to_le_bytes());
    }
    let iov = rig.put(&table);
    let empty = rig.put(&[0; 16]);
    let mut s = rig.sentry();
    s.on_thread(0);
    // Descriptor 0 is the world's input, which the host gives: a read into the second buffer.
    assert_eq!(
        s.syscall(nr::READV, [0, iov, 3, 0, 0, 0]),
        Step::Forward {
            nr: nr::READ,
            args: [0, buf + 8, 16, 0, 0, 0]
        }
    );
    assert_eq!(
        s.syscall(nr::READV, [0, empty, 1, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(s.syscall(nr::READV, [0, iov, 0, 0, 0, 0]), Step::Return(0));
    assert_eq!(
        s.syscall(nr::READV, [0, 8, 1, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
    assert_eq!(
        s.syscall(nr::READV, [0, iov, 2000, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
}

#[test]
fn a_standard_stream_the_caller_gave_is_a_link_a_pipe_answers_as_a_pipe() {
    let mut rig = Rig::new();
    let stat = rig.put(&[0; 128]);
    let out = rig.put(&[0; 8]);
    let len = rig.put(&4u32.to_le_bytes());
    let mut s = rig.sentry();
    s.on_thread(0);
    // Descriptors 1 and 2 are links; 2 is a socket, 1 a pipe. Descriptor 0 stays the input.
    s.with_standard_links(0b110, 0b100, 0);
    let mode = |s: &mut poet_vm_linux::Sentry<'_, poet_vm_linux::SliceMemory<'_>>, fd: u64| {
        assert_eq!(ret(s, nr::FSTAT, [fd, stat, 0, 0, 0, 0]), 0);
        u32::from_le_bytes(s.memory().bytes(stat + 16, 4).unwrap().try_into().unwrap()) & S_IFMT
    };
    assert_eq!(mode(&mut s, 1), 0o010000, "a pipe is a FIFO");
    assert_eq!(mode(&mut s, 2), 0o140000, "a socket is a socket");
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKOPT,
            [1, SOL_SOCKET, SO_TYPE, out, len, 0]
        ),
        -ENOTSOCK
    );
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKOPT,
            [2, SOL_SOCKET, SO_TYPE, out, len, 0]
        ),
        0
    );
    // A write goes to the host's link, which this memory has none of.
    assert_eq!(ret(&mut s, nr::WRITE, [1, out, 1, 0, 0, 0]), -38);
    // The input is still the world's.
    assert!(matches!(
        s.syscall(nr::READ, [0, out, 1, 0, 0, 0]),
        Step::Forward { nr: nr::READ, .. }
    ));
}

#[test]
fn a_scripts_line_is_read_as_linux_reads_it() {
    use poet_vm_linux::script;
    assert_eq!(script(b"#!/bin/sh\necho"), Some((&b"/bin/sh"[..], None)));
    assert_eq!(
        script(b"#! /usr/bin/env  node -x \t\n"),
        Some((&b"/usr/bin/env"[..], Some(&b"node -x"[..])))
    );
    assert_eq!(script(b"#!/bin/sh"), Some((&b"/bin/sh"[..], None)));
    assert_eq!(script(b"#!  \n/bin/sh"), None, "no interpreter");
    assert_eq!(script(b"\x7fELF"), None);
    assert_eq!(script(b""), None);
}
