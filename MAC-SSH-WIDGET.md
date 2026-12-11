# macOS Widget + SSH Remote Monitoring

This branch adds experimental support for running PC Aquarium as a **desktop widget** on macOS while pulling process and network data from a **remote Linux server over SSH**.

## Status

- SSH sampler (`src/sys/remote.rs`) is implemented.
- Windowed / widget mode is the intended target (no wallpaper, no screensaver).
- Full integration into `main.rs` (CLI flags for host/user/key, automatic use of remote sampler on non-Windows) is still in progress.

## Quick usage idea

```bash
# On macOS
cargo build --release

# Then run with remote config (CLI flags to be added):
# ./target/release/pc-aquarium --remote user@host --key ~/.ssh/id_ed25519
```

## What still needs to be done

1. Wire `RemoteSampler` into the main app loop (replace or complement `Sampler` from `procs.rs` when `--remote` is given).
2. Add CLI arguments:
   - `--remote user@host[:port]`
   - `--ssh-key path`
   - `--ssh-password` (or prefer key/agent)
3. Make the window a fixed-size borderless widget (~1/4 screen) by default on macOS.
4. Improve process grouping and country flag lookup for remote connections.

Feel free to continue from here or ask for the next commits.
