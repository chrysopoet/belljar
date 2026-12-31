//! A world that goes on from an earlier run's layer: the reads go through the layer from the
//! first call, as after a change, so the program sees the earlier run's writes.

mod rig;

use poet_vm_image::Image;
use poet_vm_image::layer::Layer;
use poet_vm_linux::{Memory, nr};
use rig::*;

/// Reads the whole file at `path` through the sentry.
fn read_file(
    s: &mut poet_vm_linux::Sentry<'_, poet_vm_linux::SliceMemory<'_>>,
    path: u64,
    buf: u64,
) -> Vec<u8> {
    let fd = ret(s, nr::OPENAT, [AT_FDCWD, path, O_RDONLY, 0, 0, 0]);
    assert!(fd >= 3, "{fd}");
    let n = ret(s, nr::READ, [fd as u64, buf, 256, 0, 0, 0]);
    assert!(n >= 0, "{n}");
    let out = s.memory().bytes(buf, n as usize).unwrap().to_vec();
    assert_eq!(ret(s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    out
}

#[test]
fn a_layer_with_an_earlier_runs_changes_is_read_from_the_first_call() {
    let mut rig = Rig::new();
    {
        // The earlier run: the image's README changed, and a file of its own.
        let image = Image::open(&rig.image).unwrap();
        let mut layer = Layer::reopen(&mut rig.layer, &image, 1024).unwrap();
        layer.create_file(b"README.md", 0o644, 0).ok();
        layer.truncate(b"README.md", 0, 0).unwrap();
        layer.write(b"README.md", 0, b"changed\n", 0).unwrap();
        layer.create_file(b"made.txt", 0o644, 0).unwrap();
        layer.write(b"made.txt", 0, b"earlier\n", 0).unwrap();
    }
    let (readme, made, gone) = (
        rig.cstr(b"/README.md"),
        rig.cstr(b"/made.txt"),
        rig.cstr(b"/missing"),
    );
    let buf = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    // No change in this world yet, and still the layer's bytes, not the image's.
    assert_eq!(read_file(&mut s, readme, buf), b"changed\n");
    assert_eq!(read_file(&mut s, made, buf), b"earlier\n");
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, gone, buf, 0, 0, 0]),
        -poet_vm_linux::errno::ENOENT
    );
}

#[test]
fn an_empty_layer_reads_the_image_until_its_first_change() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"/README.md");
    let buf = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    assert_eq!(read_file(&mut s, readme, buf), b"hello\n");
}
