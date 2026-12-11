# macOS Widget + SSH Remote Monitoring

## Quick start (macOS)

The original `main.rs` is heavily Windows-specific and does not compile on macOS yet.
Use the new **widget** binary instead:

```bash
git checkout mac-ssh-widget

export PC_AQUARIUM_REMOTE=user@your-linux-server
# optional
export PC_AQUARIUM_SSH_KEY=~/.ssh/id_ed25519

cargo run --release --bin widget
```

A 960×540 window will open. Resize it to roughly a quarter of your screen.
Fish are driven by processes on the remote Linux machine (size = RAM, speed = CPU).

## What was added

- `src/sys/remote.rs` — SSH sampler
- `src/bin/widget.rs` — minimal cross-platform window
- Stubs so Windows-only modules don't break the build
- Environment variables `PC_AQUARIUM_REMOTE` and `PC_AQUARIUM_SSH_KEY`

## Next steps

- Proper CLI flags
- Borderless always-on-top widget mode
- Better remote connection handling and country flags
- Eventually clean up `main.rs` for full multi-platform support
