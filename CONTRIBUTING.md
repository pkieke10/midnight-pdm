# Contributing to Midnight PDM

Thanks for taking the time to contribute. Issues and pull requests for code,
documentation, packaging, and bug reports are welcome.

## Before you start

- Search existing issues and pull requests for related work.
- For a substantial change, open an issue first so the scope and behavior can
  be discussed before implementation.
- Keep changes focused and update the user or operator documentation when
  behavior, configuration, endpoints, or platform support changes.
- Do not include tokens, real vault files, server databases, or backups.

## Development setup

Install stable Rust and Node.js 20 or newer. Linux desktop builds also need
the native Slint dependencies used by the release workflow:

```bash
sudo apt-get install -y --no-install-recommends \
  libfontconfig1-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev \
  libwayland-dev libgl1 libegl1 pkg-config
```

Build the embedded web UI before building the server:

```bash
cd webui
npm ci
npm run build
cd ..
cargo build --workspace --locked
```

Run formatting and tests:

```bash
cargo fmt --all -- --check
test_runtime=$(mktemp -d /tmp/pdm-tests.XXXXXX)
XDG_RUNTIME_DIR="$test_runtime" cargo test --workspace --locked
```

The temporary runtime directory isolates Unix socket tests from a running
daemon. `crates/pdm-shell-win` is excluded from the workspace because it
requires the Windows MSVC target and is experimental. Windows builds are
covered by the release workflow.

## Project structure

- `crates/pdm-core` — paths, ignore rules, chunking, hashing, manifests, and
  content-addressed storage.
- `crates/pdm-server` — HTTP API, account and vault access, lock leases,
  version history, and server backups.
- `crates/pdm-daemon` — local watcher, checkout permissions, check-in, and
  remote sync.
- `crates/pdm-cli`, `crates/pdm-ui`, and `crates/pdm-ipc` — command line,
  desktop interface, and local client protocol.
- `webui` — browser interface embedded in the server binary.
- `website/docs` — user and operator documentation.

See [code guidelines](website/docs/contributing/guidelines.md) for module
conventions. The core collaboration contract is lock → edit → unlock/check-in;
client and server behavior should preserve that rule.

## Pull requests

Please include:

- A short summary of the user-visible change and why it is needed.
- Tests or build checks run, including any checks you could not run.
- Screenshots for visible UI changes when practical.
- Documentation updates for changed workflows.

The maintainers may ask for changes before merging. By contributing, you
agree that your contributions are provided under the project licenses in
`LICENSE-MIT` and `LICENSE-APACHE`.
