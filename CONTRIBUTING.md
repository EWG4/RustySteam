# Contributing

Bug reports, ideas and pull requests are welcome. For larger changes, please open an issue first.

## Not accepted

- Circumventing DRM or anti-cheat software, or emulating Steamworks
- Sharing, importing or exporting depot keys, or access to content without a license
- Valve's binaries, SDK files, headers, icons or artwork
- Handling payment details, or a browser that ships with the application

## Setting up

Install [Rust](https://rustup.rs). The README lists the packages that Linux needs. Then:

```sh
cargo run -- --demo                  # interface with sample data, no account needed
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same checks. Tests that touch the real credential store are ignored by default:

```sh
cargo test -p rustysteam-auth -- --ignored
```

These talk to Steam without an account:

```sh
cargo run -p rustysteam-proto --example anonymous -- 1007
cargo run -p rustysteam-store --example browse -- "half-life"
cargo run --release -p rustysteam-cdn --example anonymous_download -- target/download 1007
```

## Rules for code

- No `unsafe`, `unwrap`, `expect` or `panic!` outside tests. The lints enforce this.
- The interface never blocks. Network, files, hashing and decompression belong in the engine.
- Secrets use `SecretString` or `Zeroizing`, and types that hold them do not print them. Add a test when
  you add such a type.
- Everything that deletes files goes through `game_folder` in `rustysteam-library`.
- Of the official client's files, only the `appmanifest` files of games that RustySteam has installed are
  written, by `ManagedLibrary::register` and only while the client is closed. Everything else is read.
- Behaviour that can go wrong gets a test. Tests must not need an account.

## Personal data

Never commit tokens, Steam IDs, account names, chat messages, logs or caches of a real account. Take
screenshots with `--demo`.

## Translations

Version 0.1 is in English only. Texts live next to the views that show them, in
`crates/rustysteam-ui/src/views`. If you would like to work on translations, please open an issue so that
the approach can be agreed on first. egui does not lay out right-to-left text yet.
