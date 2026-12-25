# Changelog

All notable changes to NORVAK Core are recorded in this file. The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). This project does not yet publish dated releases or version tags; unreleased changes are grouped below.

## [Unreleased]

### Export hardening

- An interrupted telemetry export can be recovered on the next start instead of staying locked out. A leftover writer lock is removed only when a signed ownership record proves that it belongs to this installation.
- A leftover temporary file or settings file is never removed, published, renamed or signed again automatically. Export stays off until the file is moved out of the export directory by hand (see the README).
- Added recovery tests in `tests/j04_c3d_recovery.rs`.

### Added

- Security policy with private vulnerability reporting guidance (`SECURITY.md`).
- Contribution guide with local Windows build requirements, checks, pull request process, and synthetic test data rules (`CONTRIBUTING.md`).
- Windows CI workflow for pushes and pull requests to `main`, with manual `workflow_dispatch` support. It runs formatting, check, tests, Clippy, and a release build without uploading artifacts. GitHub-hosted CI execution on `main` has completed successfully.
- GitHub issue forms for bug reports and feature requests, a private vulnerability reporting contact link, and a pull request template.
- `.gitattributes` rules that preserve exact line endings for selected test fixtures.
- Approved synthetic fixture `tests/fixtures/j04-c3a.jsonl` for C3-A projection tests.

### Changed

- README now documents standalone operation, project status, source-only distribution, the MIT license for original code, and links to contribution and security guidance.
- README wallpaper pairing commands now use the correct pairing PIN argument (`bind <pin> <DIR>` and `unbind <pin>`).
- Rust source formatting updated with `cargo fmt` where required by the portability change.

### Fixed

- Removed the compiled-in wallpaper target directory. The target directory is now supplied explicitly and covered by the signed pairing configuration.
- Test leases use isolated test mutexes while the production mutex name remains unchanged.
