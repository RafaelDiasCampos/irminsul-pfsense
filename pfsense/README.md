# pfSense package

The pfSense package adds the **Services > Irminsul** page and a background
packet-capture service. The service reads Genshin game packets, identifies the
player UID and nickname from `WorldPlayerInfoNotify` (protocol 7.3), and uses
the UID as the account key. It also falls back to `PacketHead.user_id` when an
identity notification is absent. If neither packet source provides a UID, you
can configure a last-resort UID in pfSense's rc configuration. The service
atomically replaces
`/var/db/irminsul/exports/<UID>.json` whenever it has both an inventory and a
character list for that UID. It stores the in-game account name in a matching
`<UID>.name` file and buffers inventory packets until a UID is available. It
does not keep timestamped export history.

The JSON files are kept outside the web root with root-only directory and file
permissions. The pfSense page reads those files after the administrator has
authenticated to the WebGUI and offers a per-UID **Copy JSON** button. Packet
capture skips non-Ethernet pseudo-devices and drops identical UDP payloads seen
in the same direction on the same game port within a 10 ms window.
It associates notifications without a UID with the latest UID seen on that
connection and retains the last UID across game reconnects within the service
process. A newly received UID replaces it. If the player switches accounts and
the new session provides no UID, the retained UID may be used for that session.
The service appends concise connection and artifact-data events to
`/var/log/irminsul.log` without daily rotation.

### Troubleshoot capture and inventory parsing

For packet and parser diagnostics, stop the background service and run the
binary in the foreground as root:

```sh
service irminsul stop
/usr/local/sbin/irminsul-pfsense -v
```

`-v` prints debug diagnostics to the terminal. Use `-vv` for trace-level
output, which is substantially more detailed. The file at
`/var/log/irminsul.log` remains limited to concise service events. During
inventory troubleshooting, look for `AvatarDataNotify` and `PlayerStoreNotify`
messages and decode warnings in the terminal output. Press Ctrl-C to stop the
foreground process, then run `service irminsul start` to resume the background
service.

If the capture never provides a UID in either the identity notification or
packet header, configure a known account UID as the last resort and restart the
service:

```sh
sysrc irminsul_fallback_uid=615783134
service irminsul restart
```

The fallback UID is provisional: if the capture later identifies a different
UID, the service reprocesses the buffered inventory under that UID.

## Build and install

pfSense packages are FreeBSD ports. Build on a FreeBSD host or VM matching the
target pfSense release.

### Synchronize package metadata before committing

After updating `Cargo.toml` or `Cargo.lock`, run from the repository root:

```sh
./pfsense/update-makefiles.py
git add pfsense/Makefile pfsense/Makefile.crates
```

The script requires Python 3.11 or newer (no third-party dependencies) and
works offline on Linux or FreeBSD. It regenerates `Makefile.crates` from every
registry and Git dependency pinned in `Cargo.lock` and synchronizes
`PORTVERSION` in `Makefile` with the app version in `Cargo.toml`. The existing
`GH_TAGNAME` automatically follows `PORTVERSION`. Update the Cargo lockfile
first when changing dependencies, and commit the two generated Makefiles
together with the Cargo changes.

Use `./pfsense/update-makefiles.py --check` to verify synchronization without
changing files. This is also run by the pfSense GitHub Actions workflow before
starting the FreeBSD build.

To run the updater automatically before every local commit, enable the
repository's version-controlled Git hook once per clone:

```sh
git config --local core.hooksPath .githooks
```

The hook regenerates and stages the two pfSense Makefiles. Stage your Cargo and
Makefile changes first; the hook refuses to run if any of these files differ
from the staging area, to avoid committing unrelated or partially staged edits.
If you already use a custom hooks directory, integrate the hook there instead
of overriding that configuration. To restore Git's default hooks directory,
run `git config --local --unset core.hooksPath`.

### Build the package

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
pkg add -f -M /path/to/pfSense-pkg-irminsul-*.pkg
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

### Run the build from Linux

From the repository root, run:

```sh
./pfsense/build-package-linux.sh
```

The script runs directly on Linux and uses QEMU to boot the same rolling
FreeBSD 16.0-CURRENT amd64 `BASIC-CLOUDINIT` UFS image used by the workflow. It
verifies the image against FreeBSD's SHA512 checksum, builds the package in the
FreeBSD VM, and copies the `.pkg` to `dist/`. The Linux host needs `curl`,
`python3`, `sha512sum`, `xz`, `xorriso`, OpenSSH, `tar`, and QEMU
(`qemu-img` and `qemu-system-x86_64`). KVM is used when available; otherwise
QEMU falls back to software emulation.

The verified compressed VM image is cached in
`.cache/pfsense-freebsd-vm/` and reused on later runs. If FreeBSD publishes a
new image checksum, the script downloads and verifies the replacement. Set
`FREEBSD_VM_CACHE_DIR` to change the cache location. Set `KEEP_BUILD_DIR=1` to
preserve temporary VM files and the serial log for debugging. You can adjust
the VM with `VM_MEMORY_MB`, `VM_CPUS`, `VM_DISK_SIZE`, and `SSH_PORT`.

The script does not need Docker, `act`, or an Ubuntu runner. The GitHub
workflow still uses its Ubuntu runner to orchestrate the same FreeBSD build;
when manually triggered from `main`, that workflow also publishes a release.

The GitHub Actions workflow named **pfSense package** targets pfSense 26.10 and
checks out the `devel` branch of Netgate's FreeBSD ports tree. Push and pull
request runs verify the package build. When manually triggered from `main`, it
also creates a uniquely tagged GitHub release and uploads the `.pkg` file as a
release asset. The
`plus-RELENG_26_11` branch name applies to pfSense source and does not exist in
the ports repository. The package advertises the `FreeBSD:16:amd64` ABI.

The builder image is the rolling FreeBSD 16.0-CURRENT `Latest` VM image, so its
base revision can advance independently of a pfSense update. Keep the target
firewall updated to pfSense 26.10 before installing a package built from a
newer snapshot.

After installation, open **Services > Irminsul**. The rc service is enabled by
default and starts packet capture on active interfaces for Genshin's UDP game
ports. Allow the game client's traffic to traverse the firewall while entering
the game so the inventory and character packets are observed.

## Automatic updates

The package installs `/usr/local/sbin/irminsul-update`. Run it as root to check
the latest published GitHub release. If its tag has not already been installed,
the script downloads the `.pkg` release asset, verifies its digest when GitHub
provides one, reinstalls the package, and restarts the service. The installed
release tag is kept in `/var/db/irminsul-updater/last-release-tag`. The updater
uses the public GitHub API and does not need a token for this public repository.

To enable this on a firewall with an older package, first install a package
built from a revision that includes the updater (or copy
`pfsense/files/usr/local/sbin/irminsul-update` to the firewall and make it
executable). Then add the cron job below.

To run it automatically, add a root cron job in pfSense, for example once per
hour:

```text
0 * * * * /usr/local/sbin/irminsul-update
```

The script is safe to run repeatedly; it exits without downloading anything
when the latest release is already installed. Its log is written to
`/var/log/irminsul-updater.log`.

Every build downloads the latest game data from the upstream Dimbreath GitLab
repository and embeds the validated raw JSON in the binary. The build host
requires network access, but the installed pfSense service does not need to
download game data at runtime. A failed download or incomplete database fails
the build rather than silently releasing a package with outdated metadata.
Rebuild and install the package after each game update, then log in to Genshin
again to regenerate the GOOD JSON export. Unknown character IDs are reported
in `/var/log/irminsul.log`.

This repository's automated build produces the pfSense package only.
