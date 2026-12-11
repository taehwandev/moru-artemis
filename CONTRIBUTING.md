# Contributing to moru-artemis

Thank you for your interest in contributing to **moru-artemis**!

## Submitting Pull Requests

1. Create a feature or fix branch (`git checkout -b feat/my-feature`).
2. Verify your changes with:
   ```sh
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
3. Keep device operations tied to an explicit `device_serial` and never commit device data, credentials, or local machine paths.
4. Open a Pull Request with a concise summary of your change.

> The legacy Python fork of `google/artemis` is preserved on the `python` branch (`python-archive` tag).

## Regenerating Rust dependency licenses

When the resolved dependencies or release targets change, regenerate the bundled
license file from the repository root. CI regenerates it and compares the result
with the committed file.

```sh
cargo install --locked --features cli cargo-about --version 0.9.3
mkdir -p target
cargo about generate --locked --fail about.hbs --output-file target/crate-licenses.html &&
  tr -d '\r' < target/crate-licenses.html > THIRD-PARTY-LICENSES.html
```

The normalization keeps the generated HTML in LF even when a crate ships its
license text with CRLF. Keep the targets in `about.toml` aligned with the release
workflow matrix.
