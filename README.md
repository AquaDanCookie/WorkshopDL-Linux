<p align="center">
  <img src="assets/workshopdl-linux-128.png?v=2" width="112" alt="WorkshopDL icon">
</p>

<h1 align="center">WorkshopDL</h1>

<p align="center">
  A native Steam Workshop downloader, written entirely in Rust with
  <a href="https://github.com/emilk/eframe">eframe</a> and
  <a href="https://github.com/emilk/egui">egui</a>. No Python, Electron, or
  embedded browser is required.
</p>

<p align="center">
  <img alt="Rust 1.88+" src="https://emblem.xdan.cc/badge.svg?label=rust&amp;message=1.88%2B&amp;look=connected&amp;labelColor=%233D3D3D&amp;color=%23A4D007&amp;icon=rust">
  <img alt="Platform: Linux and Windows" src="https://emblem.xdan.cc/badge.svg?label=platform&amp;message=Linux%20%7C%20Windows&amp;look=connected&amp;labelColor=%233D3D3D&amp;color=%23A4D007&amp;icon=linux">
  <img alt="License: MIT" src="https://emblem.xdan.cc/badge.svg?label=license&amp;message=MIT&amp;look=connected&amp;labelColor=%233D3D3D&amp;color=%23A4D007&amp;icon=material-symbols:license">
</p>

<p align="center">
  <img src="docs/screenshot.png?v=4" alt="WorkshopDL main window">
</p>

---

## Features

- Download a single Workshop item, or queue a batch.
- Paste a collection URL to expand its items into the batch queue.
- Accepts Workshop URLs or bare published-file IDs. Multiple IDs are sent to
  the Batch tab automatically.
- Detects Workshop links from the clipboard and fills in the item field.
- Shows item previews, including animated GIFs, and Workshop descriptions.
- Downloads through SteamCMD or GGNetwork.
- Steam sign-in with Steam Guard prompts, or account-free anonymous mode.
- Queue import/export, reordering, cancellation, and finished-row cleanup.
- Native folder picker, persistent settings, auto-open output folder, and an
  optional finish sound.
- Steam Workshop dark theme, remembered window size, and a desktop/taskbar icon.
- Runs on Linux and Windows.

## Download

Get the archive for your system from the
[latest release](https://github.com/AquaDanCookie/WorkshopDL-Linux/releases/latest).
Keep the `Project` folder next to the program. Settings, SteamCMD, and downloads
are stored in it.

### Linux

```bash
tar -xzf WorkshopDL-Linux-v*-x86_64-linux.tar.gz
cd WorkshopDL-Linux-v*-x86_64-linux
./workshopdl-linux
```

The first start adds WorkshopDL to your app menu. The program needs GTK 3, which
most desktops already have.

### Windows

1. Download the file ending in `-x86_64-windows.zip`.
2. Right-click it, choose **Extract All**, and open the new folder. Do not start
   the program from inside the zip.
3. Double-click `workshopdl.exe`.

The exe is not signed, so Windows SmartScreen may show a warning. Choose
**More info**, then **Run anyway** if you downloaded it from this page.

## Requirements

To run a release on Linux:

- Desktop with Wayland or X11, OpenGL drivers, and GTK 3.
- `tar` for the first-time SteamCMD installation.
- `curl`, used first for Steam Community page requests.
- `xdg-open` for the "Open" and "Steam Workshop" buttons.

Optional: install `ffplay`, `mpv`, `paplay`, `pw-play`, or `aplay` to play the
finish sound. Without one of these, the app falls back to a terminal bell.

To run a release on Windows:

- 64-bit Windows 10 (version 1809 or newer) or Windows 11. Nothing else has to be
  installed.

To build from source, on both systems:

- Rust 1.88 or newer with Cargo. Install it from [rustup.rs](https://rustup.rs/)
  if necessary.
- On Linux, GTK 3 development headers and `pkg-config` for the native folder
  picker, plus the usual X11/Wayland development packages on minimal systems.
- On Windows, the Visual Studio C++ build tools, which the Rust installer offers.

### Build dependencies

```bash
# Arch / CachyOS
sudo pacman -S --needed base-devel pkgconf gtk3 curl tar

# Debian / Ubuntu
sudo apt install build-essential pkg-config libgtk-3-dev curl tar
```

On a minimal installation, also install your distribution's X11/Wayland and
OpenGL development packages.

## Build and run

On Linux:

```bash
git clone https://github.com/AquaDanCookie/WorkshopDL-Linux.git
cd WorkshopDL-Linux
cargo build --release
./Project/run.sh
```

`Project/run.sh` sets `WORKSHOPDL_PROJECT_DIR` and launches
`target/release/workshopdl-linux`. Set `WORKSHOPDL_REBUILD=1` to rebuild before
launching. Running the binary directly from the repository root also works:

```bash
./target/release/workshopdl-linux
```

On Windows, in PowerShell:

```powershell
git clone https://github.com/AquaDanCookie/WorkshopDL-Linux.git
cd WorkshopDL-Linux
cargo build --release
.\target\release\workshopdl-linux.exe
```

The Windows release contains the same file under the name `workshopdl.exe`.

On the first SteamCMD download, the app fetches Valve's SteamCMD into
`Project/steamcmd/` automatically.

## Usage

1. Paste a Workshop item URL or published-file ID into **Item**.
2. Choose **SteamCMD** or **GGNetwork** and an account mode.
3. Press **Download Item**. The app resolves the app id, title, description,
   and preview, then starts the download.
4. For a queue, paste several URLs/IDs or open a collection URL. The items are
   added to the **Batch Download** tab, where they can be reordered, imported,
   exported, or cancelled before pressing **Start Download**.
5. Change the account, provider, and output folder under **Account & Settings**.

Downloaded items are written to:

```text
Project/downloads/<appid>/<fileid>/
```

## Providers

| Provider | Steam login | Notes |
| --- | --- | --- |
| **SteamCMD** | Required for most paid games; anonymous mode works for some public items | Valve's official client. The most reliable option when the account owns the game. |
| **GGNetwork** | Not required | Third-party fallback. Availability and speed depend on the GGNetwork service and its mirrors. |

Anonymous mode only downloads items that are publicly accessible. If SteamCMD
reports **Access Denied** or a download failure, use an account that owns the
game or try GGNetwork.

Steam passwords are passed directly to SteamCMD and are not written to the
settings file or the activity log. On Linux the password is part of SteamCMD's
command line, which other programs on the computer can read while SteamCMD is
running. On Windows it is typed into SteamCMD's own password prompt instead.
SteamCMD keeps its own login token in its folder. The saved settings contain only the username, anonymous mode,
provider, output folder, auto-open preference, and window size.

## Configuration and data

| Path | Purpose |
| --- | --- |
| `Project/config/settings.json` | Account name, anonymous mode, provider, output folder, auto-open, window size |
| `Project/downloads/` | Downloaded items, grouped by app id and file id |
| `Project/steamcmd/` | SteamCMD installation and staging area |
| `Project/sounds/finish.mp3` | Optional download-finished sound |
| `assets/games.json` | Bundled game database used for app-id detection |

The release archives contain only `Project/sounds/finish.mp3`. The game database
is built into the program.

If the program is in a folder you cannot write to, such as `C:\Program Files`, the
data goes to `~/.local/share/workshopdl-linux` on Linux or
`%LOCALAPPDATA%\WorkshopDL` on Windows. Set `WORKSHOPDL_PROJECT_DIR` to an existing
`Project` folder to use that one.

SteamCMD for Windows does not run from a path with non-English characters. If the
data folder has such a path, only SteamCMD is installed elsewhere: in
`%LOCALAPPDATA%\WorkshopDL`, or in a folder private to your account under
`C:\ProgramData` when your user name has such characters too.

`Project/config/`, `Project/downloads/`, and `Project/steamcmd/` are ignored by
Git. They are created on demand.

## Project layout

```text
src/
  main.rs          eframe entry point
  app.rs           UI, state, queue, and download coordination
  steamcmd.rs      SteamCMD process, login, and download engine
  ggntw.rs         GGNetwork provider
  workshop_api.rs  Steam API calls, page parsing, and descriptions
  games.rs         Bundled game database
  settings.rs      Settings persistence
  desktop.rs       Desktop entry and icon integration
  jobs.rs          Shared job and result types
  util.rs          Paths, processes, formatting, and sound playback
  windows.rs       Windows console, sound, and folder calls
  console_screen.rs
                   Turns Windows console output into lines
assets/             Icons and game database
docs/               README screenshot
Project/            Runtime data, launcher, and finish sound
```

## Tests

```bash
cargo fmt --check
cargo test
```

The normal suite covers description parsing, SteamCMD prompt/login handling, the
data folder lookup, and archive extraction. It runs on Linux and Windows for every
push.
Live network tests are ignored by default because they contact Steam and may
download items:

```bash
cargo test --release live_descriptions -- --ignored --nocapture
cargo test --release resolves_live_item_with_description -- --ignored --nocapture
cargo test --release downloads_public_item -- --ignored --nocapture
cargo test --release live_login_falls_back -- --ignored --nocapture
cargo test --release live_wrong_password_is_reported -- --ignored --nocapture
```

The SteamCMD tests use `Project/steamcmd` and skip themselves when it is empty. Set
`WORKSHOPDL_TEST_DIR` to a folder to have SteamCMD installed there first.

## Troubleshooting

- **SteamCMD download fails:** check the network connection, make sure `tar` is
  installed (Linux), and confirm the app can write to `Project/steamcmd/`.
- **Access Denied or item download failure:** the account may not own the game,
  or the item may not allow anonymous access. Sign in with an owning account or
  use GGNetwork.
- **GGNetwork fails:** the third-party service may be unavailable. Switch back
  to SteamCMD.
- **Folder picker does not open (Linux):** install the GTK 3 runtime/development
  packages for your distribution.
- **No finish sound (Linux):** install one of the optional audio players listed
  above.
- **Description is empty:** some Workshop items genuinely have no description.

## License

MIT. See the package metadata in [Cargo.toml](Cargo.toml).

Steam and Steam Workshop are trademarks of Valve Corporation. This project is
not affiliated with Valve.
