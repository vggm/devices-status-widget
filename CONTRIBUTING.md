# Contributing

Thanks for helping! Bug reports, device requests and pull requests are all welcome.

## Reporting a problem

Open an [issue](https://github.com/vggm/devices-status-widget/issues/new/choose) with:

- your Windows version (*Settings → System → About*) and the widget version (see the release you
  downloaded),
- what you expected and what happened,
- the relevant lines of `%LOCALAPPDATA%\DevicesStatusWidget\widget.log`.

## Requesting a device

Use the *Device support* issue template. The most useful details are the device's name, how it
connects (Bluetooth, USB receiver, cable) and its hardware ids: *Device Manager →* the device
*→ Properties → Details → Hardware Ids* (looks like `HID\VID_046D&PID_C548`). If another tool
(the vendor's app, [HeadsetControl](https://github.com/Sapd/HeadsetControl),
[Solaar](https://github.com/pwr-Solaar/Solaar)) already reads its battery, say so.

## Development setup

Everything builds inside a Docker image (Rust on Linux, cross-compiling to Windows), so Docker
Desktop is the only requirement on Windows:

```powershell
.\scripts\dev.ps1 image      # once
.\scripts\dev.ps1 test       # platform-independent tests (Linux)
.\scripts\dev.ps1 checkwin   # clippy for the Windows target
.\scripts\dev.ps1 wintest    # Windows tests on this PC (some read real hardware, read-only)
.\scripts\dev.ps1 build      # dist\devices-status-widget.exe
```

A native toolchain works too: `cargo test --workspace`, `cargo clippy --workspace --all-targets`,
`cargo build --release -p devices-status-widget`.

Run development builds with `--portable` (`devices-status-widget.exe --portable`): the widget runs
from where it is, without installing.

Read [docs/architecture.md](docs/architecture.md) first: it explains the crates and the threads.

## Ground rules

- **Read-only device access.** Only getters are ever sent to a device (battery, name, feature
  lookup). Nothing that changes a setting, pairing, lighting or DPI is accepted.
- **Stable reading ids.** A reading's `id` is stored in users' `config.json`; never change the id an
  existing device gets.
- **Portable logic, isolated Windows code.** Protocol parsing, layout and state are plain Rust with
  tests that run on Linux; Windows API calls sit behind `#[cfg(windows)]`, which also keeps a
  future [Linux version](docs/linux.md) possible.
- **English** for code, comments, docs and commit messages. User-visible texts go through
  `dsw_core::i18n` (English and Spanish).
- Add or update tests with every change, and keep `test` and `checkwin` clean (no clippy warnings).

## Adding a device

1. Write the protocol as a crate (or module) that talks through the `dsw_core::hid::HidApi` trait,
   like `dsw-hyperx` and `dsw-logitech`, so it can be tested with a fake device.
2. Return `dsw_core::Reading`s with a stable, lowercase `id`.
3. Hook the reader into `crates/app` (see how the slow and HyperX readers are started).
4. Add the device to the table in the README and an entry to the CHANGELOG.

## Branches and releases

- Work on a `feature/*` or `fix/*` branch off `develop`, and open the pull request against
  `develop`.
- `main` only receives releases: a `release/vX.Y.Z` branch dates the CHANGELOG and bumps the
  version, is merged into `main` and tagged `vX.Y.Z`. The tag builds the executable and publishes
  the GitHub release with the CHANGELOG section as notes.

By contributing you agree that your work is licensed under the project's
[GPL-3.0 license](LICENSE).
