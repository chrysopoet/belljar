//! Reusable out-of-process helper runner (`poet-vm-runner`) consumer contract: protocol framing,
//! entitlement staging, and `HelperPlatform` execution, snapshotting, cloning, and cancellation.

use std::io::Cursor;
use std::path::PathBuf;

use poet_vm::{Checked, Error, Snapshot, World};
use poet_vm_runner::entitlement::{
    SandboxGrants, stage_signed_copy, stage_signed_copy_with_grants,
};
use poet_vm_runner::protocol::{
    Request, Response, decode_response, encode_request, read_frame, write_frame,
};
use poet_vm_runner::{RunnerError, serve};
use poet_vm_testkit::ScriptedPlatform;

#[test]
fn helper_platform_runs_and_snapshots_over_the_runner_protocol() {
    // 1. Cross-platform protocol round-trip via `serve` and `ScriptedPlatform`.
    let dir = std::env::temp_dir().join(format!("poet-vm-runner-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let dummy_image = dir.join("dummy.img");
    std::fs::write(&dummy_image, b"stub-image").expect("write stub image");

    let snap_path = dir.join("kept.snapshot");
    let expected_snapshot = Snapshot {
        path: snap_path.clone(),
        digest: [0xAB; 32],
        checked: Checked::from_words([1, 2, 3, 4, 5, 6, 7]),
        memory: 8 << 20,
        output: b"ready\n".to_vec(),
    };
    let mut scripted = ScriptedPlatform::new()
        .then(ScriptedPlatform::ok(7, b"hello from helper\n"))
        .then(Err(Error::UnknownCall { nr: 999 }))
        .then_snapshot(Ok(expected_snapshot.clone()));

    let mut req_stream = Vec::new();
    write_frame(&mut req_stream, &encode_request(&Request::Ping)).expect("encode ping");
    let run_world = World::new(b"prog".to_vec())
        .image(&dummy_image)
        .args(vec![b"prog".to_vec(), b"--flag".to_vec()])
        .env(vec![b"K=V".to_vec()])
        .deterministic(5);
    write_frame(
        &mut req_stream,
        &encode_request(&Request::Run(run_world.clone())),
    )
    .expect("encode run");
    write_frame(
        &mut req_stream,
        &encode_request(&Request::Run(
            World::new(b"prog".to_vec()).image(&dummy_image),
        )),
    )
    .expect("encode err run");
    write_frame(
        &mut req_stream,
        &encode_request(&Request::Snapshot {
            world: World::new(b"pause".to_vec()).image(&dummy_image),
            path: snap_path.clone(),
        }),
    )
    .expect("encode snapshot");

    let mut res_stream = Vec::new();
    serve(Cursor::new(req_stream), &mut res_stream, &mut scripted).expect("serve requests");

    let mut reader = Cursor::new(res_stream);
    let r0 = decode_response(&read_frame(&mut reader).unwrap().unwrap()).unwrap();
    assert!(matches!(r0, Response::Pong));

    let r1 = decode_response(&read_frame(&mut reader).unwrap().unwrap()).unwrap();
    match r1 {
        Response::Ran(Ok(out)) => {
            assert_eq!(out.status, 7);
            assert_eq!(out.output, b"hello from helper\n");
        }
        other => panic!("unexpected run response: {other:?}"),
    }

    let r2 = decode_response(&read_frame(&mut reader).unwrap().unwrap()).unwrap();
    assert!(matches!(
        r2,
        Response::Ran(Err(Error::UnknownCall { nr: 999 }))
    ));

    let r3 = decode_response(&read_frame(&mut reader).unwrap().unwrap()).unwrap();
    match r3 {
        Response::Snapshotted(Ok(snap)) => {
            assert_eq!(snap.path, expected_snapshot.path);
            assert_eq!(snap.digest, expected_snapshot.digest);
            assert_eq!(snap.checked.words(), expected_snapshot.checked.words());
            assert_eq!(snap.memory, expected_snapshot.memory);
            assert_eq!(snap.output, expected_snapshot.output);
        }
        other => panic!("unexpected snapshot response: {other:?}"),
    }
    assert!(read_frame(&mut reader).unwrap().is_none(), "clean EOF");

    // 2. Staging refuses to overwrite an existing destination binary.
    let existing = dir.join("already-there");
    std::fs::write(&existing, b"keep").expect("existing file");
    assert!(matches!(
        stage_signed_copy(&dummy_image, &existing),
        Err(RunnerError::DestinationExists { .. })
    ));
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep");

    // 3. On Apple silicon macOS, verify the real out-of-process `poet-vm-runner` helper binary.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    verify_macos_helper_binary(&dir);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn verify_macos_helper_binary(dir: &std::path::Path) {
    use poet_vm::Platform;
    use poet_vm_runner::HelperPlatform;

    let raw_runner = locate_or_build_runner_binary(dir);
    let unsigned_copy = dir.join("poet-vm-runner-unsigned");
    std::fs::copy(&raw_runner, &unsigned_copy).expect("copy unsigned runner");
    // Strip any ad-hoc signature so this check stays valid even if the build cached a signed binary.
    let _ = std::process::Command::new("/usr/bin/codesign")
        .args(["--remove-signature"])
        .arg(&unsigned_copy)
        .status();
    let _ = std::process::Command::new("/usr/bin/codesign")
        .args(["--sign", "-", "--force"])
        .arg(&unsigned_copy)
        .status();
    assert!(
        matches!(
            HelperPlatform::new(&unsigned_copy),
            Err(RunnerError::MissingEntitlement { .. })
        ),
        "unsigned helper must fail with MissingEntitlement"
    );

    let signed_runner = dir.join("poet-vm-runner-signed");
    let grants = SandboxGrants::new().read_write(dir);
    stage_signed_copy_with_grants(&unsigned_copy, &signed_runner, &grants)
        .expect("stage signed runner");

    let project = dir.join("project");
    std::fs::create_dir_all(project.join("sub")).expect("project dir");
    std::fs::write(project.join("README.md"), b"hello\n").expect("README");
    std::fs::write(project.join("sub/data.txt"), b"0123456789").expect("data");
    let image = dir.join("project.img");
    poet_vm_layer::snapshot(&poet_vm_layer::DirSource::new(&project), &image).expect("pack image");

    let mut platform = HelperPlatform::new(&signed_runner).expect("start signed HelperPlatform");
    let out = platform
        .run(&World::new(poet_vm_testkit::READ_TREE.to_vec()).image(&image))
        .expect("run READ_TREE via HelperPlatform");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert!(text.contains("files=2"), "{text}");
    assert!(text.contains("bytes=16"), "{text}");

    let snap_file = dir.join("warm.snapshot");
    let warm = World::new(poet_vm_testkit::PAUSE.to_vec())
        .image(&image)
        .args(vec![b"pause".to_vec(), b"2".to_vec()]);
    let snap = platform
        .snapshot(&warm, &snap_file)
        .expect("snapshot via HelperPlatform");
    assert_eq!(snap.output, b"ready 2\n");

    let cloned = platform
        .run(
            &World::clone_of(&snap.path)
                .image(&image)
                .input(b"w 1 r".to_vec()),
        )
        .expect("run clone via HelperPlatform");
    assert_eq!(cloned.status, 0);
    assert!(String::from_utf8_lossy(&cloned.output).contains("read 5"));
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn locate_or_build_runner_binary(scratch_dir: &std::path::Path) -> PathBuf {
    // Check sibling profile directory first (populated when running `cargo test --workspace` or
    // `cargo build --bin poet-vm-runner`).
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(|p| p.parent())
    {
        let candidate = profile_dir.join("poet-vm-runner");
        if candidate.is_file() {
            return candidate;
        }
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let target_dir = scratch_dir.join("runner-target");
    let status = std::process::Command::new(cargo)
        .args(["build", "--offline", "--manifest-path"])
        .arg(&manifest)
        .args([
            "-p",
            "poet-vm-runner",
            "--bin",
            "poet-vm-runner",
            "--target-dir",
        ])
        .arg(&target_dir)
        .status()
        .expect("spawn cargo build for poet-vm-runner");
    assert!(status.success(), "building poet-vm-runner must succeed");
    target_dir.join("debug/poet-vm-runner")
}
