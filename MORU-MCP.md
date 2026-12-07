# moru-artemis: host-driven mobile MCP (Rust)

This repository is an independent Apache-2.0 fork of [Google's Artemis](https://github.com/google/artemis),
rewritten in Rust as a standalone host-driven stdio MCP server. It is not maintained,
endorsed, or sponsored by Google. The original Python fork is preserved on the `python`
branch (`python-archive` tag).

The host reasons about screenshots and UI elements; `moru-artemis` executes explicit
device operations via `adb`. No Gemini, OpenAI, or Anthropic API key is required.

Artemis derives parts of its device layer from [Mobile-Use](https://github.com/minitap-ai/mobile-use)
by **Minitap, Inc.** (Apache-2.0); this project credits Minitap, Inc. for that work. See `NOTICE`.

## Build and connect

```sh
git clone https://github.com/taehwandev/moru-artemis.git
cd moru-artemis
cargo build --release
```

Configure an MCP server named `moru-artemis` in your host with:

- **command:** the absolute path to `target/release/moru-artemis`
- **args:** none (`[]`)
- **optional env:** `ADB_HOST` (default `localhost`), `ADB_PORT` (default `5037`), `ADB_PATH` (default `adb`)

Keep machine-specific paths and device serials out of committed configuration.

## Available tools

### Read-only observation tools
| Tool | Purpose |
| --- | --- |
| `devices` | List connected ADB device serials |
| `screenshot` | Capture current screen as a JPEG MCP image |
| `hierarchy` | Dump and filter UI hierarchy JSON (bounded to 4096 bytes when filtered) |
| `wait_for_element` | Poll for `present`, `absent`, `enabled`, `disabled`, `focused`, `checked`, `selected`, or `stable` |
| `capture_baseline` | Capture an in-memory reference screenshot + UI hierarchy |
| `compare_current` | Compute `pixel_delta` and `semantic_delta` against the baseline |

### Action & performance tools
| Tool | Purpose |
| --- | --- |
| `tap` | Tap screen pixel coordinates |
| `swipe` | Swipe between coordinates with `duration_ms` |
| `input_text` | Focus coordinates and type text |
| `press_key` | Send an Android keycode (`KEYCODE_BACK`, `KEYCODE_ENTER`, etc.) |
| `launch_app` | Launch an installed Android package |
| `tap_element` | Tap one exact UI selector match |
| `tap_element_and_wait` | Tap one exact match and wait for an expected UI state |
| `input_element` | Focus and type into one exact UI selector match |
| `scroll_to_element` | Bounded swipe loop until an exact selector appears |
| `perf_frame_stats` | Read or reset `dumpsys gfxinfo` frame statistics |
| `record_frames` | Record screen via `screenrecord` + `ffmpeg` and return a PNG contact sheet |

### Device power tools
| Tool | Purpose |
| --- | --- |
| `screen_off_mode` | `enabled: true` turns only the display panel off while the device stays awake; `enabled: false` restores it; omit `enabled` to read `{screen_off_mode, panel, wakefulness, keyguard_locked}` |

#### Screen-off (panel-off) mode

Like Android Studio *Running Devices* mirroring or scrcpy `--turn-screen-off`, the
device stays `Awake` and only the panel is powered down, so `screenshot`,
`hierarchy`, `tap`, `swipe`, text input and the other tools keep working on the
real UI. `moru-artemis` pushes a small reflection-only dex helper
(`assets/moru-panel-helper.jar`, source in `android/panel-helper`) to
`/data/local/tmp` and runs it with `app_process`; it calls
`SurfaceControl.setDisplayPowerMode` on the physical display tokens (Android 14+
reads them from `DisplayControl`). `cmd display power-off` is not used because it
stops composition and screenshots turn black.

- While the mode is on, `stay_on_while_plugged_in` is set to keep the device
  awake on power (only when it was `0`; the original value is restored).
- Disabling the mode, closing stdin, or `SIGINT`/`SIGTERM` restores the panel to
  the state the system wants. A crash or `SIGKILL` leaves the panel off until the
  next sleep/wake or power-button press.

#### Wake before every device tool

Every device tool (all except `devices` and `screen_off_mode`) first reads
`dumpsys power` (`mWakefulness`) and the keyguard state. An `Asleep`, `Dozing`
or `Dreaming` device is woken with `KEYCODE_WAKEUP`; in screen-off mode the panel
is powered down again after the wake (it lights briefly while the system wakes).
If the lock screen is showing, the tool returns an error asking for a manual
unlock. `moru-artemis` never enters a PIN, password or pattern and never
dismisses the lock screen. On a secure device the power button usually locks
immediately, so waking after it returns that error; a screen-timeout sleep is
woken and continues while the device's lock delay has not elapsed. The check is
cached for one second per device.

## iOS Simulator

Use macOS with full Xcode selected and an installed iOS Simulator runtime. Keep
the source checkout available to the server so it can build the bundled XCTest
runner on the first accessibility call. A relocated installation can set
`ARTEMIS_IOS_RUNNER_PROJECT` to the absolute path of `ios/ArtemisRunner.xcodeproj`.

Call `ios_devices`, boot the chosen Simulator, and install the target app
before calling the other tools. Every device operation takes the full
`simulator_udid` from that list. The app needs to be in the foreground for
accessibility operations. Use app-authored accessibility identifiers, for
example SwiftUI `.accessibilityIdentifier("continue")`.

| Tool | Additional arguments | Result |
| --- | --- | --- |
| `ios_devices` | None | Available iOS Simulators with UDID and state |
| `ios_launch_app` | `bundle_id` | The launched app and Simulator |
| `ios_screenshot` | None | PNG MCP image |
| `ios_find_element` | `bundle_id`, `accessibility_id` | `found` and, for a match, `hittable` |
| `ios_tap_element` | `bundle_id`, `accessibility_id` | `tapped` for one hittable match |
| `ios_wait_for_element` | `bundle_id`, `accessibility_id`, optional `timeout_ms` | `found` within the requested presence wait |

Waits default to 3,000 ms and accept 0–10,000 ms. The wait applies to the
element query after the runner starts. A missing element returns `found: false`
for lookups and waits. Duplicate matches and non-hittable taps return tool errors.

The server keeps one XCUITest session warm for repeated calls to the same
Simulator. Element calls verify that the Simulator is booted when starting
the runner. Switching Simulator or leaving the runner idle for 90 seconds starts
a new session on the next accessibility call. XCUITest evaluates the targeted
query in-process. Screenshot capture is a separate tool. A timed-out tap is
never automatically replayed. The runner starts on a booted Simulator, writes
temporary build logs on the host, and may remain installed as a test runner app.
The iOS tools support Simulator runtimes only. The Android tools retain their
existing names and ADB arguments.
