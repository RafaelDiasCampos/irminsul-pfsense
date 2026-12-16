#!/bin/sh
set -eu

if [ -z "${GITHUB_WORKSPACE:-}" ]; then
    GITHUB_WORKSPACE=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
fi
export GITHUB_WORKSPACE
# Make offline data mode visible to Cargo build scripts even if the ports
# framework does not forward CARGO_ENV to the build environment.
export IRMS_DATA_OFFLINE=1

PF_PORTS_BRANCH=${PF_PORTS_BRANCH:-devel}

# A freshly booted FreeBSD cloud image can retain a pkg database lock whose
# owner PID no longer belongs to a pkg process. Wait for any real package
# operation to finish before clearing those stale records in this disposable
# build VM.
wait_for_pkg_idle() {
    attempt=0
    while pgrep -x pkg >/dev/null 2>&1 || pgrep -x pkg-static >/dev/null 2>&1; do
        attempt=$((attempt + 1))
        if [ "$attempt" -ge 300 ]; then
            echo "Timed out waiting for active pkg processes" >&2
            ps auxww | grep '[p]kg' >&2 || true
            exit 1
        fi
        sleep 2
    done
}

wait_for_pkg_idle
if [ -f /var/db/pkg/local.sqlite ]; then
    echo "Removing stale pkg database lock records"
    printf '%s\n' 'DELETE FROM pkg_lock_pid;' | pkg shell
fi

pkg install -y git rust pkgconf libpcap

git clone --depth 1 --filter=blob:none --sparse \
    --branch "$PF_PORTS_BRANCH" \
    https://github.com/pfsense/FreeBSD-ports.git /usr/ports
git -C /usr/ports sparse-checkout set Mk Templates

port_dir=/usr/ports/net/pfSense-pkg-irminsul
source_dir=/tmp/irminsul-source

mkdir -p "$port_dir" "$source_dir" "$GITHUB_WORKSPACE/dist"
cp -R "$GITHUB_WORKSPACE/pfsense/." "$port_dir/"
cp -R "$GITHUB_WORKSPACE/." "$source_dir/"
echo "Bundled game data snapshot SHA256:"
sha256 -q "$source_dir/data/game_data.json"

make -C "$port_dir" makesum \
    IRMS_LOCAL_SOURCE="$source_dir" \
    BATCH=yes

pkg_config=/tmp/irminsul-pkg.conf
cat > "$pkg_config" <<'EOF'
# pfSense provides libgcc_s.so.1 from its base OS, but does not install the
# FreeBSD-utilities-dev pkgbase package that the generic FreeBSD builder maps
# this library to. Do not turn that build-host provider into a package runtime
# dependency.
SHLIB_REQUIRE_IGNORE_GLOB: [ "libgcc_s.so.1" ]
EOF

PKG_CONFIG_FILE="$pkg_config" make -C "$port_dir" package \
    IRMS_LOCAL_SOURCE="$source_dir" \
    BATCH=yes \
    CARGO_BUILD_JOBS=2 \
    MAKE_JOBS_NUMBER=2

pkg_file=$(find "$port_dir/work" -type f \
    -name 'pfSense-pkg-irminsul-*.pkg' -print -quit)

if [ -z "$pkg_file" ]; then
    echo "No pfSense package found" >&2
    exit 1
fi

cp "$pkg_file" "$GITHUB_WORKSPACE/dist/"

echo "Package successfully built:"
ls -lh "$GITHUB_WORKSPACE/dist/"
