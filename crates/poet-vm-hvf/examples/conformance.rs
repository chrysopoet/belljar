//! Compare one static ARM64 program with a successful Linux transcript.
//! See conformance.md for the reference contract and the offline control.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() -> std::process::ExitCode {
    eprintln!("conformance requires Apple silicon and Hypervisor.framework");
    std::process::ExitCode::FAILURE
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() -> Result<(), String> {
    use std::{env, fs, path::Path};

    let args: Vec<_> = env::args().skip(1).collect();
    let [work, binary, digest, transcript, rest @ ..] = args.as_slice() else {
        return Err("usage: conformance NEW_DIR ELF SHA256 LINUX_OUTPUT [ARG ...]".into());
    };
    let program = fs::read(binary).map_err(|e| format!("{binary}: {e}"))?;
    let expected = fs::read(transcript).map_err(|e| format!("{transcript}: {e}"))?;
    arm::compare(Path::new(work), program, digest, &expected, rest)?;
    println!(
        "matched Linux exit 0 and {} output bytes for {digest}",
        expected.len()
    );
    Ok(())
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod arm {
    use poet_vm::{Cancel, Error, Platform, World};
    use poet_vm_hvf::HvfPlatform;
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path, sync::mpsc, thread, time::Duration};

    pub fn compare(
        work: &Path,
        program: Vec<u8>,
        digest: &str,
        expected: &[u8],
        args: &[String],
    ) -> Result<(), String> {
        if format!("{:x}", Sha256::digest(&program)) != digest {
            return Err("program differs from Linux reference digest".into());
        }
        let elf =
            poet_vm_linux::elf::read(&program, program.len() as u64).map_err(|e| e.reason())?;
        if elf.interpreter_at().is_some() {
            return Err("reference requires a dynamic loader".into());
        }
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"probe", &program)
            .set_mode(b"probe", 0o755)
            .file(b"protected", b"")
            .folder(b"tmp");
        let image = work.join("tree.img");
        fs::create_dir(work).map_err(|e| format!("new case directory: {e}"))?;
        fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1))
            .map_err(|e| format!("pack: {e}"))?;
        let mut argv = vec![b"probe".to_vec()];
        argv.extend(args.iter().map(|arg| arg.as_bytes().to_vec()));
        let cancel = Cancel::new();
        let world = World::new(program)
            .args(argv)
            .image(&image)
            .read_only(vec![b"/protected".to_vec(), b"/probe".to_vec()])
            .layer(work.join("changes"))
            .cancelled_by(&cancel);
        let mut platform = HvfPlatform::new().map_err(|e| e.to_string())?;
        let result = thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            scope.spawn(move || {
                if matches!(
                    wait.recv_timeout(Duration::from_secs(30)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    cancel.cancel();
                }
            });
            let result = platform.run(&world);
            drop(done);
            result
        });
        let out = result.map_err(|e| match e {
            Error::UnknownCall { nr } => format!("unsupported syscall {nr}"),
            Error::Cancelled => "case timed out".into(),
            other => other.to_string(),
        })?;
        fs::write(work.join("output"), &out.output).map_err(|e| format!("output: {e}"))?;
        if out.status != 0 {
            return Err(format!("exit {} differs from Linux exit 0", out.status));
        }
        if out.output != expected {
            let index = out
                .output
                .iter()
                .zip(expected)
                .take_while(|(a, b)| a == b)
                .count();
            return Err(format!("output differs at byte {index}"));
        }
        Ok(())
    }

    #[test]
    fn archived_linux_case_and_refusals() {
        use poet_vm_testkit::{EXIT_STATUS, PIE_MAIN, REPLAY, UNKNOWN_CALL};
        const OUTPUT: &[u8] = include_bytes!("replay-7.txt");
        const HASH: &str = "a766f2134cb6ca96d719331f272c3b7fa5b020621ba523e46ce68fbce7289124";
        let root = std::env::temp_dir().join(format!("bj-conformance-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let case = root.join("good");
        let args = ["7".to_owned()];
        let replay = |digest| compare(&case, REPLAY.to_vec(), digest, OUTPUT, &args);
        assert!(replay("wrong").unwrap_err().contains("digest"));
        assert!(!case.exists());
        replay(HASH).unwrap();
        let packed = fs::read(case.join("tree.img")).unwrap();
        let image = poet_vm_image::Image::open(&packed).unwrap();
        let file = image.find(b"probe").unwrap().unwrap();
        assert_eq!(file.mode() & 0o777, 0o755);
        let mut bytes = vec![0; REPLAY.len()];
        assert_eq!(image.read_at(&file, 0, &mut bytes).unwrap(), bytes.len());
        assert_eq!(bytes, REPLAY);
        assert!(replay(HASH).unwrap_err().contains("new case directory"));
        let refuse = |name: &str, program: &[u8], output: &[u8]| {
            let digest = format!("{:x}", Sha256::digest(program));
            compare(&root.join(name), program.to_vec(), &digest, output, &args).unwrap_err()
        };
        assert_eq!(
            refuse("prefix", REPLAY, &OUTPUT[..4]),
            "output differs at byte 4"
        );
        assert_eq!(
            refuse("unknown", UNKNOWN_CALL, b""),
            "unsupported syscall 1000"
        );
        assert!(refuse("exit", EXIT_STATUS, b"exiting\n").contains("exit 42"));
        assert!(refuse("dynamic", PIE_MAIN, b"").contains("dynamic loader"));
        fs::remove_dir_all(root).unwrap();
    }
}
