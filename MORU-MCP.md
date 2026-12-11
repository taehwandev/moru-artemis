# moru-artemis: host-driven mobile MCP (Rust)

This repository is an independent Apache-2.0 fork of [Google's Artemis](https://github.com/google/artemis),
rewritten in Rust as a standalone host-driven stdio MCP server. It is not maintained,
endorsed, or sponsored by Google. The original Python fork is preserved on the `python`
branch (`python-archive` tag).

The host reasons about screenshots and UI elements; `moru-artemis` executes explicit
device operations via `adb` on Android and an XCUITest runner on iOS. No Gemini, OpenAI, or Anthropic API key is required.

Artemis derives parts of its device layer from [Mobile-Use](https://github.com/minitap-ai/mobile-use)
by **Minitap, Inc.** (Apache-2.0); this project credits Minitap, Inc. for that work. See `NOTICE`.

## Build and connect

For a prebuilt executable, follow the [release archive instructions](README.md#download-or-build).
To build from source:

```sh
git clone https://github.com/taehwandev/moru-artemis.git
cd moru-artemis
cargo build --release
```

Configure an MCP server named `moru-artemis` in your host with:

- **command:** the absolute path to the extracted executable or to `target/release/moru-artemis` (`moru-artemis.exe` on Windows)
- **args:** none (`[]`)
- **optional env:** `ADB_HOST` (default `localhost`), `ADB_PORT` (default `5037`), `ADB_PATH` (default `adb`)

Keep machine-specific paths and device serials out of committed configuration.

## Available tools

One tool set drives Android and iOS. Every device tool takes `device`, an id
from `devices`: an iOS Simulator UUID or a device hardware UDID goes to the iOS
backend, and any other id (an ADB serial) goes to Android.

### Cross-platform tools
| Tool | Arguments | Result |
| --- | --- | --- |
| `devices` | optional `platform`: `android` (default), `ios`, or `all` | JSON `devices` (`id`, `platform`, and for iOS `kind`, `name`, `state`) plus `notes` for an unavailable or unprobed backend; iOS (`simctl`/`devicectl`) runs only for `ios` or `all`, so an Android-only run never wakes Xcode or prompts for Touch ID |
| `launch_app` | `app` (Android package or iOS bundle id) | Launches it; later calls on that device default `app` to it |
| `screenshot` | None | An image (JPEG on Android, PNG on iOS) |
| `snapshot` | optional `full` | Interactive elements, one line each: `@e3 [button] "Send" #send-button @366,554 58x34`; `full: true` lists every element |
| `tap` | target | Taps one hittable match or a point |
| `type` | `value`, optional target, `clear`, `submit` | Types into the target, else the focused field |
| `scroll` | `direction` (`up`/`down`/`left`/`right`), or `from`/`to` `[x, y]`; optional target | Scrolls inside the target or the largest scrollable area |
| `wait` | target, optional `state` (`present`/`absent`), `timeout_ms` | Waits up to `timeout_ms` (default 5,000, max 30,000) |
| `assert` | target, `condition` (`exists`/`not_exists`/`text_equals`), `value` for `text_equals`, optional `timeout_ms` | `passed`; a failure is a tool error that carries a screenshot and the compact snapshot |
| `press_key` | `key`: `home`, `back` (Android), `enter`, or an Android `KEYCODE_*` | Presses it |
| `logs` | optional `action` (`start`/`read`/`stop`, default `read`), `app`, `pattern`, `regex`, `category`, `max_lines`, `since` | JSON `lines`, `cursor`, `more`, `dropped`, `running` (and `exit` once the stream ended); see [Device logs](#device-logs) |

A **target** is one of:

- `ref`: `@eN` from the latest `snapshot` of that device. A ref resolves to the
  element's locator, so it still works after the screen re-renders.
- `id`: an iOS accessibility identifier or an Android resource-id (full, or the
  part after `:id/`).
- `text`: an iOS label or value, or Android text or content-desc.
- `predicate` (iOS only): a restricted NSPredicate: comparisons such as `==`, `CONTAINS`
  or `BEGINSWITH` on `identifier`, `label`, `value`, `title`,
  `placeholderValue`, `elementType`, `isEnabled`, `isSelected` or `hasFocus`,
  joined with `AND`/`OR`.
- `resource_id` (Android only): the exact resource-id.
- `type` (`button`, `textfield`, `switch`, …) with an optional zero-based `index`.
- `x`/`y`: iOS points or Android pixels, as printed in the snapshot.

The legacy argument names `device_serial` and `package_name` are still accepted.

#### Device logs

`logs` with `action: "start"` begins a background capture of one app's log
lines on that device; later calls read from it without blocking the server.

- **iOS device:** runs `xcrun devicectl device process launch --terminate-existing
  --console` with `OS_ACTIVITY_DT_MODE=YES`, so `os_log`/`Logger` lines are
  mirrored to the console stream, e.g.
  `2026-12-09 22:41:55.437660+0900 Moru[10676:940095] [route] event=live_frame_applied stage=lan_view`.
  **Starting a capture relaunches the app.** `app` (bundle id) is required
  unless `launch_app` already set it.
- **iOS Simulator:** the same through `simctl launch --console
  --terminate-running-process` (`SIMCTL_CHILD_OS_ACTIVITY_DT_MODE=YES`).
- **Android:** `adb -s <serial> logcat -v threadtime --pid=<pid>` with the
  app's recent lines (up to 500) first. The pid comes from `pidof <app>`; an app that is
  not running is launched first. Without `app` the whole logcat is followed from
  now. If the app restarts (new pid), call `start` again.

Each capture keeps the newest 5,000 lines (longer lines are cut at 2,000 bytes).
A read returns at most `max_lines` (default 200, max 1,000) matching lines:

- without `since`, the newest matches (a tail);
- with `since` (a `cursor` from an earlier result, or `"last"` for the cursor
  of this device's previous read), the oldest matches after it, so paging with
  the returned `cursor` loses nothing. `more` is true when matches remain;
  `dropped` counts lines after `since` that were already evicted.

Filters combine: `pattern` is a substring (a regex with `regex: true`), and
`category` is the iOS `[category]` (the part after `subsystem:` when present) or
the Android tag, matched exactly and case-insensitively. `start` returns the
first lines read; `stop` ends the stream (the app keeps running), as does
starting another capture on the device or closing the server. `logs` does not
wake an Android device.

### Opt-in tools
| Tool | Arguments | Result |
| --- | --- | --- |
| `flow_record` | `action` (`start`/`stop`), `name` for start | Records each passing `launch_app`, `tap`, `type`, `scroll`, `wait`, `assert` and `press_key` call |
| `flow_replay` | `name`, optional `device` | Replays the steps in order and stops at the first failure |

Set `ARTEMIS_TOOLSETS=flow` to list them. A flow stores locators instead of refs,
plus the app it ran, so a flow recorded on Android replays on iOS when the
locators match. Flows are JSON files in `ARTEMIS_FLOW_DIR` (default
`~/.moru-artemis/flows`).

### Android-only tools
| Tool | Purpose |
| --- | --- |
| `capture_baseline` | Capture an in-memory reference screenshot + UI hierarchy |
| `compare_current` | Compute `pixel_delta` and `semantic_delta` against the baseline |
| `perf_frame_stats` | Read or reset `dumpsys gfxinfo` frame statistics |
| `record_frames` | Record screen via `screenrecord` + `ffmpeg` and return a PNG contact sheet |
| `screen_off_mode` | `enabled: true` turns only the display panel off while the device stays awake; `enabled: false` restores it; omit `enabled` to read `{screen_off_mode, panel, wakefulness, keyguard_locked}` |

Android typing uses `adb shell input text` for ASCII, and for non-ASCII text
(such as Hangul) lazily pushes a small reflection-only dex helper
(`assets/moru-clipboard-helper.jar`, source in `android/clipboard-helper`) to
`/data/local/tmp`, sets the clipboard via `IClipboard`, and sends
`KEYCODE_PASTE` without changing the user's IME. Android snapshots use
`uiautomator dump` (~2 s) and cache the dump until the next mutating action
(or 5 s) so `snapshot` followed by `tap`/`type`/`scroll` avoids a duplicate dump.

#### Changes from the Android-only tool set

- `tap` takes a target instead of only coordinates; `input_text`/`input_element`
  became `type` (the typed string is `value`); `swipe`/`scroll_to_element`
  became `scroll`; `wait_for_element` became `wait`; `hierarchy` became
  `snapshot` with `full: true`.
- `devices` returns JSON instead of a list of serials; it lists Android by
  default and iOS only with `platform: "ios"` or `"all"`.
- The `ios_*` tools are gone; use the shared tools with an iOS `device`.
- The old Android tool names (`hierarchy`, `wait_for_element`, `swipe`,
  `input_text`, `tap_element`, `tap_element_and_wait`, `input_element`,
  `scroll_to_element`) are no longer listed but still answer calls, so existing
  scripts keep working.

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

Every device tool (all except `devices`, `logs` and `screen_off_mode`) first reads
`dumpsys power` (`mWakefulness`) and the keyguard state. An `Asleep`, `Dozing`
or `Dreaming` device is woken with `KEYCODE_WAKEUP`; in screen-off mode the panel
is powered down again after the wake (it lights briefly while the system wakes).
If the lock screen is showing, the tool returns an error asking for a manual
unlock. `moru-artemis` never enters a PIN, password or pattern and never
dismisses the lock screen. On a secure device the power button usually locks
immediately, so waking after it returns that error; a screen-timeout sleep is
woken and continues while the device's lock delay has not elapsed. The check is
cached for one second per device.

## iOS Simulator and devices

Use macOS with full Xcode selected. Simulators need an installed iOS Simulator
runtime; a physical iPhone or iPad must be paired with this Mac, unlocked, and
have Developer Mode on. Install the target app first. The app does not need to
be in the foreground: every call except `press_key` brings it forward.

The XCUITest runner sources are embedded in the binary, so no source checkout is
needed at run time. The first call for a platform builds the runner once with
`xcodebuild build-for-testing` into `~/Library/Caches/moru-artemis/runner`
(override with `ARTEMIS_IOS_RUNNER_CACHE`); later sessions start from the cached
`.xctestrun` with `test-without-building`. A new Xcode version or runner source
change builds a fresh cache entry.

On a device the runner is signed automatically (`-allowProvisioningUpdates`)
with the single development team signed in to Xcode. With several teams, set
`ARTEMIS_IOS_DEVELOPMENT_TEAM` to the 10-character team ID. The device listens
on a random port in 49152–65151, reached through the CoreDevice tunnel, and only
accepts the per-session token. A Simulator runner listens on loopback.

The server keeps one runner session per device, started on the first call, so
several devices can be driven at once. A session ends after
`ARTEMIS_IOS_IDLE_SECS` (default 600) seconds without calls, and the next call
starts a new one. A timed-out tap is never replayed.

The runner skips XCUITest's wait for the app to go idle, which can take seconds
in apps with continuous animation; `snapshot` settles right after an action
(two snapshots 120 ms apart agreeing, at most 0.8 s) and takes a single snapshot
when the screen is already idle. Set `ARTEMIS_IOS_QUIESCENCE=wait` to restore
XCUITest's wait.

Set `ARTEMIS_IOS_TRACE=1` to log one `ios-trace` line per runner request to
stderr: the host round trip (`host_ms`) and the runner's phase timestamps
(`resolve`, `hittable`, `tap`, `focus`, `typeText`, `describe`, `locate`,
`drag`, `tree`, `done`, in ms since the runner parsed the request).

Screenshots use `simctl` or `devicectl`. `launch_app` uses them too, unless the
device already has a live runner session; then the runner activates (or
launches) the app in one request. Use app-authored
accessibility identifiers where possible, for example SwiftUI
`.accessibilityIdentifier("continue")`; system controls may also expose one,
such as an SF Symbol name.
