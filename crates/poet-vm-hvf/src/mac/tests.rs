//! Unit tests for the macOS Hypervisor.framework platform internals.

#[cfg(test)]
pub(super) mod recovery {
    use std::sync::atomic::{AtomicBool, Ordering};

    use poet_vm::{Error, Platform, World};

    use super::super::HvfPlatform;
    use super::super::ffi::hv;

    // This test owns the process's only VM. A vCPU may use another host thread.
    pub(in crate::mac) static MAP: AtomicBool = AtomicBool::new(false);
    pub(in crate::mac) static RUN: AtomicBool = AtomicBool::new(false);
    const INJECTED: i32 = -1;

    pub(in crate::mac) fn check(armed: &AtomicBool, call: &'static str) -> Result<(), Error> {
        if armed.swap(false, Ordering::Relaxed) {
            return hv(call, INJECTED);
        }
        Ok(())
    }

    #[test]
    fn a_kept_platform_recovers_from_image_map_and_vcpu_run_errors() {
        let dir = poet_vm_testkit::scratch_dir("bj-recovery", "platform");
        let world = |name: &str| {
            let mut tree = poet_vm_testkit::image::FakeTree::new();
            tree.file(b"message", name.as_bytes());
            let path = dir.join(name);
            std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("image");
            World::new(poet_vm_testkit::CAT.to_vec())
                .args(vec![b"cat".to_vec(), b"/message".to_vec()])
                .image(path)
        };
        let first = world("first");
        let second = world("second");
        let mut platform = HvfPlatform::new().expect("hypervisor");
        let read = |platform: &mut HvfPlatform, world: &World, expected: &[u8]| {
            let out = platform.run(world).expect("run");
            assert_eq!(out.status, 0);
            assert_eq!(out.output, expected);
        };
        read(&mut platform, &first, b"first");
        MAP.store(true, Ordering::Relaxed);
        assert!(matches!(
            platform.run(&second),
            Err(Error::Hypervisor {
                call: "hv_vm_map",
                code: INJECTED
            })
        ));
        assert!(platform.image.is_none());
        read(&mut platform, &second, b"second");
        RUN.store(true, Ordering::Relaxed);
        assert!(matches!(
            platform.run(&second),
            Err(Error::Hypervisor {
                call: "hv_vcpu_run",
                code: INJECTED
            })
        ));
        read(&mut platform, &second, b"second");
        read(&mut platform, &first, b"first");
        drop(platform);
        std::fs::remove_dir_all(dir).expect("scratch removed");
    }
}

#[cfg(test)]
mod clear_tests {
    use std::thread::JoinHandle;

    use poet_vm::Error;

    use super::super::ffi::{BLOCK, host_cpus, mincore, world_cpus};
    use super::super::region::{
        MINCORE_HELD, Mapping, Region, clear, dirty_blocks, finish_clear, is_sparse, zero_held,
    };
    use crate::layout::{DIRTY, HOST_PAGE, REGION_BASE, REGION_SIZE, SPARSE, WORLD_CPUS};

    /// A world is told of the host's CPUs, at most `WORLD_CPUS`, and at least one.
    #[test]
    fn a_world_is_told_of_at_most_world_cpus() {
        let n = world_cpus();
        assert!((1..=WORLD_CPUS).contains(&n), "{n}");
        assert_eq!(n, host_cpus().min(WORLD_CPUS));
    }

    /// A clear zeroes the sentry's block and every pool block
    /// the dirty set names, and leaves a block the world did not use alone.
    #[test]
    fn a_clear_zeroes_the_block_and_the_dirty_pool_blocks() {
        let mut region = Region {
            block: Mapping::anonymous(REGION_SIZE as usize).expect("a block"),
            pool: Mapping::anonymous(4 * BLOCK as usize).expect("a pool"),
            from_file: Vec::new(),
            prepared: None,
        };
        region.block.bytes_mut().fill(0xAA);
        let dirty = (DIRTY - REGION_BASE) as usize;
        region.block.bytes_mut()[dirty..dirty + 8].copy_from_slice(&0b0101u64.to_le_bytes());
        // Block 2 is the sentry's own: zeroed page by page where pages hold bytes.
        let sparse = (SPARSE - REGION_BASE) as usize;
        region.block.bytes_mut()[sparse..sparse + 8].copy_from_slice(&0b0100u64.to_le_bytes());
        region.pool.bytes_mut().fill(0x55);
        let region = clear(region).expect("the clear");
        assert!(region.block.bytes().iter().all(|&b| b == 0));
        let pool = region.pool.bytes();
        let block = |i: usize| &pool[i * BLOCK as usize..(i + 1) * BLOCK as usize];
        assert!(block(0).iter().all(|&b| b == 0) && block(2).iter().all(|&b| b == 0));
        assert!(
            block(1).iter().all(|&b| b == 0x55),
            "a block the world did not use"
        );
        assert_eq!(
            dirty_blocks(&[0u8; REGION_SIZE as usize], 4),
            Vec::<u64>::new()
        );
        let mut set = vec![0u8; REGION_SIZE as usize];
        set[sparse..sparse + 8].copy_from_slice(&0b0100u64.to_le_bytes());
        assert!(is_sparse(&set, 2) && !is_sparse(&set, 0) && !is_sparse(&set, 70));
    }

    #[test]
    fn clearing_eight_or_nine_dirty_blocks_leaves_no_program_bytes() {
        let size = BLOCK as usize;
        for count in [8, 9] {
            let mut region = Region {
                block: Mapping::anonymous(REGION_SIZE as usize).expect("a block"),
                pool: Mapping::anonymous(count * size).expect("a pool"),
                from_file: Vec::new(),
                prepared: None,
            };
            let dirty = (DIRTY - REGION_BASE) as usize;
            region.block.bytes_mut()[dirty..dirty + 8]
                .copy_from_slice(&((1u64 << count) - 1).to_le_bytes());
            for block in region.pool.bytes_mut().chunks_exact_mut(size) {
                block[0] = 1;
                block[size / 2] = 2;
                block[size - 1] = 3;
            }
            let region = clear(region).expect("clear the program blocks");
            assert!(region.pool.bytes().iter().all(|&b| b == 0));
        }
    }

    /// The clear zeroes every page that holds bytes, and does not fault in a page the
    /// world never touched.
    #[test]
    fn a_clear_zeroes_the_held_pages_and_faults_in_no_other() {
        let page = HOST_PAGE as usize;
        let mut map = Mapping::anonymous(256 * page).expect("a mapping");
        for k in [0usize, 5, 127, 128, 255] {
            map.bytes_mut()[k * page + 7] = 0xAA;
        }
        zero_held(map.bytes_mut()).expect("the zeroing");
        assert!(map.bytes().iter().all(|&b| b == 0), "every byte reads zero");
        // A fresh mapping has nothing in memory, and zeroing it brings nothing in.
        let mut fresh = Mapping::anonymous(64 * page).expect("a mapping");
        zero_held(fresh.bytes_mut()).expect("the zeroing");
        let mut marks = [0u8; 64];
        // SAFETY: the mapping is 64 pages and `marks` holds a byte for each.
        assert_eq!(
            unsafe { mincore(fresh.ptr.cast(), 64 * page, marks.as_mut_ptr()) },
            0
        );
        assert!(marks.iter().all(|&m| m & MINCORE_HELD == 0), "{marks:?}");
    }

    /// A clearing thread that fails is an error the caller sees, with its
    /// own identity, and no panic reaches the caller.
    #[test]
    fn a_failed_clear_is_a_host_error_and_not_a_panic() {
        let handle: JoinHandle<Result<Region, Error>> =
            std::thread::spawn(|| panic!("clear failed"));
        let failed = finish_clear(handle);
        assert!(matches!(failed, Err(Error::Host { call: "clear" })));
    }
}

#[cfg(test)]
mod remap_tests {
    use super::super::ffi::touched_pages;
    use crate::layout::HOST_PAGE;

    #[test]
    fn a_range_is_rounded_out_to_host_pages_and_kept_in_the_region() {
        let page = HOST_PAGE as usize;
        assert_eq!(touched_pages(0, 1, 4 * page), Some((0, page)));
        assert_eq!(touched_pages(page - 1, 2, 4 * page), Some((0, 2 * page)));
        assert_eq!(touched_pages(page, page, 4 * page), Some((page, 2 * page)));
        // A range that runs past the region is cut at its end, never past it.
        assert_eq!(
            touched_pages(3 * page, 10 * page, 4 * page),
            Some((3 * page, 4 * page))
        );
    }

    #[test]
    fn an_empty_range_remaps_nothing() {
        assert_eq!(touched_pages(0, 0, 1 << 20), None);
        assert_eq!(touched_pages(1 << 20, 16, 1 << 20), None);
    }
}

#[cfg(test)]
mod capacity_tests {
    use poet_vm_image::layer::{Capacity, Layer};

    use super::super::ffi::{LAYER_BUDGET, LAYER_CAPACITY};

    /// Makes a tree of `folders` folders of 100 files each under `work/unpack/go` in a layer of
    /// `capacity`, and moves it to `usr/local/go`, as a toolchain's installer unpacks and places
    /// its tree.
    fn unpack_and_move(
        capacity: Capacity,
        folders: u32,
    ) -> Result<(), poet_vm_image::layer::LayerError> {
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        let bytes = poet_vm_testkit::image::image_of(&tree, 1);
        let image = poet_vm_image::Image::open(&bytes).unwrap();
        let total = poet_vm_image::layer::LayerLayout::new(capacity)
            .unwrap()
            .total as usize;
        let mut mem = vec![0u8; total];
        let mut layer = Layer::new(&mut mem, &image, capacity, LAYER_BUDGET)?;
        for at in [
            &b"work"[..],
            b"work/unpack",
            b"work/unpack/go",
            b"usr",
            b"usr/local",
        ] {
            layer.mkdir(at, 0o755, 0)?;
        }
        for f in 0..folders {
            let folder = format!("work/unpack/go/src/pkg{f:04}");
            if f == 0 {
                layer.mkdir(b"work/unpack/go/src", 0o755, 0)?;
            }
            layer.mkdir(folder.as_bytes(), 0o755, 0)?;
            for n in 0..100 {
                layer.create_file(format!("{folder}/file{n:03}.go").as_bytes(), 0o644, 0)?;
            }
        }
        layer.rename(b"work/unpack/go", b"usr/local/go")
    }

    #[test]
    fn a_worlds_layer_holds_a_toolchains_tree_unpacked_and_moved_into_place() {
        // 24,000 files, as a Go toolchain has more than 16,000 entries: a move gives each a new
        // row, so the rows must hold the tree twice.
        assert_eq!(unpack_and_move(LAYER_CAPACITY, 240), Ok(()));
        let before = Capacity {
            entries: 1 << 15,
            ..LAYER_CAPACITY
        };
        assert_eq!(
            unpack_and_move(before, 240),
            Err(poet_vm_image::layer::LayerError::Full),
            "the rows before held the tree once"
        );
    }
}
