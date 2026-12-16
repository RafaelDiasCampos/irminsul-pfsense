# Irminsul for pfSense

This fork focuses on the pfSense package. The service captures Genshin Impact
traffic, identifies accounts by UID and nickname, and writes the latest GOOD
JSON export for each account.

## Install

Download the `pfSense-package-freebsd-16` artifact from a successful **pfSense
package** workflow run, transfer it to the firewall, and install it with:

```sh
pkg add /path/to/pfSense-pkg-irminsul-*.pkg
```

For package details, local build instructions, and pfSense setup, see
[pfsense/README.md](pfsense/README.md).

## Build

Build on a FreeBSD host or VM compatible with the target pfSense release:

```sh
sh pfsense/build-package.sh
```

The GitHub Actions workflow builds the same package in a FreeBSD 16 VM and
uploads it as a workflow artifact. It runs on pushes and pull requests that
change package or service files, and can also be started manually.
