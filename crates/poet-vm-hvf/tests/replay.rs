//! Differential replay of the unprivileged arm64 Linux transcript in the testkit.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use poet_vm::{Error, Outcome, Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_image::layer::LayerView;
use poet_vm_testkit::{REPLAY, UNKNOWN_CALL};
use std::fs;

#[derive(Debug, PartialEq)]
enum Difference {
    Unsupported(u64),
    Field(usize),
    Exit,
}

fn compare(seed: u8, observed: Result<Outcome, Error>) -> Result<(), Difference> {
    let out = match observed {
        Err(Error::UnknownCall { nr }) => return Err(Difference::Unsupported(nr)),
        Ok(out) => out,
        Err(_) => return Err(Difference::Exit),
    };
    let byte = seed + b'0';
    let linux = format!(
        "seed={seed}\nbefore=-2\ncreated=1\nwrite=1\nclose=0\nclosed=-9\nread=1\nbyte={byte}\ndenied=-30\nprocess=1\nzero=0\nmapped={byte}\nunmap=0\nblock=0\nrestore=0\nmasked=1\nordered=1\nfutex=-11\n"
    );
    let mut actual = out.output.split(|b| *b == b'\n');
    for (index, line) in linux.split('\n').enumerate() {
        if actual.next() != Some(line.as_bytes()) {
            return Err(Difference::Field(index));
        }
    }
    if actual.next().is_some() {
        return Err(Difference::Field(linux.lines().count()));
    }
    if out.status != 0 {
        return Err(Difference::Exit);
    }
    Ok(())
}

#[test]
fn linux_seeds_match_fresh_and_reset_worlds_and_expose_stale_state() {
    let dir = std::env::temp_dir().join(format!("bj-replay-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"protected", b"");
    let path = dir.join("tree.img");
    fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&path).unwrap();
    let image = mapped.image();
    for pass in 0..2 {
        let mut platform = HvfPlatform::new().unwrap();
        for (index, seed) in [7u8, 0, 7].into_iter().enumerate() {
            let layer = dir.join(format!("layer-{pass}-{index}"));
            let world = World::new(REPLAY.to_vec())
                .args(vec![b"probe".to_vec(), vec![b'0' + seed]])
                .image(&path)
                .read_only(vec![b"/protected".to_vec()])
                .layer(&layer);
            let result = platform.run(&world);
            assert_eq!(compare(seed, result.clone()), Ok(()), "{result:?}");
            #[cfg(feature = "counts")]
            {
                let counters = &result.as_ref().unwrap().counts.as_ref().unwrap().counters;
                let calls = |name| counters.iter().find(|c| c.name == name).unwrap().value;
                assert_eq!(calls("svc_clock_gettime"), 2);
                assert_eq!(calls("clock_locks"), 0);
                assert_eq!(calls("clock_wait_ticks"), 0);
                assert_eq!(calls("svc_getpid"), 2);
                assert_eq!(calls("svc_gettid"), 0);
                assert_eq!(calls("svc_getppid"), 0);
                assert_eq!(calls("svc_gettimeofday"), 0);
                assert!(calls("svc_entries") > 4);
            }
            let bytes = poet_vm_layer::read_layer_file(&layer).unwrap();
            let view = LayerView::open(&bytes, &image).unwrap();
            view.verify().unwrap();
            let mut item = [0; 2];
            assert_eq!(view.read_at(b"item", 0, &mut item).unwrap(), 1);
            assert_eq!(item[0], b'0' + seed);
            assert_eq!(view.read_at(b"protected", 0, &mut item).unwrap(), 0);
            if index == 2 {
                let mut changed = result.unwrap();
                changed.output = String::from_utf8(changed.output)
                    .unwrap()
                    .replace("closed=-9", "closed=-2")
                    .into_bytes();
                assert_eq!(compare(seed, Ok(changed)), Err(Difference::Field(5)));
            }
        }
        let unsupported = World::new(UNKNOWN_CALL.to_vec()).image(&path);
        assert_eq!(
            compare(0, platform.run(&unsupported)),
            Err(Difference::Unsupported(1000))
        );
        // A minimized bad reset. Supply the previous item as if it survived.
        let mut stale = poet_vm_testkit::image::FakeTree::new();
        stale.file(b"item", b"7");
        let bad = dir.join(format!("stale-{pass}.img"));
        fs::write(&bad, poet_vm_testkit::image::image_of(&stale, 1)).unwrap();
        let world = World::new(REPLAY.to_vec())
            .args(vec![b"probe".to_vec(), b"7".to_vec()])
            .image(&bad)
            .layer(dir.join(format!("stale-{pass}.layer")));
        let result = platform.run(&world).unwrap();
        assert_eq!(result.status, 3);
        let text = std::str::from_utf8(&result.output).unwrap();
        let fd = text
            .strip_prefix("seed=7\nbefore=")
            .unwrap()
            .strip_suffix("\ncreated=0\n")
            .unwrap();
        assert!(fd.parse::<u32>().is_ok());
        assert_eq!(compare(7, Ok(result)), Err(Difference::Field(1)));
    }
    drop(mapped);
    fs::remove_dir_all(dir).unwrap();
}
