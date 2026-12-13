# install-media (mkosi prototype)

Builds the Kazeta installer ISO with [mkosi](https://github.com/systemd/mkosi)
instead of archiso.

The installer OS (Arch, ~140 MB) is a single UKI that boots entirely from RAM:
no squashfs, overlayfs, archiso hooks or bootloader config. The Kazeta system
image is kept outside the UKI, on the ISO9660 filesystem next to it. At boot,
`kazeta-installer.service` mounts the medium by label (`KAZETA_INSTALLER`) on
tty1 and runs the installer from it: the `kazeta-installer` app in gamescope,
with the look and controls of the Kazeta bios. When the app exits without
rebooting or powering off, a shell is left on tty1.

## Build

Requires mkosi (v26+), xorriso, mtools and dosfstools. Runs unprivileged on any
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
- `mkosi.build.chroot`: builds the installer app inside the image (`.chroot` makes mkosi run it there), and downloads the frzr scripts
- `mkosi.extra/`: copied verbatim into the image (the launcher and its service)

## Notes

- UEFI only, which matches frzr's existing requirement.
- On a first build, mkosi v26 may fail with
  `failed to resolve path '/var/cache/pacman/pkg'`. Fix it with
  `mkdir -p ~/.cache/mkosi/arch~rolling~x86-64/cache/pacman/pkg`.
- The frzr scripts come from the [frzr](https://github.com/ChimeraOS/frzr)
  release named by `FRZR_VERSION` in `mkosi.conf`. It must have
  `frzr-bootstrap` taking the disk and `--repair`/`--clean` on the command
  line, so nothing is asked with whiptail, which the image does not include.
  `pv` lets `frzr-deploy --install-progress` report progress.
