# Contributing to Pandora

Issues and focused pull requests are welcome. Changes to instrument commands,
settling times, or calibration workflows must distinguish published manual
procedures, behavior measured on real hardware, and simulator assumptions.

## Development checks

Run the same checks as CI before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p pandora-gui --bin Pandora-57xx --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-Datron --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-3458A --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-PPA --locked -- --smoke
cargo build --release --locked -p pandora-gui --bins
```

Do not commit build output, runtime logs or data dumps, credentials, private
network details (use RFC 5737 `192.0.2.0/24` documentation addresses for
examples), local paths, real equipment serial numbers, or private issue
tracking system names or hostnames (refer only to a generic "issue tracking
system"). Preserve third-party license notices when dependencies change.

The transport write gate (`WriteGateMode`), high-voltage interlock (`> 100 V`),
mandatory pre-calibration backup, and standby-on-drop guards are part of the
instrument safety boundary. Changes touching those paths must keep unit tests
covering both accepted and refused commands.

All contributions are accepted under the repository's [MIT License](LICENSE).

## Release checklist

Every tagged public release (`vX.Y.Z`) must include:

- A matching `[workspace.package] version = "X.Y.Z"` in `Cargo.toml` (and updated `Cargo.lock`).
- A matching `## [X.Y.Z]` entry in [`CHANGELOG.md`](CHANGELOG.md) summarizing all user-visible additions, changes, and fixes.
- Complete, human-readable release notes on the GitHub Release page (automated from `CHANGELOG.md` by `.github/workflows/publish-release.yml`, never bare download boilerplate alone).
- Verified Linux LTS binary compatibility across all four Linux release targets (`linux-amd64`, `linux-arm64`, `linux-i386`, `linux-armhf`) pinned to `glibc 2.28+` via `cargo-zigbuild` (enforced by `glibc_max: "2.28"`, strict base-library `DT_NEEDED` checks, and `ubuntu:20.04` / `ubuntu:22.04` / `ubuntu:24.04` / `debian:12` Docker container smoke tests covering Ubuntu 20.04–26.04, Debian 10–13, Raspberry Pi OS Bullseye/Bookworm/Trixie, and RHEL/Rocky/Alma 8–10).

## Commit identity and privacy

Do not add tooling or assistant attribution (`Co-Authored-By` trailers or
generator tags) to commits. Contributors who do not want a personal email
address recorded permanently in public history should enable GitHub email
privacy and configure their GitHub no-reply address before committing.
