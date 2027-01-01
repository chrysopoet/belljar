#[cfg(test)]
mod cases {
    use super::super::*;
    use crate::errno;
    use std::vec::Vec;

    const HIGH: (u64, u64) = (0x4020_0000, 0x8000_0000);
    const LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
    const WIN: (u64, u64) = (0x1_0000_0000, 0x6F_0000_0000);

    fn two_ranges() -> Heap {
        Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(HIGH.0))
            .and_then(|h| h.with_other_range(LOW))
            .expect("two ranges")
    }

    #[test]
    fn a_heap_has_its_two_ranges_higher_first_whichever_it_was_made_in() {
        assert_eq!(two_ranges().program_ranges(), [HIGH, LOW]);
        let low = Heap::split(0x60_0000, LOW.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(LOW.0))
            .and_then(|h| h.with_other_range(HIGH))
            .expect("made low");
        assert_eq!(low.program_ranges(), [HIGH, LOW]);
        let one = Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1).unwrap();
        assert_eq!(one.program_ranges(), [(0x4040_0000, HIGH.1), (0, 0)]);
    }

    #[test]
    fn a_second_range_that_meets_the_first_or_the_window_is_refused() {
        let base = Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(HIGH.0))
            .unwrap();
        for bad in [
            (0x4000_0000, 0x4040_0000),
            (0x20_0000, 0x20_0000),
            (0x20_0001, 0x4000_0000),
            (0x20_0000, WIN.0 + 0x1000),
        ] {
            assert!(base.clone().with_other_range(bad).is_none(), "{bad:x?}");
        }
    }

    #[test]
    fn a_restart_moves_to_the_other_range_and_keeps_both() {
        let heap = two_ranges();
        let low = heap.restart_in(0x60_0000, LOW).expect("low");
        assert_eq!(low.program_range(), LOW);
        assert_eq!(low.program_ranges(), [HIGH, LOW]);
        let back = low.restart_in(0x4040_0000, HIGH).expect("high again");
        assert_eq!(back.program_range(), HIGH);
        // The break must start inside the range, and the range must be one the space has.
        assert!(heap.restart_in(LOW.1, LOW).is_none());
        assert!(heap.restart_in(0x60_0000, (0x1000, 0x10_0000)).is_none());
        // A plain restart stays where it was.
        assert_eq!(low.restart(0x80_0000).unwrap().program_range(), LOW);
    }

    /// A memory over a vector, which records what is released.
    struct Mem {
        align: bool,
        base: u64,
        bytes: Vec<u8>,
        released: Vec<(u64, u64)>,
    }

    impl Memory for Mem {
        fn align_large_mappings(&self) -> bool {
            self.align
        }

        fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
            let at = addr.checked_sub(self.base)? as usize;
            self.bytes.get(at..at.checked_add(len)?)
        }
        fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
            let at = addr.checked_sub(self.base)? as usize;
            self.bytes.get_mut(at..at.checked_add(len)?)
        }
        fn release(&mut self, addr: u64, len: u64) {
            self.released.push((addr, len));
            let _ = self.zero(addr, len as usize);
        }
    }

    const BASE: u64 = 0x20_0000;
    const SIZE: u64 = 64 << 20;

    fn arena() -> (Heap, Mem) {
        let heap = Heap::new(BASE, BASE + SIZE).expect("aligned arena");
        let mem = Mem {
            align: false,
            base: BASE,
            bytes: std::vec![0xAB; SIZE as usize],
            released: Vec::new(),
        };
        (heap, mem)
    }

    fn anon() -> u64 {
        map::PRIVATE | map::ANONYMOUS
    }

    #[test]
    fn compact_alignment_starts_at_half_a_block() {
        let (mut heap, mut mem) = arena();
        mem.align = true;
        let top = BASE + SIZE;
        let half = BLOCK / 2;
        assert_eq!(heap.mmap(&mut mem, 0, half, 3, anon()), Ok(top - BLOCK));
        let small = half - PAGE;
        assert_eq!(heap.mmap(&mut mem, 0, small, 3, anon()), Ok(top - small));
    }

    #[test]
    fn compact_alignment_keeps_the_highest_gap_when_rounding_would_overlap() {
        let (mut heap, mut mem) = arena();
        mem.align = true;
        let top = BASE + SIZE;
        let len = BLOCK + PAGE;
        let aligned = top - 2 * BLOCK;
        assert_eq!(heap.mmap(&mut mem, 0, len, 3, anon()), Ok(aligned));
        assert_eq!(heap.munmap(&mut mem, aligned, len), 0);
        let fixed = anon() | map::FIXED;
        assert_eq!(heap.mmap(&mut mem, aligned, PAGE, 3, fixed), Ok(aligned));
        mem.bytes_mut(aligned, 1).unwrap()[0] = 7;
        assert_eq!(heap.mmap(&mut mem, 0, len, 3, anon()), Ok(top - len));
        assert_eq!(mem.bytes(aligned, 1).unwrap(), &[7]);
    }

    #[test]
    fn an_address_space_must_be_page_aligned_and_ordered() {
        assert!(Heap::new(BASE + 1, BASE + SIZE).is_none());
        assert!(Heap::new(BASE + SIZE, BASE).is_none());
        assert!(Heap::new(BASE, BASE + SIZE).is_some());
        assert!(Heap::split(BASE, BASE + SIZE, BASE + SIZE, BASE + 2 * SIZE).is_some());
        assert!(
            Heap::split(BASE, BASE + SIZE, BASE + PAGE, BASE + 2 * SIZE).is_none(),
            "a window that overlaps the break"
        );
        assert!(
            Heap::new(BASE, BASE + SIZE)
                .unwrap()
                .with_stack(PAGE, 0)
                .is_none()
        );
    }

    #[test]
    fn a_new_mapping_is_zero_even_over_old_bytes() {
        let (mut heap, mut mem) = arena();
        let at = heap
            .mmap(&mut mem, 0, 3 * PAGE, prot::READ | prot::WRITE, anon())
            .unwrap();
        assert_eq!(at, BASE + SIZE - 3 * PAGE);
        assert!(
            mem.bytes(at, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert_eq!(mem.bytes(at - 1, 1).unwrap(), &[0xAB]);
    }

    #[test]
    fn mmap_refuses_what_is_not_supported_with_its_own_error() {
        let (mut heap, mut mem) = arena();
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::FIXED | anon()),
            Err(errno::ENOMEM),
            "a fixed address outside the window"
        );
        assert_eq!(heap.mmap(&mut mem, 0, PAGE, 8, anon()), Err(errno::EINVAL));
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::SHARED | anon()),
            Err(errno::ENOSYS)
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::PRIVATE),
            Err(errno::ENODEV)
        );
        assert_eq!(heap.mmap(&mut mem, 0, 0, 3, anon()), Err(errno::EINVAL));
        assert_eq!(
            heap.mmap(&mut mem, 0, SIZE + PAGE, 3, anon()),
            Err(errno::ENOMEM)
        );
    }

    #[test]
    fn a_fixed_mapping_is_zeroed_and_replaces_what_was_there() {
        let (mut heap, mut mem) = arena();
        let at = BASE + 16 * PAGE;
        mem.bytes_mut(at, 1).unwrap()[0] = 9;
        assert_eq!(
            heap.mmap(&mut mem, at, 2 * PAGE, 5, map::FIXED | anon()),
            Ok(at)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[0], "zeroed");
        mem.bytes_mut(at, 1).unwrap()[0] = 9;
        assert_eq!(
            heap.mmap(&mut mem, at, PAGE, 3, map::FIXED_NOREPLACE | anon()),
            Err(errno::EEXIST)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[9], "and nothing was changed");
        assert_eq!(
            heap.mmap(&mut mem, at, PAGE, 3, map::FIXED | anon()),
            Ok(at)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[0], "FIXED replaces");
        assert_eq!(heap.count, 2, "distinct protections keep separate spans");
        assert_eq!(heap.prot_at(at), Some(3));
        assert_eq!(heap.prot_at(at + PAGE), Some(5));
        assert!(heap.covers(at, 2 * PAGE));
    }

    #[test]
    fn every_protection_is_accepted_and_none_is_refused_as_unsupported() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, PAGE, 0, anon()).unwrap();
        assert_eq!(heap.prot_at(at), Some(0));
        for p in 0..=7 {
            assert_eq!(heap.mprotect(&mut mem, at, PAGE, p), 0);
            assert_eq!(heap.prot_at(at), Some(p as u8));
        }
        assert_eq!(heap.mprotect(&mut mem, at, PAGE, 8), -errno::EINVAL);
    }

    #[test]
    fn the_loaded_segments_below_the_base_take_mprotect_and_munmap() {
        let (heap, mut mem) = arena();
        let mut heap = heap.with_floor(BASE - 8 * PAGE).unwrap();
        assert_eq!(
            heap.mprotect(&mut mem, BASE - 4 * PAGE, 2 * PAGE, prot::READ),
            0
        );
        assert_eq!(heap.prot_at(BASE - 4 * PAGE), Some(prot::READ as u8));
        assert_eq!(heap.munmap(&mut mem, BASE - 4 * PAGE, 2 * PAGE), 0);
        assert!(heap.covers(BASE - 4 * PAGE, PAGE), "and they stay mapped");
        assert!(heap.with_floor(BASE + PAGE).is_none());
    }

    #[test]
    fn munmap_frees_pages_and_the_next_mapping_reuses_them_zeroed() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        mem.bytes_mut(a, 1).unwrap()[0] = 7;
        assert_eq!(heap.munmap(&mut mem, a, PAGE), 0);
        assert!(!heap.covers(a, 1));
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, b);
        assert_eq!(mem.bytes(b, 1).unwrap(), &[0]);
    }

    #[test]
    fn munmap_in_the_middle_splits_a_span() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 3 * PAGE, 3, anon()).unwrap();
        assert_eq!(heap.munmap(&mut mem, a + PAGE, PAGE), 0);
        assert_eq!(heap.count, 2);
        assert!(heap.covers(a, PAGE) && heap.covers(a + 2 * PAGE, PAGE));
        assert!(!heap.covers(a + PAGE, PAGE));
        assert!(!heap.covers(a, 3 * PAGE));
    }

    fn fill(mem: &mut Mem, at: u64, len: u64) {
        for (i, b) in mem
            .bytes_mut(at, len as usize)
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            *b = (i % 251) as u8;
        }
    }

    fn filled(mem: &Mem, at: u64, len: u64) -> bool {
        mem.bytes(at, len as usize)
            .unwrap()
            .iter()
            .enumerate()
            .all(|(i, b)| *b == (i % 251) as u8)
    }

    #[test]
    fn mremap_shrinks_in_place_and_gives_back_the_tail() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 4 * PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mremap(&mut mem, at, 4 * PAGE, PAGE, 0), Ok(at));
        assert!(heap.covers(at, PAGE));
        assert!(
            !heap.covers(at + PAGE, PAGE),
            "the tail is no longer mapped"
        );
    }

    #[test]
    fn mremap_grows_in_place_when_the_pages_after_are_free() {
        let (mut heap, mut mem) = arena();
        let below = heap.mmap(&mut mem, 0, 4 * PAGE, 3, anon()).unwrap();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        assert_eq!(at + 2 * PAGE, below, "placed from the top down");
        heap.munmap(&mut mem, below, 4 * PAGE);
        fill(&mut mem, at, 2 * PAGE);
        mem.bytes_mut(below, 1).unwrap()[0] = 0xEE;
        assert_eq!(heap.mremap(&mut mem, at, 2 * PAGE, 5 * PAGE, 0), Ok(at));
        assert!(filled(&mem, at, 2 * PAGE), "the bytes stay");
        assert!(
            mem.bytes(at + 2 * PAGE, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0),
            "the new pages are zero"
        );
        assert!(heap.covers(at, 5 * PAGE));
    }

    #[test]
    fn mremap_moves_with_its_bytes_only_when_it_may() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        // The first mapping is at the top of the window, so it cannot grow where it is.
        fill(&mut mem, at, 2 * PAGE);
        assert_eq!(
            heap.mremap(&mut mem, at, 2 * PAGE, 8 * PAGE, 0),
            Err(errno::ENOMEM),
            "no room after it, and not allowed to move"
        );
        assert!(filled(&mem, at, 2 * PAGE), "a refusal changes nothing");
        let moved = heap
            .mremap(&mut mem, at, 2 * PAGE, 8 * PAGE, remap::MAYMOVE)
            .unwrap();
        assert_ne!(moved, at);
        assert!(filled(&mem, moved, 2 * PAGE), "the bytes moved with it");
        assert!(
            mem.bytes(moved + 2 * PAGE, (6 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert!(heap.covers(moved, 8 * PAGE));
        assert!(!heap.covers(at, PAGE), "the old range is no longer mapped");
    }

    #[test]
    fn mremap_refuses_what_linux_refuses_and_what_is_not_supported() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        let mut call = |addr, old, new, flags| heap.mremap(&mut mem, addr, old, new, flags);
        assert_eq!(
            call(at + 1, PAGE, 2 * PAGE, 0),
            Err(errno::EINVAL),
            "misaligned"
        );
        assert_eq!(call(at, PAGE, 0, 0), Err(errno::EINVAL), "no new length");
        assert_eq!(call(at, 0, PAGE, 1), Err(errno::EINVAL), "a shared copy");
        assert_eq!(
            call(at, PAGE, 2 * PAGE, 8),
            Err(errno::EINVAL),
            "an unknown flag"
        );
        assert_eq!(
            call(at, PAGE, 2 * PAGE, 3),
            Err(errno::ENOSYS),
            "MREMAP_FIXED"
        );
        assert_eq!(
            call(at, PAGE, PAGE, 5),
            Err(errno::ENOSYS),
            "MREMAP_DONTUNMAP"
        );
        assert_eq!(
            call(at, 3 * PAGE, 4 * PAGE, 1),
            Err(errno::EFAULT),
            "past the mapping"
        );
        assert_eq!(
            call(BASE, PAGE, 2 * PAGE, 1),
            Err(errno::EFAULT),
            "outside the window"
        );
        assert_eq!(
            call(at, u64::MAX, PAGE, 1),
            Err(errno::EINVAL),
            "a length that overflows"
        );
    }

    #[test]
    fn munmap_refuses_a_misaligned_address_and_a_range_outside_the_window() {
        let (mut heap, mut mem) = arena();
        assert_eq!(heap.munmap(&mut mem, BASE + 1, PAGE), -errno::EINVAL);
        assert_eq!(heap.munmap(&mut mem, BASE - PAGE, PAGE), -errno::EINVAL);
        assert_eq!(heap.munmap(&mut mem, BASE, u64::MAX), -errno::EINVAL);
    }

    #[test]
    fn a_block_nothing_maps_goes_back_to_the_memory() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 2 * BLOCK, 3, anon()).unwrap();
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a % BLOCK, 0, "the window's top is a block boundary");
        assert_eq!(heap.munmap(&mut mem, a, BLOCK + PAGE), 0);
        assert_eq!(
            mem.released,
            [(a, BLOCK)],
            "the second block still holds a page"
        );
        assert_eq!(heap.munmap(&mut mem, a + BLOCK + PAGE, BLOCK - PAGE), 0);
        assert_eq!(mem.released.last(), Some(&(a + BLOCK, BLOCK)));
        let _ = b;
    }

    #[test]
    fn brk_grows_zeroed_and_shrinks_and_refuses_what_it_cannot_give() {
        let (mut heap, mut mem) = arena();
        assert_eq!(heap.brk(&mut mem, 0), BASE);
        assert_eq!(heap.brk(&mut mem, BASE + 2 * PAGE + 5), BASE + 2 * PAGE + 5);
        assert!(
            mem.bytes(BASE, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert!(heap.covers(BASE, 3 * PAGE));
        assert_eq!(heap.brk(&mut mem, BASE - PAGE), BASE + 2 * PAGE + 5);
        assert_eq!(heap.brk(&mut mem, BASE + SIZE + PAGE), BASE + 2 * PAGE + 5);
        assert_eq!(heap.brk(&mut mem, BASE), BASE);
        assert!(!heap.covers(BASE, 1));
    }

    #[test]
    fn brk_does_not_grow_over_a_mapping() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, BASE + SIZE - PAGE);
        assert_eq!(heap.brk(&mut mem, BASE + PAGE), BASE + PAGE);
        assert_eq!(heap.brk(&mut mem, a + PAGE), BASE + PAGE);
    }

    #[test]
    fn a_split_space_keeps_the_break_and_the_mappings_apart() {
        let lo = BASE + SIZE;
        let mut heap = Heap::split(BASE, BASE + SIZE, lo, lo + SIZE)
            .unwrap()
            .with_stack(lo + 2 * SIZE, lo + 2 * SIZE + BLOCK)
            .unwrap();
        let mut mem = Mem {
            align: false,
            base: BASE,
            bytes: std::vec![0; (3 * SIZE + BLOCK) as usize],
            released: Vec::new(),
        };
        assert_eq!(
            heap.brk(&mut mem, BASE + SIZE),
            BASE + SIZE,
            "the whole break"
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, anon()),
            Ok(lo + SIZE - PAGE)
        );
        assert_eq!(
            heap.mmap(&mut mem, BASE + SIZE - PAGE, PAGE, 3, map::FIXED | anon()),
            Err(errno::ENOMEM),
            "a fixed mapping stays in the window"
        );
        assert!(heap.covers(lo + 2 * SIZE + 5, 8), "the stack is mapped");
        #[cfg(feature = "counts")]
        {
            use crate::pool::Origin;
            assert_eq!(heap.fault_origin(BASE), Origin::Break);
            assert_eq!(heap.fault_origin(lo + 2 * SIZE), Origin::Stack);
            assert_eq!(heap.fault_origin(lo + SIZE - 1), Origin::SmallMapping);
        }
        assert!(!heap.covers(lo + 2 * SIZE - 1, 2), "below it is not");
    }

    #[test]
    fn madvise_releases_whole_blocks_zeroes_the_edges_and_keeps_the_mapping() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 3 * BLOCK, 3, anon()).unwrap();
        mem.bytes_mut(a, (3 * BLOCK) as usize).unwrap().fill(1);
        let from = a + BLOCK - PAGE;
        assert_eq!(
            heap.madvise(&mut mem, from, BLOCK + 2 * PAGE, advice::DONTNEED),
            0
        );
        assert_eq!(mem.released, [(a + BLOCK, BLOCK)]);
        assert!(
            mem.bytes(from, (BLOCK + 2 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert_eq!(mem.bytes(from - 1, 1).unwrap(), &[1]);
        assert_eq!(mem.bytes(a + 2 * BLOCK + PAGE, 1).unwrap(), &[1]);
        assert!(heap.covers(a, 3 * BLOCK));
        assert_eq!(heap.madvise(&mut mem, a, PAGE, 99), -errno::EINVAL);
        assert_eq!(heap.madvise(&mut mem, a, PAGE, advice::NORMAL), 0);
        assert_eq!(
            heap.madvise(&mut mem, BASE, PAGE, advice::DONTNEED),
            -errno::ENOMEM
        );
    }

    #[test]
    fn a_huge_length_is_an_errno_and_not_a_panic() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mprotect(&mut mem, a, u64::MAX, 3), -errno::ENOMEM);
        assert_eq!(heap.munmap(&mut mem, a, u64::MAX), -errno::EINVAL);
        assert_eq!(
            heap.mmap(&mut mem, 0, u64::MAX, 3, anon()),
            Err(errno::ENOMEM)
        );
        assert_eq!(
            heap.madvise(&mut mem, a, u64::MAX, advice::DONTNEED),
            -errno::ENOMEM
        );
        assert!(!heap.covers(a, u64::MAX));
    }

    #[test]
    fn mprotect_checks_the_range_is_mapped() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(
            heap.mprotect(&mut mem, a, PAGE, prot::READ | prot::WRITE),
            0
        );
        assert_eq!(heap.mprotect(&mut mem, a + 1, PAGE, 3), -errno::EINVAL);
        assert_eq!(heap.mprotect(&mut mem, a - PAGE, PAGE, 3), -errno::ENOMEM);
        assert_eq!(
            heap.mprotect(&mut mem, BASE + SIZE, PAGE, 3),
            -errno::ENOMEM
        );
    }

    /// A record copied over one with more spans behaves as its source, and the spans
    /// left past its count are never seen.
    #[test]
    fn a_copy_over_a_larger_record_behaves_as_its_source() {
        let (mut big, mut mem) = arena();
        for i in 0..40u64 {
            big.take_at(&mut mem, BASE + 4 * i * PAGE, 3 * PAGE, false)
                .unwrap();
        }
        let (mut small, _) = arena();
        small.take_at(&mut mem, BASE, PAGE, false).unwrap();
        let brk = small.brk(&mut mem, small.base + 5 * PAGE);
        big.copy_from(&small);
        assert_eq!(big.count, 1);
        assert!(big.covers(BASE, PAGE));
        assert!(
            !big.covers(BASE + 4 * PAGE, PAGE),
            "a span of the old record is gone"
        );
        assert_eq!(big.brk(&mut mem, 0), brk, "the break is the source's");
        assert_eq!(big.program_ranges(), small.program_ranges());
        // Mapping where the old record had spans works, as in the source.
        assert_eq!(
            big.take_at(&mut mem, BASE + 4 * PAGE, 3 * PAGE, false)
                .map(|_| ()),
            Ok(())
        );
        assert_eq!(big.count, 2);
    }

    #[test]
    fn too_many_spans_is_enomem_and_changes_nothing() {
        let (mut heap, mut mem) = arena();
        for i in 0..MAX_SPANS as u64 {
            heap.take_at(&mut mem, BASE + 4 * i * PAGE, 3 * PAGE, false)
                .unwrap();
        }
        assert_eq!(heap.count, MAX_SPANS);
        assert_eq!(
            heap.munmap(&mut mem, BASE + PAGE, PAGE),
            -errno::ENOMEM,
            "a split needs one more span"
        );
        assert!(heap.covers(BASE, 3 * PAGE), "and nothing changed");
        assert_eq!(heap.mmap(&mut mem, 0, PAGE, 3, anon()), Err(errno::ENOMEM));
        assert_eq!(
            heap.munmap(&mut mem, BASE, 3 * PAGE),
            0,
            "a whole span goes"
        );
        assert_eq!(heap.count, MAX_SPANS - 1);
    }
}
