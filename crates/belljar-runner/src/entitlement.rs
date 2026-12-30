//! macOS `com.apple.security.hypervisor` entitlement inspection and helper-binary signing.
//!
//! On macOS Apple silicon, any process that calls `Hypervisor.framework` must be signed with the
//! `com.apple.security.hypervisor` entitlement. Downstream applications often prefer not to sign
//! their main binary with that entitlement (for example, unsigned developer CLIs, editors, or
//! multi-process hosts that confine hypervisor access to a dedicated helper).
//!
//! This module provides:
//! - [`HYPERVISOR_ENTITLEMENTS`]: the XML entitlements plist.
//! - [`has_hypervisor_entitlement`]: runtime check of the current process image via macOS
//!   `Security.framework` (zero third-party crate dependencies).
//! - [`codesign_hypervisor`] and [`stage_signed_copy`]: ad-hoc signing of a helper binary on macOS.

use std::fs;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::Command;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicU64, Ordering};

use crate::RunnerError;

/// Apple entitlements plist granting `com.apple.security.hypervisor`.
pub const HYPERVISOR_ENTITLEMENTS: &str = "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
    <key>com.apple.security.hypervisor</key>
    <true/>
</dict>
</plist>
";

/// Checks whether the currently executing process holds the `com.apple.security.hypervisor`
/// entitlement.
///
/// On `aarch64-apple-darwin`, this queries `Security.framework` (`SecTaskCreateFromSelf` and
/// `SecTaskCopyValueForEntitlement`), inspecting the running image even if its file on disk has
/// since been replaced. Returns `false` on other targets.
pub fn has_hypervisor_entitlement() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        mac::has_hypervisor_entitlement()
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        false
    }
}

/// Ad-hoc signs `binary` with [`HYPERVISOR_ENTITLEMENTS`] using `/usr/bin/codesign` and verifies
/// the resulting signature.
///
/// Only supported on macOS; returns [`RunnerError::UnsupportedPlatform`] elsewhere.
pub fn codesign_hypervisor(binary: &Path) -> Result<(), RunnerError> {
    #[cfg(target_os = "macos")]
    {
        mac::codesign_hypervisor(binary)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = binary;
        Err(RunnerError::UnsupportedPlatform)
    }
}

/// Copies `source` to a fresh `destination` path (refusing if `destination` already exists, so the
/// original binary is never re-signed in place) and ad-hoc signs `destination` with
/// [`HYPERVISOR_ENTITLEMENTS`] on macOS.
///
/// Removes `destination` if signing fails.
pub fn stage_signed_copy(source: &Path, destination: &Path) -> Result<(), RunnerError> {
    if destination.symlink_metadata().is_ok() {
        return Err(RunnerError::DestinationExists {
            path: destination.to_path_buf(),
        });
    }
    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source_err| RunnerError::Io {
            context: format!("create parent folder {}", parent.display()),
            source: source_err,
        })?;
    }
    fs::copy(source, destination).map_err(|source_err| RunnerError::Io {
        context: format!(
            "copy runner {} to {}",
            source.display(),
            destination.display()
        ),
        source: source_err,
    })?;
    if let Err(error) = codesign_hypervisor(destination) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    static NEXT_PLIST: AtomicU64 = AtomicU64::new(1);

    pub(super) fn codesign_hypervisor(binary: &Path) -> Result<(), RunnerError> {
        let id = NEXT_PLIST.fetch_add(1, Ordering::Relaxed);
        let plist = std::env::temp_dir().join(format!(
            "belljar-hypervisor-{}-{id}.entitlements",
            std::process::id()
        ));
        fs::write(&plist, HYPERVISOR_ENTITLEMENTS).map_err(|source| RunnerError::Io {
            context: format!("write temporary entitlements {}", plist.display()),
            source,
        })?;

        let sign_out = Command::new("/usr/bin/codesign")
            .args(["--sign", "-", "--force", "--entitlements"])
            .arg(&plist)
            .arg(binary)
            .output();
        let _ = fs::remove_file(&plist);

        let sign_out = sign_out.map_err(|source| RunnerError::Io {
            context: "run /usr/bin/codesign".to_string(),
            source,
        })?;
        if !sign_out.status.success() {
            return Err(RunnerError::SigningFailed {
                path: binary.to_path_buf(),
                detail: String::from_utf8_lossy(&sign_out.stderr).trim().to_string(),
            });
        }

        let verify_out = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(binary)
            .output()
            .map_err(|source| RunnerError::Io {
                context: "verify signature with /usr/bin/codesign".to_string(),
                source,
            })?;
        if !verify_out.status.success() {
            return Err(RunnerError::SigningFailed {
                path: binary.to_path_buf(),
                detail: String::from_utf8_lossy(&verify_out.stderr)
                    .trim()
                    .to_string(),
            });
        }
        Ok(())
    }

    #[cfg(target_arch = "aarch64")]
    pub(super) fn has_hypervisor_entitlement() -> bool {
        use std::ffi::c_void;
        use std::ptr;

        type CFAllocatorRef = *const c_void;
        type CFTypeRef = *const c_void;
        type CFStringRef = *const c_void;
        type CFBooleanRef = *const c_void;
        type CFErrorRef = *mut c_void;
        type CFTypeID = usize;

        // kCFStringEncodingUTF8 = 0x0800_0100
        const UTF8_ENCODING: u32 = 0x0800_0100;
        const KEY: &[u8] = b"com.apple.security.hypervisor";

        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFStringCreateWithBytes(
                alloc: CFAllocatorRef,
                bytes: *const u8,
                num_bytes: isize,
                encoding: u32,
                is_external_representation: u8,
            ) -> CFStringRef;
            fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
            fn CFBooleanGetTypeID() -> CFTypeID;
            fn CFBooleanGetValue(boolean: CFBooleanRef) -> u8;
            fn CFRelease(cf: CFTypeRef);
        }

        #[link(name = "Security", kind = "framework")]
        unsafe extern "C" {
            fn SecTaskCreateFromSelf(allocator: CFAllocatorRef) -> CFTypeRef;
            fn SecTaskCopyValueForEntitlement(
                task: CFTypeRef,
                entitlement: CFStringRef,
                error: *mut CFErrorRef,
            ) -> CFTypeRef;
        }

        // SAFETY: All CoreFoundation and Security calls accept null allocators and null error
        // out-pointers. Every returned non-null owned CF object (`key`, `task`, `value`) is
        // released once with `CFRelease` before returning.
        unsafe {
            let key = CFStringCreateWithBytes(
                ptr::null(),
                KEY.as_ptr(),
                KEY.len() as isize,
                UTF8_ENCODING,
                0,
            );
            if key.is_null() {
                return false;
            }
            let task = SecTaskCreateFromSelf(ptr::null());
            if task.is_null() {
                CFRelease(key);
                return false;
            }
            let value = SecTaskCopyValueForEntitlement(task, key, ptr::null_mut());
            let entitled = !value.is_null()
                && CFGetTypeID(value) == CFBooleanGetTypeID()
                && CFBooleanGetValue(value) != 0;
            if !value.is_null() {
                CFRelease(value);
            }
            CFRelease(task);
            CFRelease(key);
            entitled
        }
    }
}
