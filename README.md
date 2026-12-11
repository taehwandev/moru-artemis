# moru-artemis

Host-driven Android and iOS (Simulator and device) MCP server written in Rust (Apache-2.0).

> **Legacy Python fork:** The original Python fork of `google/artemis` (including the autonomous agent, web UI, and `moru_mcp.py`) is preserved on the `python` branch (`python-archive` tag).

`moru-artemis` exposes one tool set for Android and iOS (Simulator and physical device): compact element snapshots with refs, tap/type/scroll/wait/assert, opt-in flow record and replay, plus Android-only baseline/current comparison, graphics performance and screen-off tools over **stdio MCP** so your host AI client (Codex, Claude Code, Antigravity, etc.) drives the device directly without a separate model API key.

## Quick Start

### Prerequisites
- For Android: `adb` on `PATH` and an authorized Android device or emulator
- For iOS: macOS and Xcode, plus an installed iOS Simulator runtime or a paired iPhone/iPad with Developer Mode on and an Apple development team signed in to Xcode
- Optional: `ffmpeg` on `PATH` for `record_frames`

### Download or build

Download the matching archive from [GitHub Releases](https://github.com/taehwandev/moru-artemis/releases).
Older releases provide the executable as a standalone download.

| Platform | Archive |
| --- | --- |
| macOS (Apple silicon) | `moru-artemis-aarch64-apple-darwin.tar.gz` |
| Linux (x86-64, glibc) | `moru-artemis-x86_64-unknown-linux-gnu.tar.gz` |
| Windows (x86-64) | `moru-artemis-x86_64-pc-windows-msvc.tar.gz` |

Extract the archive into its own directory with your archive manager or
`tar -xzf <archive>`. Keep `LICENSE`, `NOTICE`, and
`THIRD-PARTY-LICENSES.html` alongside `moru-artemis` (`moru-artemis.exe` on Windows).

To build from source with the Rust toolchain:

```sh
cargo build --release
```

The binary is built at `target/release/moru-artemis`.

### Register as an MCP Server

Configure your MCP host to run the compiled binary over `stdio`:

- **command:** the absolute path to the extracted or locally built executable
- **args:** `[]`
- **optional env:** `ADB_HOST`, `ADB_PORT`, `ADB_PATH`; `ARTEMIS_TOOLSETS=flow` for flow tools; `ARTEMIS_IOS_DEVELOPMENT_TEAM`, `ARTEMIS_IOS_IDLE_SECS`, `ARTEMIS_IOS_RUNNER_CACHE`, `ARTEMIS_IOS_QUIESCENCE`, `ARTEMIS_IOS_TRACE` for iOS

See [MORU-MCP.md](MORU-MCP.md) for the full tool reference and host contract.

### Screen-off mode

`screen_off_mode` (`enabled: true|false`) turns only the phone's display panel off
while the device stays awake, as Android Studio Running Devices and scrcpy
`--turn-screen-off` do; screenshots, the UI hierarchy and input keep working.
Every device tool also wakes a sleeping device first and returns a clear error
when the lock screen is showing (it never enters credentials). The panel is
restored when the mode is turned off or the server exits. The on-device helper is
rebuilt with `android/panel-helper/build.sh` (JDK + Android build-tools `d8`).

## License and Attribution

`moru-artemis` is licensed under the Apache License 2.0 (see [LICENSE](LICENSE) and [NOTICE](NOTICE)).

- It is an independent fork of [Artemis](https://github.com/google/artemis) (Copyright 2026 Google LLC, Apache-2.0), rewritten in Rust. It is not maintained, endorsed, or sponsored by Google.
- The screen-off helper follows the technique used by [scrcpy](https://github.com/Genymobile/scrcpy) (Apache-2.0); it is an independent implementation. See NOTICE.
- The XCUITest quiescence skip independently implements a technique used by Appium's [WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD-3-Clause). See NOTICE.
- Artemis derives parts of its device layer from [Mobile-Use](https://github.com/minitap-ai/mobile-use) by **Minitap, Inc.** (Apache-2.0). In line with Minitap's attribution request, this project credits Minitap, Inc. for that work.
- Rust dependency licenses are listed in [THIRD-PARTY-LICENSES.html](THIRD-PARTY-LICENSES.html).
