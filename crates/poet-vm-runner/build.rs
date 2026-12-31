//! Embeds a minimal `__TEXT,__info_plist` into the `poet-vm-runner` Mach-O binary on macOS so
//! ad-hoc signing with `com.apple.security.app-sandbox` launches cleanly as a standalone executable
//! without requiring a `.app` bundle wrapper.

use std::env;
use std::fs;
use std::path::PathBuf;

const INFO_PLIST: &str = "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
    <key>CFBundleIdentifier</key>
    <string>org.chrysopoet.poet-vm.runner</string>
    <key>CFBundleName</key>
    <string>poet-vm-runner</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>1</string>
</dict>
</plist>
";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let plist = out_dir.join("Info.plist");
        fs::write(&plist, INFO_PLIST).expect("write poet-vm-runner Info.plist");
        println!(
            "cargo:rustc-link-arg-bin=poet-vm-runner=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
    }
}
