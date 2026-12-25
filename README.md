<p align="center">
  <img src="https://raw.githubusercontent.com/norvak-sys/.github/main/profile/assets/norvak-banner.png" alt="NORVAK" width="100%">
</p>

# NORVAK Core

[![Windows CI](https://github.com/norvak-sys/norvak-core/actions/workflows/windows-ci.yml/badge.svg?branch=main)](https://github.com/norvak-sys/norvak-core/actions/workflows/windows-ci.yml)

A Windows system monitor written in Rust. View CPU, memory and NVIDIA GPU readings in an egui dashboard. The monitoring engine can run independently of the desktop interface. The optional wallpaper integration consumes signed telemetry.

## Project status

NORVAK Core is a public source preview. The current package version is `0.2.0` in `Cargo.toml`. The application is Windows-only and under active development; internal APIs and configuration details may change before a stable release.

This repository publishes source code only. No prebuilt executables or releases are published here. A Windows CI workflow is defined in `.github/workflows/windows-ci.yml`; it runs on pushes and pull requests to `main` and on manual dispatch. GitHub-hosted Windows CI has completed successfully on `main`. The badge reflects the current workflow status; automated checks are not a substitute for live hardware validation.

## Standalone operation

Wallpaper Engine and other NORVAK projects are not required. The monitoring engine, the `ferrum-core` dashboard, and the `ferrum-headless` console monitor read local sensors directly.

```powershell
cargo run --release --bin ferrum-core
cargo run --release --bin ferrum-headless -- --seconds 10
```

Without a configured export directory, telemetry export remains off. No wallpaper installation path or drive letter is built into the binaries.

## Build on Windows

Use a Visual Studio Developer PowerShell with the MSVC C++ tools and Windows SDK installed. Install stable Rust for the MSVC target. The build script uses the SDK resource compiler (`rc.exe`) for the application icon.

```powershell
Get-Command cargo, rc.exe
cargo build --release --locked --bin ferrum-core
cargo test --locked
cargo run --release --bin ferrum-core
```

The Cargo package and executable retain their original names. The GUI is enabled by default. NVIDIA metrics depend on NVML and compatible drivers. An unavailable sensor should be treated as missing data. See [CONTRIBUTING.md](CONTRIBUTING.md) for format, check, Clippy, and test requirements.

## Wallpaper integration (optional)

NORVAK Core runs without Wallpaper Engine. The optional signed export needs an explicit target directory. No drive letter or installation path is built into the binary.

```powershell
ferrum-pair path <DIR>
ferrum-pair inspect
ferrum-pair bind <pin> <DIR>
ferrum-pair unbind <pin>
```

`bind` records the key fingerprint and the directory identity in `ferrum-rc2.settings` next to the executable. A different directory is refused for an existing pairing. Call `unbind` first and bind the new directory explicitly. Without a configured directory the dashboard and headless monitor run normally, and export stays off.

### Recovering from an interrupted export

After a crash or power loss, Ferrum Core may report that it cannot prove the origin of a leftover file (`data/.j04-c3d.tmp` or `ferrum-rc2.settings.new`). It never deletes such a file itself. Quit Core from the tray menu, move the named file into a folder outside the export directory (do not delete it), start Core again and switch the export back on in the settings.

## Development

- [Application entry point](src/main.rs)
- [Monitoring engine](src/engine.rs)
- [Telemetry export](src/j04/export.rs)
- [Headless entry point](src/bin/ferrum-headless.rs)
- [Contributing guide](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Changelog](CHANGELOG.md)

Use synthetic readings for tests. Keep signing keys, pairing files, machine paths and live telemetry out of public reports. Include your Windows version, GPU model, driver version and reproduction steps when reporting a sensor issue.

## Licensing

The [MIT License](LICENSE) covers original NORVAK code. Fonts, dependencies and external tools retain their own terms. See [third-party notices](THIRD_PARTY_NOTICES.md) before packaging binaries. The current third-party inventory is incomplete for binary redistribution; review all applicable license texts before distributing an executable.
