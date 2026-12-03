# Code Signing Policy

## Current status

`cal5700` release binaries are currently unsigned. Windows may show an Unknown
Publisher or Microsoft Defender SmartScreen warning on first run.

Verify downloads against the SHA-256 checksum published alongside each release
asset:

```powershell
Get-FileHash cal5700-windows-amd64.exe -Algorithm SHA256
```

```sh
sha256sum -c cal5700-windows-amd64.exe.sha256
```

If you prefer not to run an unsigned binary, build from source with the same
locked command CI runs:

```sh
cargo build --release --locked -p cal5700-gui
```

## Project roles

- Committers and reviewers: [@Cyclotronic](https://github.com/Cyclotronic)
- Release and signing approver: [@Cyclotronic](https://github.com/Cyclotronic)

Changes from contributors require maintainer review.

## Release provenance

Official binaries are built from tagged source by GitHub Actions workflows and
are never uploaded from a developer machine:

1. `.github/workflows/ci.yml` runs formatting, `clippy -D warnings`, unit tests,
   headless UI smoke verification, and a locked release build on Linux and
   Windows with read-only permissions.
2. `.github/workflows/publish-release.yml` runs only on `v*` version tags,
   checks that the tag matches `Cargo.toml`, rebuilds and re-tests from the
   tagged commit, generates `.sha256` checksums, and publishes the release. Only
   the final `publish` job holds `contents: write`.

## Future signing

If `cal5700` is accepted into an open-source code-signing program such as the
SignPath Foundation, this policy will be updated to name the verified publisher.
Until this document states otherwise, treat any purportedly signed `cal5700`
binary as not originating from this project.

## Reporting

Report a suspected tampered or malicious artifact through the private channel in
[SECURITY.md](SECURITY.md), not as a public issue.
