# Contributing to NORVAK Core

Thank you for your interest in NORVAK Core. This guide covers local builds, checks, pull requests, and test data rules.

## Local build requirements

NORVAK Core is a Windows application.

- Windows 10 or Windows 11 x64.
- Visual Studio Build Tools with the MSVC C++ tools and a Windows SDK installed. The build script uses `rc.exe` from the Windows SDK to compile the application icon.
- Stable Rust for the MSVC target (`x86_64-pc-windows-msvc`), installed with `rustup`. For example:

```powershell
rustup default stable-x86_64-pc-windows-msvc
```

Use a Visual Studio Developer PowerShell or another shell where `cargo` and `rc.exe` are on `PATH`. Release validation for the publication candidate used Rust 1.100.1, but the project tracks the stable MSVC toolchain.

The default Cargo feature is `gui`. The monitoring engine and the `ferrum-headless` console binary do not require Wallpaper Engine or another companion application.

## Local checks

Run these commands before opening a pull request. The CI workflow uses the same Cargo commands on `windows-latest`.

```powershell
cargo fmt --check
cargo check --locked
cargo test --locked
cargo clippy --locked --all-targets
cargo build --release --locked
```

Add `--offline` to Cargo commands when working from an existing local Cargo cache. The test suite uses synthetic fixtures and simulated adapters. No live NVIDIA hardware, Wallpaper Engine installation, or running production service is required by the automated tests. Report any environment-specific failure in the pull request.

## Pull request process

1. Open an issue for a bug report or feature proposal when practical. Use the issue forms in `.github/ISSUE_TEMPLATE/`.
2. Fork the repository or create a focused branch. Keep each pull request limited to one change.
3. Update `CHANGELOG.md` under `[Unreleased]` for user-visible changes.
4. Run the local checks above and fix failures caused by your change.
5. Open a pull request and complete the pull request template. Describe the change, tests run, and any Windows hardware or driver dependency.
6. Respond to review comments. Maintainers decide whether and when to merge.

Do not attach prebuilt executables, release archives, signing keys, or private reports to a pull request. This repository does not publish executables or create releases automatically.

No Contributor License Agreement (CLA) and no Developer Certificate of Origin (DCO) sign-off is required for contributions at this time. The maintainers will announce any change to this rule before it applies.

## Synthetic test data and privacy

Use synthetic readings and approved fixtures in tests, issues, and pull requests.

- Do not commit production keys, personal keys, signing keys, PINs, pairing files, or `ferrum-rc2.settings`.
- Do not include live telemetry, full private system exports, usernames, hostnames, or machine-specific paths in code, logs, fixtures, or reports.
- Generate throwaway keys only inside temporary test directories. Never reuse a production key for testing.
- Keep existing fixture bytes unchanged. `.gitattributes` marks specific fixtures with `-text` so Git preserves their line endings, including the CRLF line in `tests/fixtures/j04-c3a.jsonl`. Do not normalize or reformat those files.
- For sensor bugs, include only the Windows version, CPU/GPU model, driver version, and minimal reproduction steps. Redact logs before posting.

Report suspected vulnerabilities through the private process in [SECURITY.md](SECURITY.md), not in a public issue.

## Licensing

Original NORVAK Core code is licensed under the [MIT License](LICENSE). Contributions are accepted under the same license unless stated otherwise. Third-party dependencies and bundled assets retain their own terms. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) before redistributing binaries.
