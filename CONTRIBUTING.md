# Contributing to cal5700

Issues and focused pull requests are welcome. Changes to instrument commands,
settling times, or calibration workflows must distinguish published manual
procedures, behavior measured on real hardware, and simulator assumptions.

## Development checks

Run the same checks as CI before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p cal5700-gui --locked -- --smoke
cargo build --release --locked
```

Do not commit build output, credentials, private network details, local paths,
or serial-numbered equipment records. Preserve third-party license notices when
dependencies change.

The transport write gate (`WriteGateMode`), high-voltage interlock (`> 100 V`),
mandatory pre-calibration backup, and standby-on-drop guards are part of the
instrument safety boundary. Changes touching those paths must keep unit tests
covering both accepted and refused commands.

All contributions are accepted under the repository's [MIT License](LICENSE).

## Commit identity and privacy

Do not add tooling or assistant attribution (`Co-Authored-By` trailers or
generator tags) to commits. Contributors who do not want a personal email
address recorded permanently in public history should enable GitHub email
privacy and configure their GitHub no-reply address before committing.
