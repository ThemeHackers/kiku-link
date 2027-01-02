# Contributing to KikuLink

Thank you for your interest in contributing to KikuLink!

> **Community-modified fork:** KikuLink is a community-modified fork of BlueCaster by
> Seiya Funaoka ([original project](https://github.com/SeiyaFunaokaJP/BlueCaster)).
> This build is maintained at [ThemeHackers/kiku-link](https://github.com/ThemeHackers/kiku-link).

## Bug Reports & Feature Requests

Feel free to [open an issue](https://github.com/ThemeHackers/kiku-link/issues/new/choose) — you'll find a few simple forms there:

- **Bug report**: Something isn't working right.
- **Device compatibility report**: How KikuLink works with your adapter and headphones. "It just works" reports are welcome too!
- **Feature request**: Ideas big or small.

You don't need to fill in every field. Rough reports are fine, and I'll ask if I need more details.

For connection problems, **Copy Diagnostics** on the **Diagnostics** screen puts the version, adapter, connection flow and recent log on the clipboard, ready to paste into the report.

## Building from Source

For detailed setup instructions, see the [documentation](https://github.com/ThemeHackers/kiku-link/tree/main/docs).

### Quick Start

**Requirements:**

- Windows 10/11 (x64 or ARM64)
- Rust via rustup (the first build installs the version set in `rust-toolchain.toml`)
- Visual Studio 2022 or later with C++ desktop workload (for the C libraries)
- Git
- PowerShell 7 (for `build.ps1`) and Python 3.11 or later (for `tools/check_lang.py`)

**Build:**

```bash
git clone --recursive https://github.com/ThemeHackers/kiku-link.git
cd KikuLink
cargo build --release -p kikulink-core-exe -p kikulink-driver -p kikulink-ui
```

**Before a pull request:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` (the window's tests included); `pwsh ./build.ps1 -Test` builds and runs them all (with `cargo fmt --check`), plus `tools/check_identity.ps1` and the checks `check_lang.py`, `check_lproj.py` and `check_docs.py` in `tools/`. There is no hosted CI: run these checks locally before every pull request.

`tools/check_identity.ps1` fails if an upstream merge brought BlueCaster names back into the installer, settings folder, service or window identifier.

## Pull Requests

Development happens on `dev-main`. The protected `main` branch is reserved for releases.

1. Fork the repository
2. Create a feature branch from `dev-main`:
   ```bash
   git remote add upstream https://github.com/ThemeHackers/kiku-link.git
   git fetch upstream
   git checkout -b feature/my-feature upstream/dev-main
   ```
3. Commit your changes (`git commit -m "Add my feature"`)
4. Push to the branch (`git push origin feature/my-feature`)
5. Open a [Pull Request](https://github.com/ThemeHackers/kiku-link/pulls) against `dev-main`

Before a larger change, read the [design principles](docs/design-principles.md): where new
code goes, what a crate may depend on, and what the audio path may do.

## Upstream merges

`upstream-main` keeps the original BlueCaster names. Merge it into `dev-main` (never directly into `main`), resolve conflicts in favor of the KikuLink identity, then run `pwsh tools/check_identity.ps1`. The installer's AppId `{C7A109ED-...}` must never change.

Learning from GPL-licensed sources follows the
[clean-room policy](docs/clean-room.md).

## License

KikuLink is dual-licensed under the [Apache License 2.0](LICENSE-APACHE) or the
[MIT License](LICENSE-MIT), at the user's option. Unless you explicitly state
otherwise, any contribution you submit is provided under the same dual license
(`Apache-2.0 OR MIT`), without any additional terms or conditions.
