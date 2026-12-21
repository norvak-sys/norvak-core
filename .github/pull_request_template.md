## Summary

Describe what this pull request changes and why.

## Related issue

Link the related issue, or write "None".

## Type of change

- [ ] Bug fix
- [ ] New feature
- [ ] Documentation update
- [ ] Build, CI, or release hygiene
- [ ] Refactoring or formatting only

## Testing

List the commands you ran and their results.

- [ ] `cargo fmt --check`
- [ ] `cargo check --locked`
- [ ] `cargo test --locked`
- [ ] `cargo clippy --locked --all-targets`
- [ ] `cargo build --release --locked`

## Checklist

- [ ] The change is focused and does not include unrelated edits.
- [ ] Documentation and `CHANGELOG.md` are updated for user-visible changes.
- [ ] New or changed tests use synthetic data only.
- [ ] No signing keys, private keys, PINs, pairing files, `ferrum-rc2.settings`, live telemetry, full private system exports, or personal data are included.
- [ ] Fixture line endings are preserved where `.gitattributes` marks files with `-text`.
- [ ] No prebuilt executables, release archives, or deployment changes are included.
- [ ] No new Clippy warnings were added.

## Additional notes

Add Windows version, hardware, driver details, or compatibility notes when relevant. Report suspected security vulnerabilities privately through `SECURITY.md`, not in this pull request.
