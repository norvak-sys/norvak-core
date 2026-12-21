# Security Policy

## Reporting a vulnerability

Report suspected security vulnerabilities privately. Do not publish sensitive security findings in public GitHub issues, pull requests, or discussions.

**Preferred channel:** GitHub Private Vulnerability Reporting, when it is available for this repository.

1. Open the repository **Security** tab on GitHub.
2. Select **Report a vulnerability** to start a private advisory.
3. Direct link: [Report a vulnerability](https://github.com/norvak-sys/norvak-core/security/advisories/new)

If private vulnerability reporting is not shown in the Security tab, open a minimal public issue that asks the maintainers for a private reporting route. Do not include vulnerability details, reproduction steps, logs, keys, or personal data in that issue.

## What to include

A useful report contains:

- A short description of the vulnerability and its impact.
- The affected version or commit of NORVAK Core.
- The Windows version, build/edition where relevant, and component involved (dashboard, headless monitor, pairing/export, or build tooling).
- Minimal reproduction steps using synthetic data where possible.
- Relevant log lines or screenshots only after removing usernames, hostnames, full machine paths, keys, PINs, pairing files, and personal data.

## Scope

This policy covers original NORVAK Core source code in this repository, including the desktop dashboard, headless monitor, command-line tools, and optional telemetry pairing/export features.

Third-party dependencies and system components retain their own security policies. Report issues in those projects to their maintainers. If a third-party issue also affects NORVAK Core, report it privately here and include a link to the upstream report if one exists.

## Response expectations

This project is maintained on a best-effort basis. No response time, fix deadline, or disclosure timeline is guaranteed. Maintainers will review the report, ask for missing details if needed, and coordinate a fix and disclosure through the private advisory when appropriate.

## Please do not include

- Signing keys, private keys, PINs, pairing files, or `ferrum-rc2.settings`.
- Personal data, usernames, hostnames, or full private system exports.
- Live telemetry, production configuration, or complete diagnostic dumps.
- Secrets in public issues, pull requests, commit messages, or screenshots.

Use synthetic data or redacted excerpts whenever possible.
