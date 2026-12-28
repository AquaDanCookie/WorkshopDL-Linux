# Changelog

## [2.1.0] (2026-12-28)

### Added

- Windows build for 64-bit Windows 10 (version 1809 or newer) and Windows 11. It
  has the same features as the Linux build, downloads Valve's Windows SteamCMD on
  first use, and needs no other programs.
- The release archives include the finish sound. Before, only a source checkout
  had it.

### Changed

- Release archives now unpack into one folder with a `Project` folder inside.
  New installations keep their settings, SteamCMD, and downloads there.
- Data from an earlier Linux release is not moved. To keep using it, copy the new
  program over the old one, in the folder where `config` and `downloads` are.
- When the program sits in a folder you cannot write to, it keeps its data in
  `~/.local/share/workshopdl-linux` on Linux and `%LOCALAPPDATA%\WorkshopDL` on
  Windows.
- The Linux release is built on Ubuntu 22.04, so it starts on older distributions
  than 2.0.2 did.

## [2.0.2] (2026-12-04)

### Added

- **Add to Batch** button on the Item tab, and an input field of its own on the
  Batch tab.
- The activity log can be copied to the clipboard.
- GGNetwork downloads show a percentage when the server reports the file size.
- The output folder accepts `~` for the home folder.
- Escape closes the open dialog.

### Changed

- Reworked colors, spacing, progress bars, and status messages.
- Only Workshop links are picked up from the clipboard. A plain number no longer
  fills in the item field.
- GGNetwork mirrors are tested at the same time and once per queue.
- `Project/run.sh` rebuilds the program when the source is newer.

### Fixed

- Downloading an item again now replaces the old files. Before, the old copy was
  kept.
- Stop works while an item is still being looked up.
- When a GGNetwork mirror fails during a download, the next one is tried.
- Queued items no longer stay on "queued" when a batch cannot start.

## [2.0.1] (2026-11-09)

### Changed

- New app icon.
- The program is called WorkshopDL in its window and in the app menu, without
  "for Linux".

## [2.0.0] (2026-11-04)

First release on GitHub.

### Added

- Download single Workshop items, or a queue with import, export, reordering, and
  cancelling.
- Collection links are expanded into the queue.
- Downloads through SteamCMD, with an account or anonymously, or through
  GGNetwork.
- Item previews, including animated GIFs, and Workshop descriptions.
