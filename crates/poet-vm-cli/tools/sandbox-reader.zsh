#!/bin/zsh -f
# Sign a private copy of this checkout's release CLI for two fixed input files.
set -euo pipefail
export PATH=/usr/bin:/bin
umask 077
if (( $# != 3 )) || [[ -z "$1" || -z "$2" || "$3" != ?*.app ]]; then
    print -u2 'usage: sandbox-reader.zsh IMAGE PROGRAM DEST.app'
    exit 2
fi
root=${0:A:h:h:h:h}
binary="$root/target/release/poet-vm"
image=${1:A}
guest=${2:A}
app=${3:a}
for input in "$binary" "$image" "$guest"; do
    if [[ ! -f "$input" || ! -r "$input" ]]; then
        print -u2 "expected a readable file: $input"
        exit 2
    fi
done

# mkdir refuses an existing file, directory or symbolic link. Never re-sign in place.
mkdir "$app"
mkdir -p "$app/Contents/MacOS"
cp "$binary" "$app/Contents/MacOS/poet-vm"
printf '%s' '{
    "CFBundleIdentifier": "org.chrysopoet.poet-vm.reader",
    "CFBundleName": "Chrysopoet VM Reader",
    "CFBundlePackageType": "APPL",
    "CFBundleExecutable": "poet-vm",
    "CFBundleVersion": "1"
}' | plutil -convert xml1 -o "$app/Contents/Info.plist" -

# Keep the signed entitlements together with the reader for inspection.
mkdir "$app/Contents/Resources"
grants="$app/Contents/Resources/reader.plist"
jq -n --arg image "$image" --arg guest "$guest" '{
    "com.apple.security.app-sandbox": true,
    "com.apple.security.hypervisor": true,
    "com.apple.security.temporary-exception.files.absolute-path.read-only": [$image, $guest]
}' | plutil -convert xml1 -o "$grants" -
codesign --force --sign - --entitlements "$grants" "$app"
codesign --verify --strict "$app"
print -r -- "$app/Contents/MacOS/poet-vm"
