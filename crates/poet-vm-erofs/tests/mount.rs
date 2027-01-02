//! The kernel's side of the sidecar, in a Linux container (ADR cswv, claims c1 and c2). Ignored by
//! default: they need Docker, and the container runs privileged to mount. Run them with
//!
//! ```text
//! cargo test -p poet-vm-erofs --test mount -- --ignored
//! ```
//!
//! The container's tools are pinned in `tests/container/Dockerfile`, built on first use.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use poet_vm_testkit::image::mixed_tree;

/// The image the container tests run, built from `tests/container` when it is missing.
const TAG: &str = "poet-vm-erofs-check:1";

fn docker(args: &[&str]) -> Output {
    Command::new("docker")
        .args(args)
        .output()
        .expect("docker runs; Docker Desktop must be started")
}

fn ensure_image() {
    if docker(&["image", "inspect", TAG]).status.success() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container");
    let built = docker(&["build", "-t", TAG, dir.to_str().expect("utf-8 path")]);
    assert!(built.status.success(), "docker build: {}", text(&built));
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A folder with the mixed tree, its image and its sidecar, removed when the test ends.
struct Case {
    dir: PathBuf,
    image: PathBuf,
    sidecar: PathBuf,
    digest: [u8; 32],
}

impl Case {
    fn new(name: &str) -> Case {
        let dir =
            std::env::temp_dir().join(format!("poet-vm-erofs-mount-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch folder");
        let tree = dir.join("tree");
        mixed_tree(&tree).expect("the mixed tree");
        let image = dir.join("tree.img");
        let made = poet_vm_layer::snapshot(&poet_vm_layer::walk::DirSource::new(&tree), &image)
            .expect("image");
        let sidecar = dir.join("tree.img.erofs");
        let mapped = poet_vm_layer::MappedImage::open(&image).expect("map the image");
        poet_vm_erofs::write_sidecar(&mapped.image(), &sidecar).expect("sidecar");
        Case {
            dir,
            image,
            sidecar,
            digest: made.digest,
        }
    }

    fn mount_name(&self, file: &Path) -> String {
        format!(
            "/w/{}",
            file.file_name().expect("a file name").to_string_lossy()
        )
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore = "needs Docker; run with --ignored"]
fn the_sidecar_of_the_fixture_passes_fsck_erofs() {
    ensure_image();
    let case = Case::new("fsck");
    let dir = case.dir.to_str().expect("utf-8 path");
    let out = docker(&[
        "run",
        "--rm",
        "-v",
        &format!("{dir}:/w:ro"),
        TAG,
        "fsck.erofs",
        &format!("--device={}", case.mount_name(&case.image)),
        &case.mount_name(&case.sidecar),
    ]);
    assert!(
        out.status.success(),
        "fsck.erofs refused the sidecar: {}",
        text(&out)
    );
}

#[test]
#[ignore = "needs Docker; run with --ignored"]
fn the_kernel_mounts_the_sidecar_and_reads_the_images_tree() {
    ensure_image();
    let case = Case::new("mount");
    let dir = case.dir.to_str().expect("utf-8 path");
    // The kernel mounts the sidecar over the image as its extra device, and the tree is archived
    // out of the mount: every file's bytes are read through the kernel.
    // util-linux's losetup: the image's BusyBox losetup has no --show.
    let script = format!(
        "set -eu; \
         img=$(/sbin/losetup -f --show -r {image}); \
         meta=$(/sbin/losetup -f --show -r {sidecar}); \
         mkdir -p /m; \
         mount -t erofs -o ro,device=\"$img\" \"$meta\" /m; \
         tar -C /m -cf /w/mounted.tar .; \
         cd /m; find . -exec stat -c '%a %n' {{}} \\; > /w/modes.txt; \
         find . -type p > /w/fifos.txt; find . -type s > /w/sockets.txt; cd /; \
         umount /m; /sbin/losetup -d \"$meta\"; /sbin/losetup -d \"$img\"",
        image = case.mount_name(&case.image),
        sidecar = case.mount_name(&case.sidecar),
    );
    let out = docker(&[
        "run",
        "--rm",
        "--privileged",
        "-v",
        &format!("{dir}:/w"),
        TAG,
        "sh",
        "-c",
        &script,
    ]);
    assert!(out.status.success(), "the mount failed: {}", text(&out));

    // The archive is unpacked on the host and snapshotted: its root digest is the image's.
    let unpacked = case.dir.join("mounted");
    fs::create_dir_all(&unpacked).expect("unpack folder");
    let untar = Command::new("tar")
        .args([
            "-xpf",
            &case.dir.join("mounted.tar").to_string_lossy(),
            "--no-same-owner",
            "-C",
        ])
        .arg(&unpacked)
        .output()
        .expect("tar runs");
    assert!(untar.status.success(), "unpack: {}", text(&untar));
    // The archive keeps no socket's node, so the nodes the kernel listed are made again here; a
    // FIFO the archive kept is made again the same way.
    let mut nodes = 0;
    for (list, kind) in [
        ("fifos.txt", poet_vm_image::Kind::Fifo),
        ("sockets.txt", poet_vm_image::Kind::Socket),
    ] {
        let listed = fs::read_to_string(case.dir.join(list)).expect("nodes listed");
        for name in listed.lines() {
            let path = unpacked.join(name.strip_prefix("./").unwrap_or(name));
            let _ = fs::remove_file(&path);
            poet_vm_testkit::image::make_node(&path, kind, 0o644).expect("make the node");
            nodes += 1;
        }
    }
    assert_eq!(nodes, 2, "the kernel shows the FIFO and the socket's node");
    // tar does not keep set-user-ID bits for a user who is not root, so the modes are set from
    // the listing the mount gave in the same container run: the exact octal mode of each path.
    let modes = fs::read_to_string(case.dir.join("modes.txt")).expect("modes listed");
    for line in modes.lines() {
        let (mode, name) = line.split_once(' ').expect("mode and path");
        let rel = name.strip_prefix("./").unwrap_or(name);
        if rel == "." {
            continue;
        }
        let path = unpacked.join(rel);
        let meta =
            fs::symlink_metadata(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if meta.file_type().is_symlink() {
            continue;
        }
        let mode = u32::from_str_radix(mode, 8).expect("octal mode");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("set mode");
    }
    let check = case.dir.join("check.img");
    let made = poet_vm_layer::snapshot(&poet_vm_layer::walk::DirSource::new(&unpacked), &check)
        .expect("snapshot");
    assert_eq!(
        made.digest, case.digest,
        "the mounted tree is the image's tree"
    );
}
