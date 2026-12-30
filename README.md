<div align="center">
  <img src="assets/rusys-logo.webp" alt="Rusys Animated Logo" width="480" />

  <h1>Rusys</h1>

  <p>
    <strong>A lightweight, real-time Rust terminal system monitor built with
    <a href="https://crates.io/crates/ratatui">Ratatui</a>,
    <a href="https://crates.io/crates/crossterm">Crossterm</a>, and
    <a href="https://crates.io/crates/sysinfo">Sysinfo</a>.</strong>
  </p>

  <p>
    <img src="https://img.shields.io/badge/Rust-2024%20Edition-orange?style=for-the-badge&logo=rust" alt="Rust 2024 Edition" />
    <img src="https://img.shields.io/badge/Version-v0.6.0-00bcd4?style=for-the-badge" alt="Version v0.6.0" />
    <img src="https://img.shields.io/badge/License-MIT-green?style=for-the-badge" alt="MIT License" />
    <img src="https://img.shields.io/badge/Platforms-Linux%20%7C%20Windows%20%7C%20macOS-blue?style=for-the-badge" alt="Platforms: Linux, Windows, macOS" />
    <img src="https://img.shields.io/badge/Architectures-x86__64%20%7C%20ARM64-6f42c1?style=for-the-badge" alt="Architectures: x86_64, ARM64" />
  </p>

  <p>
    <a href="#overview">Overview</a> •
    <a href="#screenshots">Screenshots</a> •
    <a href="#collected-information--usage">Metrics</a> •
    <a href="#controls">Controls</a> •
    <a href="#project-structure">Structure</a> •
    <a href="#releases">Releases</a> •
    <a href="#building-from-source">Build</a>
  </p>
</div>

---

## Overview

**Rusys** inspects your local machine and renders live operating system, hardware, per-core CPU, memory/swap, storage, network, and process metrics inside an interactive terminal dashboard that refreshes every second.

- **Ultra-Low Memory Footprint:** Typically uses **~1.5–4.5 MB RSS** (~2.5 MB private memory) and ~1% CPU—less than half the RAM of `btop`—even with 1,000+ active processes and 60-sample history buffers enabled.
- **Customizable Dashboard Layout (`e`)**: Press `e` to enter **Layout Edit Mode** (organized into two compact cards: `Edit: Panels` and `Style`), show or hide any of the 6 panels (`System`, `Hardware`, `CPU Cores`, `Processes`, `Storage`, `Network`), move or swap panels across dashboard zones (`TopRow`, `BottomLeft`, `BottomRight`) with automatic neighbor reflow, and toggle rounded/square borders with `b`. Every change auto-saves locally to `layout.toml` and the active config path is shown directly inside the Edit Dock.
- **Per-Process & Per-Disk I/O**: Tracks live read (`R`, green) and write (`W`, yellow) speeds and cumulative totals for both processes and disks using spike-free delta sampling, with `I/O` sorting (`s`), responsive process columns (`R/s` / `W/s` or combined `I/O`), and dedicated summaries in `Processes`, `Storage`, and expanded views.
- **Real-time & Local-only**: All telemetry is read directly from your OS without metric logging or network transmission; only optional layout preferences are saved locally when customized.
- **60-Sample History & Expanded Sector Charts**: Keeps bounded 60-sample `f32` ring buffers (`src/history/mod.rs`) tracking global metrics, active interfaces, the top 30 CPU and top 30 RAM processes, plus the currently selected (pinned) PID—with compact `Sparkline`s on the main dashboard and detailed charts plus horizontal usage bars (with a single percentage per entry) when pressing `Enter`.
- **Accurate, Spike-Free Sampling**: Respects `sysinfo::MINIMUM_CPU_UPDATE_INTERVAL`, debounces manual refreshes, skips partial/duplicate history entries, and resets collector baselines when resuming from pause (`Space`).
- **Pause & Inspect**: Freeze live updates and history recording at any time with `Space` without interrupting navigation, sorting, or filtering.
- **Adaptive Terminal Theme & Focus**: Uses terminal-native ANSI colors and modifiers (`src/ui/theme.rs`)—rounded borders by default (toggleable to square with `b`), accented active panels with a reversed `▶` title, dimmed inactive borders, and distinct active (`▶`) vs. inactive (`•`) row markers—so it stays readable on both dark and light terminal themes.
- **Lightweight & Responsive**: Automatically adapts `Processes` columns and `Storage` layout (4 width tiers with compact byte units, tail-preserving mount names, and `/` sorted first) between wide and narrow terminals, renders only the visible slice of the process table, reuses sparkline buffers, and compiles with minimal `sysinfo` features.

## Screenshots

| Main Dashboard (Rounded Borders & I/O) | Expanded Processes (`Enter`) — Horizontal Bars & `R/s`/`W/s` | Live Process Filter (`/` → `rusys`) |
| :---: | :---: | :---: |
| <img src="assets/rusys-dashboard.png" alt="Rusys v0.6.0 main dashboard with rounded borders, live process I/O, and responsive Storage panel" /> | <img src="assets/rusys-processes-expanded.png" alt="Rusys expanded Processes view with horizontal CPU bars, CPU history chart, RAM and I/O sparkline, and split R/s and W/s columns" /> | <img src="assets/rusys-filter.png" alt="Rusys live case-insensitive process filtering highlighting the matching process row" /> |

## Collected Information & Usage

All metrics are read locally in real time and used **exclusively for on-screen display** inside the terminal interface. System telemetry is never logged or transmitted over any network. The only local file written by Rusys is your optional UI layout configuration (`layout.toml`) when you edit the dashboard (`e`):

- **Linux**: `$XDG_CONFIG_HOME/rusys/layout.toml` (or `~/.config/rusys/layout.toml`)
- **macOS**: `~/Library/Application Support/rusys/layout.toml`
- **Windows**: `%APPDATA%\rusys\layout.toml`

| Module | Collected Metrics | How It Is Used |
| :--- | :--- | :--- |
| **System** (`src/system/mod.rs`) | OS name, CPU architecture, OS family, hostname, OS version, kernel version, distribution ID, and system uptime | Shown in the top status bar (hostname and OS) and the **System** panel; static metadata is collected once at startup while uptime refreshes live |
| **Hardware** (`src/hardware/mod.rs`) | CPU brand/model, vendor ID, clock frequency (MHz), logical core count, global & per-core CPU usage (%) and frequency, total/used/available RAM, total/used/free Swap memory, mounted disk/storage volumes (sorted with `/` first), and per-disk I/O read/write speeds & totals | Shown in the **Hardware** panel (CPU, RAM, Swap gauges + compact CPU Sparkline), the **CPU Cores** table, and the 4-tier responsive **Storage** table (with colored `R`/`W` I/O footer), each with expanded `Enter` views |
| **Processes** (`src/process/mod.rs`) | Running process PID, start time, name, CPU usage (%), resident/virtual memory, per-process I/O read/write speeds & cumulative totals, and execution state (excluding sub-tasks) | Shown in the windowed, scrollable **Processes** table with zero-allocation ASCII case-insensitive filtering (plus Unicode fallback) (`/`), unstable sorting (`s`: `CPU%`, `MEM`, `I/O`, `PID`), responsive `R/s`/`W/s` or combined `I/O` columns, cached metrics across sub-interval reads, and expanded horizontal bars + per-PID history charts |
| **Network** (`src/network/mod.rs`) | Network interface names, MAC addresses, IPv4/IPv6 addresses, MTU, live download/upload speeds (from cumulative counter deltas over real elapsed time), total & delta RX/TX bytes, packet counts, and error counters | Shown in the scrollable **Network** table with a compact RX Sparkline, selected interface details, and an expanded Down/Up throughput chart |
| **History** (`src/history/mod.rs`) | Bounded 60-sample `f32` ring buffers for CPU, per-core load, RAM%, Swap%, active interface Down/Up speeds, and per-PID CPU/RAM (top 30 CPU + top 30 RAM + pinned selection) | Powers compact main-panel Sparklines and detailed time-series charts inside expanded views; prunes exited PIDs/interfaces and resets history on PID reuse (`start_time` / `name` change) |

## Controls

| Key | Action |
| :--- | :--- |
| **`q` / `Esc`** | Return from expanded chart view, clear active process filter, or quit the application |
| **`Enter`** | Open or close the expanded detailed chart view for the active sector |
| **`Space`** | Pause or resume automatic 1-second updates and history sampling (resets baselines on resume to avoid spikes) |
| **`r`** | Trigger a manual refresh (debounced to the minimum CPU interval; refreshes memory/disks only while paused) |
| **`/`** | Start real-time case-insensitive process filtering (`Enter` to apply, `Esc` to clear) |
| **`s`** | Cycle process list sorting (`CPU%` → `MEM` → `I/O` → `PID`) |
| **`Tab`** | Switch active sector between visible panels (**Processes**, **CPU Cores**, **Storage**, **Network**, and **Hardware**) |
| **`e`** | Enter or exit **Layout Edit Mode** |
| **`↑` / `↓`** or **`j` / `k`** | Navigate rows in the active panel |

### Layout Edit Mode Controls (when `e` is active)

| Key | Action |
| :--- | :--- |
| **`1`–`6`** or **`Tab` / `Shift+Tab`** | Select any panel (including hidden ones shown in the Edit Dock) |
| **`Space` / `v`** | Show or hide the selected panel (remaining panels expand to fill freed space; at least 1 panel must remain visible) |
| **`←` `↑` `↓` `→`** or **`h` `j` `k` `l`** | Move or swap the selected panel across dashboard zones |
| **`b`** | Toggle rounded / square borders and save |
| **`0` / `Backspace`** | Reset layout to default and save |
| **`e` / `Esc` / `Enter` / `q`** | Exit Layout Edit Mode |

## Project Structure

```text
Rusys/
├── .github/
│   └── workflows/
│       ├── ci.yml          # Cross-platform check, test, and build workflow
│       └── release.yml     # Multi-platform release executable packaging
├── assets/
│   ├── Linux/                       # Hicolor PNG icons (16x16–1024x1024) and scalable SVG
│   ├── Mac/                         # macOS app_icon.icns for Rusys.app bundle
│   ├── Windows/                     # Windows app_icon.ico embedded into rusys.exe
│   ├── rusys-dashboard.png          # Main dashboard screenshot (rounded borders & live I/O)
│   ├── rusys-processes-expanded.png # Expanded Processes view (horizontal bars, R/s & W/s)
│   ├── rusys-filter.png             # Live process filter screenshot
│   └── rusys-logo.webp              # Animated Rusys logo for documentation
├── build.rs                # Embeds Windows executable icon and version metadata via winresource
├── Cargo.toml              # Minimal sysinfo features and size-optimized release profile
├── LICENSE
├── README.md
└── src/
    ├── main.rs             # Terminal initialization, 1s refresh loop, pause & key handling
    ├── config/
    │   └── mod.rs          # Dashboard layout state, zone reflow/swaps, local TOML config persistence & tests
    ├── ui/
    │   ├── mod.rs          # Ratatui dashboard, dynamic layout, Edit Dock, expanded charts, and tests
    │   └── theme.rs        # Adaptive ANSI focus borders, Edit Mode border highlight, selection styles, and tests
    ├── history/
    │   └── mod.rs          # 60-sample f32 ring buffers, top-30 + pinned PID tracking, and unit tests
    ├── system/
    │   └── mod.rs          # OS and host metadata collection and unit tests
    ├── hardware/
    │   └── mod.rs          # Persistent global/per-core CPU, RAM, Swap, and disk collection
    ├── process/
    │   └── mod.rs          # Selective process collector (CPU cache, ASCII/Unicode filtering, sorting, tests)
    └── network/
        └── mod.rs          # Persistent network collector (IPs, MTU, delta speeds, totals, packets, errors)
```

## Releases

Pre-built release binaries are generated automatically by `.github/workflows/release.yml` for version tags (`v*`) and manual workflow dispatches across the following platforms and architectures:

| Platform | Architecture | Target Triple | Artifact |
| :--- | :--- | :--- | :--- |
| **Linux** | x86_64 (64-bit) | `x86_64-unknown-linux-gnu` | `rusys-linux-x86_64.tar.gz` |
| **Linux** | ARM64 (aarch64) | `aarch64-unknown-linux-gnu` | `rusys-linux-arm64.tar.gz` |
| **Windows** | x86_64 (64-bit) | `x86_64-pc-windows-msvc` | `rusys-windows-x86_64.zip` |
| **Windows** | ARM64 | `aarch64-pc-windows-msvc` | `rusys-windows-arm64.zip` |
| **macOS** | Apple Silicon (ARM64) | `aarch64-apple-darwin` | `rusys-macos-arm64.tar.gz` |
| **macOS** | Intel (x86_64) | `x86_64-apple-darwin` | `rusys-macos-x86_64.tar.gz` |

Download the archive for your platform from the [Releases](../../releases) page, extract the binary, and run `./rusys` (or `rusys.exe` on Windows). Release packages include native app icons: embedded directly inside `rusys.exe` on Windows, bundled as `Rusys.app` (with Terminal launcher) alongside the CLI binary on macOS, and shipped with `rusys.desktop` plus `icons/hicolor/` on Linux.

## Building from Source

Requires Rust and Cargo:

```bash
# Run the interactive TUI
cargo run

# Verify compilation and run unit tests
cargo check --all-targets
cargo test

# Build a compact, stripped release binary (opt-level = "s", LTO, panic = "abort")
cargo build --release
```

## License

This project is licensed under the [MIT License](LICENSE).
