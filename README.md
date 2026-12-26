# Irminsul for pfSense

This fork focuses on the pfSense package. The service captures Genshin Impact
traffic, identifies accounts by UID and nickname, and writes the latest GOOD
JSON export for each account.

## Install

Run the **pfSense package** workflow manually from the `main` branch. It builds
the package and publishes a GitHub release with the `.pkg` attached. Download
the package asset from the latest release, transfer it to the firewall, and
install it with:

```sh
pkg add -f -M /path/to/pfSense-pkg-irminsul-*.pkg
```

For package details, local build instructions, and pfSense setup, see
[pfsense/README.md](pfsense/README.md).

## Build

Before committing Cargo dependency or version changes, synchronize the pfSense
package metadata with `./pfsense/update-makefiles.py` (Python 3.11 or newer).

Build on a FreeBSD host or VM compatible with the target pfSense release:

```sh
sh pfsense/build-package.sh
```

Each build requires network access to download and validate the latest game
metadata. The installed service uses the embedded data without network access.

On Linux, use `./pfsense/build-package-linux.sh` to run the same build in a
FreeBSD QEMU VM without Docker or `act`. See
[pfsense/README.md](pfsense/README.md) for dependencies and options.

The GitHub Actions workflow builds the same package in a FreeBSD 16 VM. Push
and pull request runs check the build; a manual run from `main` also creates a
release and uploads the package asset.
