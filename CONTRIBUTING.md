# Contributing

Bug reports, ideas and pull requests are welcome. For a larger change, please open an issue first so we can agree on it.

## Building

You need Windows 11, [Rust](https://rustup.rs) and the Visual Studio C++ build tools. Use PowerShell: in Git Bash the
build finds the wrong `link.exe`.

```powershell
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

Only one copy of Telehand can run at a time. Set `TELEHAND_DIR` to an empty folder to try a build without touching your
own settings.

## Tests that need more than a build

These are skipped by `cargo test`.

| Command | What it does |
| --- | --- |
| `cargo test live -- --ignored` | Tries the real input hooks with made-up input |
| `cargo test pictures -- --ignored` | Saves every page as a picture in the folder named by `TELEHAND_PICTURES` |
| `cargo test reply_times -- --ignored --nocapture` | Times the replies of paired Bluetooth devices |
| `cargo test keyboard_link -- --ignored --nocapture` | Tries a fast link for a Bluetooth keyboard |

## Please keep in mind

- **Input must never get stuck.** A key the PC saw go down must also come up there, and the same on the device. The rules
  are at the top of `Machine` in `src/capture.rs`, with tests below it.
- **Don't change `REPORT_MAP`** in `src/hid.rs` without a good reason. People may have to pair their devices again.
- **Don't flood the Bluetooth adapter.** Windows accepts reports much faster than it can send them, and the adapter can
  stop responding.
- **Never log what someone types or copies.**
- Update the pictures in `docs` if the window changes, and add a line to `CHANGELOG.md`.

By contributing you agree that your work is released under the [MIT License](LICENSE), and to follow the
[code of conduct](CODE_OF_CONDUCT.md).
