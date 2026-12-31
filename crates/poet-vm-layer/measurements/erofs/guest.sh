#!/bin/sh
# Runs in a privileged Linux container: mounts one layout of one tree, drops the guest's caches,
# and reads every file twice with `measure host`, cold then warm. Prints
# {"cold": <measure host>, "warm": <measure host>}. Layouts: sidecar, embedded (this spike's
# images), mkfs (mkfs.erofs's own image of the tree) and virtiofs (the tree through the file
# server that shares the host's folders).
set -eu
layout=$1
tree=$2
mnt=/m
mkdir -p $mnt
img=
meta=
done_() {
    if [ "$layout" != virtiofs ]; then umount $mnt 2>/dev/null || true; fi
    if [ -n "$meta" ]; then losetup -d "$meta"; fi
    if [ -n "$img" ]; then losetup -d "$img"; fi
}
trap done_ EXIT
case $layout in
sidecar)
    img=$(losetup -f --show -r "/out/$tree.sidecar")
    meta=$(losetup -f --show -r "/out/$tree.sidecar.erofs")
    mount -t erofs -o ro,device="$img" "$meta" $mnt
    ;;
embedded) mount -t erofs -o ro,loop "/out/$tree.embedded" $mnt ;;
mkfs) mount -t erofs -o ro,loop "/out/$tree.mkfs.erofs" $mnt ;;
virtiofs) mnt=/trees/$tree ;;
*)
    echo "guest.sh: unknown layout $layout" >&2
    exit 2
    ;;
esac
sync
echo 3 >/proc/sys/vm/drop_caches
cold=$(/tools/measure host $mnt)
warm=$(/tools/measure host $mnt)
printf '{"cold":%s,"warm":%s}\n' "$cold" "$warm"
