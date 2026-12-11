# macOS Widget + SSH Remote Monitoring

This branch adds support for running PC Aquarium while pulling process and network data from a **remote Linux server over SSH**.

## How to enable remote mode

Set the environment variable before launching:

```bash
# Basic
export PC_AQUARIUM_REMOTE=user@your-linux-server

# With custom port
export PC_AQUARIUM_REMOTE=user@your-linux-server:2222

# With specific SSH key
export PC_AQUARIUM_SSH_KEY=~/.ssh/id_ed25519
export PC_AQUARIUM_REMOTE=user@host

# Then run normally (windowed mode)
cargo run --release
# or
./target/release/pc-aquarium
```

If `PC_AQUARIUM_REMOTE` is not set, it falls back to local process sampling (as in the original Windows version).

## What works now

- Background thread connects via SSH and samples `ps` + `ss`/`netstat` + `free` every ~1.8 seconds.
- Builds a `Snapshot` compatible with the rest of the aquarium simulation.
- Fish appear based on remote processes (size = memory, speed = CPU).

## Still to do

- Proper CLI flags instead of environment variables.
- Borderless fixed-size widget window on macOS (~1/4 of the screen).
- Better process categorization and country flags for remote connections.
- Error handling / reconnect logic.

The windowed mode already exists (`--window` or just run without wallpaper flags). On macOS you can resize the window to ~quarter screen manually for now.
