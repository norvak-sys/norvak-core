<p align="center">
  <img src="https://raw.githubusercontent.com/norvak-sys/.github/main/profile/assets/norvak-banner.png" alt="NORVAK" width="100%">
</p>

# NORVAK Core

A Windows system monitor written in Rust. View CPU, memory and NVIDIA GPU readings in an egui dashboard. The monitoring engine can run independently of the desktop interface. The optional wallpaper integration consumes signed telemetry.

## Build on Windows

Use a Visual Studio Developer PowerShell with the MSVC C++ tools and Windows SDK installed. Install stable Rust for the MSVC target. The build script uses the SDK resource compiler for the application icon.

```powershell
Get-Command cargo, rc.exe
cargo build --release --bin ferrum-core
cargo test --lib
cargo run --release --bin ferrum-core
```

The Cargo package and executable retain their original names. The GUI is enabled by default. NVIDIA metrics depend on NVML and compatible drivers. An unavailable sensor should be treated as missing data.

## Development

- [Application entry point](src/main.rs)
- [Monitoring engine](src/engine.rs)
- [Telemetry export](src/j04/export.rs)
- [Headless entry point](src/bin/ferrum-headless.rs)

Use synthetic readings for tests. Keep signing keys, pairing files, machine paths and live telemetry out of public reports. Include your Windows version, GPU model, driver version and reproduction steps when reporting a sensor issue.

## Licensing

The [MIT License](LICENSE) covers original NORVAK code. Fonts, dependencies and external tools retain their own terms. See [third-party notices](THIRD_PARTY_NOTICES.md) before packaging binaries.
