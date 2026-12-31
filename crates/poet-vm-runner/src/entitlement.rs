//! macOS entitlement inspection and helper-binary signing with default App Sandbox confinement.
//!
//! On macOS Apple silicon, any process that calls `Hypervisor.framework` must be signed with the
//! `com.apple.security.hypervisor` entitlement. By default, `poet-vm-runner` also requires
//! `com.apple.security.app-sandbox` so the out-of-process helper is confined by the macOS App
//! Sandbox and can only access paths explicitly granted via [`SandboxGrants`].
//!
//! This module provides:
//! - [`SANDBOXED_HYPERVISOR_ENTITLEMENTS`] and [`entitlements_plist`]: XML entitlements plists
//!   enabling App Sandbox and Hypervisor with optional path grants.
//! - [`HYPERVISOR_ENTITLEMENTS`]: hypervisor-only plist for explicit unsandboxed opt-out.
//! - [`has_hypervisor_entitlement`] and [`has_app_sandbox_entitlement`]: runtime checks of the
//!   current process image via macOS `Security.framework` (zero third-party crate dependencies).
//! - [`codesign_hypervisor`], [`codesign_sandboxed`], [`stage_signed_copy`], and
//!   [`stage_signed_copy_with_grants`]: ad-hoc signing of a helper binary on macOS.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicU64, Ordering};

use crate::RunnerError;

/// Apple entitlements plist granting `com.apple.security.hypervisor` without App Sandbox.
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

/// Default Apple entitlements plist enabling macOS App Sandbox confinement alongside
/// `com.apple.security.hypervisor`, with no extra filesystem or network exceptions.
pub const SANDBOXED_HYPERVISOR_ENTITLEMENTS: &str = "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
    <key>com.apple.security.app-sandbox</key>
    <true/>
    <key>com.apple.security.hypervisor</key>
    <true/>
</dict>
</plist>
";

/// Explicit filesystem path grants for a macOS App Sandbox-confined `poet-vm-runner` binary.
///
/// An empty [`SandboxGrants`] grants no paths outside the sandbox container and the helper's own
/// directory. Callers that pass image files, layer files, or snapshot paths located elsewhere
/// should grant the narrowest read-only or read-write paths needed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxGrants {
    read_only: Vec<PathBuf>,
    read_write: Vec<PathBuf>,
}

impl SandboxGrants {
    /// Creates an empty grant set (strictest App Sandbox confinement).
    pub fn new() -> Self {
        Self::default()
    }

    /// Grants read-only access to `path` (a file or a directory subtree).
    pub fn read_only(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_only.push(path.into());
        self
    }

    /// Grants read-write access to `path` (a file or a directory subtree).
    pub fn read_write(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_write.push(path.into());
        self
    }

    /// Returns the configured read-only path grants.
    pub fn read_only_paths(&self) -> &[PathBuf] {
        &self.read_only
    }

    /// Returns the configured read-write path grants.
    pub fn read_write_paths(&self) -> &[PathBuf] {
        &self.read_write
    }

    /// Returns `true` when no temporary path exceptions are requested.
    pub fn is_empty(&self) -> bool {
        self.read_only.is_empty() && self.read_write.is_empty()
    }
}

/// Renders an Apple entitlements XML plist enabling `com.apple.security.app-sandbox` and
/// `com.apple.security.hypervisor` together with any explicit path exceptions in `grants`.
pub fn entitlements_plist(grants: &SandboxGrants) -> String {
    if grants.is_empty() {
        return SANDBOXED_HYPERVISOR_ENTITLEMENTS.to_string();
    }
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
    <key>com.apple.security.app-sandbox</key>\n\
    <true/>\n\
    <key>com.apple.security.hypervisor</key>\n\
    <true/>\n",
    );
    write_path_array(
        &mut xml,
        "com.apple.security.temporary-exception.files.absolute-path.read-only",
        &grants.read_only,
    );
    write_path_array(
        &mut xml,
        "com.apple.security.temporary-exception.files.absolute-path.read-write",
        &grants.read_write,
    );
    xml.push_str("</dict>\n</plist>\n");
    xml
}

fn write_path_array(xml: &mut String, key: &str, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let _ = writeln!(xml, "    <key>{key}</key>");
    xml.push_str("    <array>\n");
    for path in paths {
        let normalized = normalize_grant_path(path);
        let escaped = xml_escape(&normalized);
        let _ = writeln!(xml, "        <string>{escaped}</string>");
    }
    xml.push_str("    </array>\n");
}

fn normalize_grant_path(path: &Path) -> String {
    let raw_str = path.to_string_lossy();
    let had_trailing_slash = raw_str.len() > 1 && raw_str.ends_with('/');
    let resolved = resolve_existing_prefix(path);
    let is_dir = resolved.is_dir() || had_trailing_slash;
    let mut text = resolved.to_string_lossy().into_owned();
    if is_dir && !text.ends_with('/') {
        text.push('/');
    }
    text
}

fn resolve_existing_prefix(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                if let Ok(mut canon) = fs::canonicalize(parent) {
                    for part in tail.into_iter().rev() {
                        canon.push(part);
                    }
                    return canon;
                }
                cur = parent;
            }
            _ => break,
        }
    }
    path.to_path_buf()
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Checks whether the currently executing process holds the `com.apple.security.hypervisor`
/// entitlement.
///
/// On `aarch64-apple-darwin`, this queries `Security.framework` (`SecTaskCreateFromSelf` and
/// `SecTaskCopyValueForEntitlement`), inspecting the running image even if its file on disk has
/// since been replaced. Returns `false` on other targets.
pub fn has_hypervisor_entitlement() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        mac::has_entitlement(b"com.apple.security.hypervisor")
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        false
    }
}

/// Checks whether the currently executing process holds the `com.apple.security.app-sandbox`
/// entitlement.
///
/// On `aarch64-apple-darwin`, this queries `Security.framework` (`SecTaskCreateFromSelf` and
/// `SecTaskCopyValueForEntitlement`). Returns `false` on other targets.
pub fn has_app_sandbox_entitlement() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        mac::has_entitlement(b"com.apple.security.app-sandbox")
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        false
    }
}

/// Ad-hoc signs `binary` with default App Sandbox + Hypervisor entitlements
/// ([`SANDBOXED_HYPERVISOR_ENTITLEMENTS`]) using `/usr/bin/codesign` and verifies the resulting
/// signature.
///
/// Only supported on macOS; returns [`RunnerError::UnsupportedPlatform`] elsewhere.
pub fn codesign_hypervisor(binary: &Path) -> Result<(), RunnerError> {
    codesign_sandboxed(binary, &SandboxGrants::new())
}

/// Ad-hoc signs `binary` with App Sandbox, Hypervisor, and explicit [`SandboxGrants`] using
/// `/usr/bin/codesign` and verifies the resulting signature.
///
/// Only supported on macOS; returns [`RunnerError::UnsupportedPlatform`] elsewhere.
pub fn codesign_sandboxed(binary: &Path, grants: &SandboxGrants) -> Result<(), RunnerError> {
    #[cfg(target_os = "macos")]
    {
        let plist = entitlements_plist(grants);
        mac::codesign_with_plist(binary, &plist)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (binary, grants);
        Err(RunnerError::UnsupportedPlatform)
    }
}

/// Ad-hoc signs `binary` with [`HYPERVISOR_ENTITLEMENTS`] only (without macOS App Sandbox).
///
/// Prefer [`codesign_hypervisor`] or [`codesign_sandboxed`] so the helper remains confined by
/// default. Only supported on macOS; returns [`RunnerError::UnsupportedPlatform`] elsewhere.
pub fn codesign_unsandboxed_hypervisor(binary: &Path) -> Result<(), RunnerError> {
    #[cfg(target_os = "macos")]
    {
        mac::codesign_with_plist(binary, HYPERVISOR_ENTITLEMENTS)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = binary;
        Err(RunnerError::UnsupportedPlatform)
    }
}

/// Copies `source` to a fresh `destination` path (refusing if `destination` already exists, so the
/// original binary is never re-signed in place) and ad-hoc signs `destination` with default App
/// Sandbox + Hypervisor entitlements ([`SANDBOXED_HYPERVISOR_ENTITLEMENTS`]) on macOS.
///
/// Removes `destination` if signing fails.
pub fn stage_signed_copy(source: &Path, destination: &Path) -> Result<(), RunnerError> {
    stage_signed_copy_with_grants(source, destination, &SandboxGrants::new())
}

/// Copies `source` to a fresh `destination` path (refusing if `destination` already exists, so the
/// original binary is never re-signed in place) and ad-hoc signs `destination` with App Sandbox,
/// Hypervisor, and explicit [`SandboxGrants`] on macOS.
///
/// Removes `destination` if signing fails.
pub fn stage_signed_copy_with_grants(
    source: &Path,
    destination: &Path,
    grants: &SandboxGrants,
) -> Result<(), RunnerError> {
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
    if let Err(error) = codesign_sandboxed(destination, grants) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;

    static NEXT_PLIST: AtomicU64 = AtomicU64::new(1);

    pub(super) fn codesign_with_plist(binary: &Path, plist_xml: &str) -> Result<(), RunnerError> {
        let id = NEXT_PLIST.fetch_add(1, Ordering::Relaxed);
        let plist = std::env::temp_dir().join(format!(
            "poet-vm-hypervisor-{}-{id}.entitlements",
            std::process::id()
        ));
        fs::write(&plist, plist_xml).map_err(|source| RunnerError::Io {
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
    pub(super) fn has_entitlement(key_bytes: &[u8]) -> bool {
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
                key_bytes.as_ptr(),
                key_bytes.len() as isize,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_grants_render_strict_sandboxed_hypervisor_plist() {
        let plist = entitlements_plist(&SandboxGrants::new());
        assert_eq!(plist, SANDBOXED_HYPERVISOR_ENTITLEMENTS);
        assert!(plist.contains("com.apple.security.app-sandbox"));
        assert!(plist.contains("com.apple.security.hypervisor"));
        assert!(!plist.contains("temporary-exception"));
    }

    #[test]
    fn grants_render_path_exceptions_and_escape_xml() {
        let grants = SandboxGrants::new()
            .read_only("/nonexistent/read&only/image.img")
            .read_write("/nonexistent/work<dir>/");
        let plist = entitlements_plist(&grants);
        assert!(
            plist.contains("com.apple.security.temporary-exception.files.absolute-path.read-only")
        );
        assert!(
            plist.contains("com.apple.security.temporary-exception.files.absolute-path.read-write")
        );
        assert!(plist.contains("<string>/nonexistent/read&amp;only/image.img</string>"));
        assert!(plist.contains("<string>/nonexistent/work&lt;dir&gt;/</string>"));
    }
}
