//! The footprint of a read of a large image: the process's physical footprint, as the kernel
//! counts it, before and after a world reads a 64 MiB image mapped from its file (ADR 0004,
//! decision 3). A probe of the platform, so it is macOS on Apple silicon only.

use std::path::Path;

use belljar::{Platform, World};

use crate::HvfPlatform;

/// What a measured read of the image cost the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footprint {
    /// The process's physical footprint before the measured world, in bytes.
    pub before: u64,
    /// The process's physical footprint after it, in bytes.
    pub after: u64,
    /// The bytes the image holds, as the file's length.
    pub image_bytes: u64,
    /// The status the program exited with.
    pub status: i32,
}

impl Footprint {
    /// The growth of the footprint across the measured world; zero if it shrank.
    pub fn added(&self) -> u64 {
        self.after.saturating_sub(self.before)
    }
}

#[repr(C)]
#[derive(Default)]
struct TaskVmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    resident_size: u64,
    resident_size_peak: u64,
    device: u64,
    device_peak: u64,
    internal: u64,
    internal_peak: u64,
    external: u64,
    external_peak: u64,
    reusable: u64,
    reusable_peak: u64,
    purgeable_volatile_pmap: u64,
    purgeable_volatile_resident: u64,
    purgeable_volatile_virtual: u64,
    compressed: u64,
    compressed_peak: u64,
    compressed_lifetime: u64,
    phys_footprint: u64,
}

unsafe extern "C" {
    fn mach_task_self() -> u32;
    fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
}

/// The process's physical footprint, as the kernel counts it.
fn footprint() -> u64 {
    const TASK_VM_INFO: u32 = 22;
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / 4) as u32;
    // SAFETY: the kernel fills a struct of the size given, for this process's own task.
    let code = unsafe {
        task_info(
            mach_task_self(),
            TASK_VM_INFO,
            (&mut info as *mut TaskVmInfo).cast(),
            &mut count,
        )
    };
    assert_eq!(code, 0, "task_info");
    info.phys_footprint
}

/// The process's physical footprint now, in bytes: the process's own, as the kernel counts it.
pub fn process_footprint() -> u64 {
    footprint()
}

/// Measures a world's read of `image` running `program`: a first world warms the page cache and
/// the framework, then the measured one runs. With `layer`, both worlds write a layer at that path
/// (ADR 0023), so the figure includes what making a layer costs. `args` are the program's
/// arguments, its name first; empty for none. The footprint is the whole process's, so run one
/// measurement at a time in a process.
pub fn measure_read(
    image: &Path,
    program: &[u8],
    args: &[&[u8]],
    layer: Option<&Path>,
) -> Result<Footprint, belljar::Error> {
    let image_bytes = std::fs::metadata(image)
        .map_err(|_| belljar::Error::ImageUnreadable {
            path: image.to_path_buf(),
        })?
        .len();
    let mut platform = HvfPlatform::new()?;
    let mut world = World::new(program.to_vec()).image(image);
    if !args.is_empty() {
        world = world.args(args.iter().map(|a| a.to_vec()).collect());
    }
    if let Some(layer) = layer {
        world = world.layer(layer);
    }
    platform.run(&world)?;
    let before = footprint();
    let out = platform.run(&world)?;
    let after = footprint();
    Ok(Footprint {
        before,
        after,
        image_bytes,
        status: out.status,
    })
}
