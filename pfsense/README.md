# pfSense package

The pfSense package adds the **Services > Irminsul** page and a background
packet-capture service. The service reads Genshin game packets, identifies the
player UID and nickname from the player-data notification, uses the UID as the
account key, and atomically replaces
`/var/db/irminsul/exports/<UID>.json` whenever it has both an inventory and a
character list for that UID. It stores the in-game account name in a matching
`<UID>.name` file and holds inventory packets until the account UID arrives.
It does not keep timestamped export history.

The JSON files are kept outside the web root with root-only directory and file
permissions. The pfSense page reads those files after the administrator has
authenticated to the WebGUI and offers a per-UID **Copy JSON** button. Packet
capture skips non-Ethernet pseudo-devices and drops identical UDP payloads seen
in the same direction on the same game port within a 10 ms window.
It associates notifications without a UID with the latest UID seen on that
connection and resets that association on reconnect.
The service appends concise connection and artifact-data events to
`/var/log/irminsul.log` without daily rotation.

## Build and install

pfSense packages are FreeBSD ports. Build on a FreeBSD host or VM matching the
target pfSense release. `Makefile.crates` pins the Cargo registry and Git
dependencies from `Cargo.lock`; regenerate that list with `make cargo-crates`
when updating the lockfile. For a published source release, set `PORTVERSION`
and `GH_TAGNAME` to a tag that contains the pfSense service before building.

To build the current checkout locally, run the package build script on a
FreeBSD host or VM matching the target pfSense ABI:

```sh
cd /path/to/irminsul
sh pfsense/build-package.sh
find dist -type f -name 'pfSense-pkg-irminsul-*.pkg' -print
```

The last command prints the built package path. Copy that package to the
firewall and install it with `pkg add`. The package is not listed in Netgate's
public package repository until this port is submitted and accepted there;
after that, it can be installed from the pfSense Package Manager.

```sh
pkg add /path/to/pfSense-pkg-irminsul-*.pkg
```

The build script filters pkgbase's automatically inferred dependency on
`FreeBSD-utilities-dev` for `libgcc_s.so.1`. That development package is not
needed at runtime; pfSense supplies the shared library from its base OS. A
package built before this adjustment still has the stale dependency. For that
older package, confirm `libgcc_s.so.1` exists on the firewall, then install it
with `pkg add -M` to accept the missing package record:

```sh
ldconfig -r | grep libgcc_s.so.1
pkg add -M /tmp/pfSense-pkg-irminsul-0.2.3.pkg
```

`-M` skips dependency checks for that install. After installation, check that
the binary resolves its libraries with `ldd /usr/local/sbin/irminsul-pfsense`.

### Run the same build from Linux

The workflow downloads the rolling FreeBSD 16.0-CURRENT amd64
`BASIC-CLOUDINIT` UFS qcow2 image from the
[FreeBSD VM image directory](https://download.freebsd.org/ftp/snapshots/VM-IMAGES/16.0-CURRENT/amd64/Latest/)
and verifies it against FreeBSD's SHA512 checksum. It attaches a NoCloud seed
with SSH and DHCP settings, boots the VM in QEMU, copies the source over SSH,
builds the package there, and copies the `.pkg` back to `dist/`.

On Linux, the workflow can be run locally with Docker Engine and `act`. On
Arch Linux, install them with:

```sh
sudo pacman -Syu docker act
sudo systemctl enable --now docker
sudo usermod -aG docker "$USER"
newgrp docker
```

From the repository root, run the FreeBSD 16 package job:

```sh
act workflow_dispatch \
  -W .github/workflows/pfsense.yml \
  -j build-pfsense-package \
  -P ubuntu-24.04=catthehacker/ubuntu:act-latest \
  --artifact-server-path /tmp/irminsul-act-artifacts
```

The package is copied to `dist/`; the artifact server stores the uploaded
workflow artifact under `/tmp/irminsul-act-artifacts/`. The workflow boots the
installer ISO with QEMU. Local runs are much faster with KVM available; without
it, QEMU falls back to software emulation. If that combination does not work on
your host, use the native FreeBSD instructions above or run the workflow on
GitHub Actions.

On an Ubuntu or Debian host, you can skip the Ubuntu runner container entirely
and run the job directly on the host. This avoids downloading any Ubuntu runner
image, but still builds and boots the FreeBSD VM:

```sh
act workflow_dispatch \
  -W .github/workflows/pfsense.yml \
  -j build-pfsense-package \
  -P ubuntu-24.04=-self-hosted \
  --artifact-server-path /tmp/irminsul-act-artifacts
```

This direct mode uses the host's `apt-get` and `sudo`, matching the workflow's
runner setup. Do not use it unchanged on Arch; use the container command above.

The GitHub Actions workflow named **pfSense package** targets pfSense 26.10 and
checks out the `devel` branch of Netgate's FreeBSD ports tree. The
`plus-RELENG_26_11` branch name applies to pfSense source and does not exist in
the ports repository. The workflow uploads the `.pkg` file as an artifact and
runs for changes to the service and port on `main`, pull requests targeting
`main`, or manually from the Actions tab. The package advertises the
`FreeBSD:16:amd64` ABI.

The builder image is the rolling FreeBSD 16.0-CURRENT `Latest` VM image, so its
base revision can advance independently of a pfSense update. Keep the target
firewall updated to pfSense 26.10 before installing a package built from a
newer snapshot.

After installation, open **Services > Irminsul**. The rc service is enabled by
default and starts packet capture on active interfaces for Genshin's UDP game
ports. Allow the game client's traffic to traverse the firewall while entering
the game so the inventory and character packets are observed.

The build embeds the checked-in game-data snapshot to keep the pfSense ports
build offline and reproducible. This repository's automated build produces the
pfSense package only.
