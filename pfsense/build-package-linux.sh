#!/usr/bin/env bash
set -Eeuo pipefail

# Run the pfSense package workflow directly on a Linux host. The package itself
# is still built in the FreeBSD VM, using pfsense/build-package.sh.

FREEBSD_VM_IMAGE=${FREEBSD_VM_IMAGE:-FreeBSD-16.0-CURRENT-amd64-BASIC-CLOUDINIT-ufs.qcow2.xz}
FREEBSD_VM_BASE_URL=${FREEBSD_VM_BASE_URL:-https://download.freebsd.org/ftp/snapshots/VM-IMAGES/16.0-CURRENT/amd64/Latest}
VM_MEMORY_MB=${VM_MEMORY_MB:-6144}
VM_CPUS=${VM_CPUS:-2}
VM_DISK_SIZE=${VM_DISK_SIZE:-32G}
SSH_PORT=${SSH_PORT:-10022}
KEEP_BUILD_DIR=${KEEP_BUILD_DIR:-0}

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
FREEBSD_VM_CACHE_DIR=${FREEBSD_VM_CACHE_DIR:-$REPO_ROOT/.cache/pfsense-freebsd-vm}

if [[ "$FREEBSD_VM_IMAGE" == */* ]]; then
    echo "FREEBSD_VM_IMAGE must be a filename, not a path." >&2
    exit 1
fi

if [[ $(uname -s) != Linux ]]; then
    echo "This script must run on Linux." >&2
    exit 1
fi

required_commands=(curl python3 sha512sum xz xorriso ssh-keygen ssh scp tar qemu-img qemu-system-x86_64)
for command_name in "${required_commands[@]}"; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        echo "Required command not found: $command_name" >&2
        exit 1
    fi
done

build_dir=$(mktemp -d "${TMPDIR:-/tmp}/irminsul-pfsense-build.XXXXXXXX")
disk_path="$build_dir/freebsd16-builder.qcow2"
seed_dir="$build_dir/cloud-init"
seed_iso="$build_dir/freebsd16-cloud-init.iso"
ssh_key="$build_dir/freebsd16-builder"
qemu_pidfile="$build_dir/freebsd16-builder.pid"
serial_log="$build_dir/freebsd16-serial.log"
image_xz="$build_dir/$FREEBSD_VM_IMAGE"
checksum_path="$build_dir/CHECKSUM.SHA512"
cached_image="$FREEBSD_VM_CACHE_DIR/$FREEBSD_VM_IMAGE"
cached_sha512="$cached_image.sha512"
cache_image_tmp="$FREEBSD_VM_CACHE_DIR/.${FREEBSD_VM_IMAGE}.download.$$"
cache_sha512_tmp="$cached_sha512.tmp.$$"

cleanup() {
    if [[ -f "$qemu_pidfile" ]]; then
        qemu_pid=$(<"$qemu_pidfile")
        if [[ -n "$qemu_pid" ]] && kill -0 "$qemu_pid" 2>/dev/null; then
            kill "$qemu_pid" 2>/dev/null || true
            wait "$qemu_pid" 2>/dev/null || true
        fi
    fi

    if [[ "$KEEP_BUILD_DIR" == 1 ]]; then
        echo "Preserved build files at: $build_dir"
    else
        rm -rf "$build_dir"
    fi
    rm -f "$cache_image_tmp" "$cache_sha512_tmp"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

ssh_args=(
    -i "$ssh_key"
    -p "$SSH_PORT"
    -o BatchMode=yes
    -o ConnectTimeout=5
    -o StrictHostKeyChecking=no
    -o UserKnownHostsFile=/dev/null
)
scp_args=(
    -i "$ssh_key"
    -P "$SSH_PORT"
    -o BatchMode=yes
    -o StrictHostKeyChecking=no
    -o UserKnownHostsFile=/dev/null
)

echo "Downloading FreeBSD VM checksum..."
curl --fail --location --retry 3 --retry-delay 2 \
    "$FREEBSD_VM_BASE_URL/CHECKSUM.SHA512" \
    --output "$checksum_path"

expected_sha512=$(python3 - "$checksum_path" "$FREEBSD_VM_IMAGE" <<'PY'
import re
import sys
from pathlib import Path

image_name = sys.argv[2]
if not image_name.endswith("ufs.qcow2.xz"):
    raise SystemExit(f"Unsupported FreeBSD VM image name: {image_name}")
prefix = image_name.removesuffix("ufs.qcow2.xz")
suffix = "-ufs.qcow2.xz"
checksums = []
for line in Path(sys.argv[1]).read_text().splitlines():
    match = re.fullmatch(r"SHA512 \(([^)]+)\) = ([0-9a-fA-F]{128})", line)
    if match and match.group(1).startswith(prefix) and match.group(1).endswith(suffix):
        checksums.append(match.group(2).lower())

if len(checksums) != 1:
    raise SystemExit(
        f"Expected one current FreeBSD 16 BASIC-CLOUDINIT UFS qcow2 checksum, "
        f"found {len(checksums)}."
    )
print(checksums[0])
PY
)

mkdir -p "$FREEBSD_VM_CACHE_DIR"
if [[ -f "$cached_image" && -f "$cached_sha512" ]] \
    && [[ $(<"$cached_sha512") == "$expected_sha512" ]]; then
    echo "Reusing verified FreeBSD VM image from $cached_image"
else
    echo "Downloading $FREEBSD_VM_IMAGE..."
    curl --fail --location --retry 3 --retry-delay 2 \
        "$FREEBSD_VM_BASE_URL/$FREEBSD_VM_IMAGE" \
        --output "$image_xz"
    printf '%s  %s\n' "$expected_sha512" "$image_xz" | sha512sum --check -
    cp "$image_xz" "$cache_image_tmp"
    printf '%s\n' "$expected_sha512" > "$cache_sha512_tmp"
    mv -f "$cache_image_tmp" "$cached_image"
    mv -f "$cache_sha512_tmp" "$cached_sha512"
fi
xz --decompress --stdout "$cached_image" > "$disk_path"

echo "Creating FreeBSD cloud-init seed..."
umask 077
ssh-keygen -q -t ed25519 -N '' -C irminsul-local-freebsd-builder -f "$ssh_key"
mkdir -p "$seed_dir"
SSH_PUBLIC_KEY_FILE="$ssh_key.pub" CLOUD_INIT_DIR="$seed_dir" python3 - <<'PY'
import os
from pathlib import Path

key = Path(os.environ["SSH_PUBLIC_KEY_FILE"]).read_text().strip()
cloud_init = Path(os.environ["CLOUD_INIT_DIR"])
(cloud_init / "meta-data").write_text(
    "instance-id: irminsul-freebsd16-builder\n"
    "local-hostname: irminsul-freebsd16-builder\n"
    f"public_keys:\n  - {key}\n"
)
(cloud_init / "user-data").write_text(f'''#cloud-config
disable_root: false
ssh_pwauth: false
ssh_authorized_keys:
  - {key}
network:
  ethernets:
    vtnet0:
      dhcp4: true
runcmd:
  - gpart resize -i 3 vtbd0
  - growfs -y /dev/vtbd0p3
  - sysrc ifconfig_vtnet0=DHCP
  - sysrc sshd_enable=YES
  - service sshd start
''')
PY
xorriso -as mkisofs -quiet -V cidata -J -r -o "$seed_iso" "$seed_dir"

echo "Starting the FreeBSD build VM..."
qemu-img resize "$disk_path" "$VM_DISK_SIZE"
qemu_acceleration=()
if [[ -r /dev/kvm && -w /dev/kvm ]]; then
    qemu_acceleration=(-enable-kvm)
    echo "Using KVM acceleration."
else
    echo "KVM is unavailable; QEMU will use software emulation."
fi

qemu-system-x86_64 \
    "${qemu_acceleration[@]}" \
    -name freebsd16-irminsul-builder \
    -m "$VM_MEMORY_MB" \
    -smp "$VM_CPUS" \
    -drive "file=$disk_path,format=qcow2,if=virtio" \
    -drive "file=$seed_iso,format=raw,media=cdrom,readonly=on" \
    -boot order=c \
    -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:$SSH_PORT-:22" \
    -device virtio-net-pci,netdev=net0 \
    -display none \
    -serial "file:$serial_log" \
    -monitor none \
    -daemonize \
    -pidfile "$qemu_pidfile"

echo "Waiting for the FreeBSD VM to finish booting..."
ssh_ready=false
for ((attempt = 1; attempt <= 240; attempt++)); do
    if ssh "${ssh_args[@]}" root@127.0.0.1 true 2>/dev/null; then
        ssh_ready=true
        break
    fi
    if ! kill -0 "$(<"$qemu_pidfile")" 2>/dev/null; then
        echo "The FreeBSD VM exited before SSH became available." >&2
        cat "$serial_log" >&2 || true
        exit 1
    fi
    sleep 10
done
if [[ "$ssh_ready" != true ]]; then
    echo "Timed out waiting for the FreeBSD VM to finish installing." >&2
    cat "$serial_log" >&2 || true
    exit 1
fi

echo "Copying source to the FreeBSD VM..."
tar -C "$REPO_ROOT" \
    --exclude='./.git' \
    --exclude='./dist' \
    -cf - . |
    ssh "${ssh_args[@]}" root@127.0.0.1 'mkdir -p /workspace && tar -C /workspace -xf -'

echo "Building the pfSense package in FreeBSD..."
ssh "${ssh_args[@]}" root@127.0.0.1 \
    'cd /workspace && sh pfsense/build-package.sh'

remote_package=$(ssh "${ssh_args[@]}" root@127.0.0.1 \
    "find /workspace/dist -maxdepth 1 -type f -name 'pfSense-pkg-irminsul-*.pkg' -print -quit")
if [[ -z "$remote_package" ]]; then
    echo "FreeBSD build completed without producing a package." >&2
    exit 1
fi

mkdir -p "$REPO_ROOT/dist"
scp "${scp_args[@]}" root@127.0.0.1:"$remote_package" "$REPO_ROOT/dist/"
echo "Package successfully built:"
ls -lh "$REPO_ROOT/dist/$(basename -- "$remote_package")"
