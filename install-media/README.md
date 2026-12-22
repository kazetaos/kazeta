# install-media (mkosi prototype)

Builds the Kazeta installer ISO with [mkosi](https://github.com/systemd/mkosi)
instead of archiso.

The medium holds three things:

- a small UKI, in the EFI partition: the kernel, and an initrd that only mounts the
  medium, by its label (`KAZETA_INSTALLER`), and the installer OS on it
- `installer.erofs`, the installer OS (Arch), as a compressed read-only EROFS image
- the Kazeta system image

The firmware loads the UKI into memory whole, and its USB driver can be slow, so the
UKI is kept small. Linux reads the installer OS from the medium as it is needed, with
changes to it kept in memory (`systemd.volatile=overlay`). The system image is only
read to install it.

`kazeta-installer.service` runs the installer on tty1: the `kazeta-installer` app in
gamescope, with the look and controls of the Kazeta bios. When the app exits without
rebooting or powering off, a shell is left on tty1.

The medium has to stay connected while the installer runs. Once Kazeta is installed,
disconnecting it is what reboots: the new installation is unmounted, and a small
process locked in memory waits for the medium to go, and has the kernel reboot (see
`reboot_when_unplugged` in `../installer/src/system.rs`). A CD has to be rebooted from the
menu instead.

## Build

Requires mkosi (v27.1+), xorriso, mtools and dosfstools. Runs unprivileged on any
distro, because mkosi builds its own tools tree (`ToolsTree=default`).

The installer app is built from `../installer` and `../ui` in this repository,
inside the image by `mkosi.build.chroot`. cargo fetches its crates, so the build needs
network access.

To try the installer app without installing anything, run
`task installer-dry-run` from the top of this repository (see
`cargo run --manifest-path installer/Cargo.toml -- --help` for the dry run
options).

```sh
task iso IMAGE=path/to/kazeta-*.img.tar.xz
# -> mkosi.output/kazeta-installer.iso  (hybrid: dd to USB, or burn/boot as CD)
```

## Layout

- `mkosi.conf`: package list, kernel modules and cmdline, all in one file
- `mkosi.initrd.conf`: what is left out of the initrd
- `mkosi.initrd.extra/`: the units that mount the medium and the installer OS
- `mkosi.repart/`: how the installer OS is packed
- `mkosi.build.chroot`: builds the installer app inside the image (`.chroot` makes mkosi run it there), and downloads the frzr scripts
- `mkosi.extra/`: copied verbatim into the image (the launcher and its service)

## Notes

- UEFI only, which matches frzr's existing requirement.
- On a first build, mkosi may fail with
  `failed to resolve path '/var/cache/pacman/pkg'`. Fix it with
  `mkdir -p ~/.cache/mkosi/arch~rolling~x86-64/cache/pacman/pkg`.
- The frzr scripts come from the [frzr](https://github.com/ChimeraOS/frzr)
  release named by `FRZR_VERSION` in `mkosi.conf`. It must have
  `frzr-bootstrap` taking the disk and `--repair`/`--clean` on the command
  line, so nothing is asked with whiptail, which the image does not include.
  `pv` lets `frzr-deploy --install-progress` report progress.
