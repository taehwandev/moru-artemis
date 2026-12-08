# iOS Real Device and Simulator Re-run (2026-12-08)

This re-run replaces the physical-iPhone rows of [2026-12-07.md](2026-12-07.md). On 2026-12-07,
`mobile-mcp` and `Appium` were recorded as 0/10 on the iPhone because their real-device setup was
never finished. Here every tool's documented real-device setup was carried out first, then the same
scenario ran for `moru-artemis`, `mobile-mcp` and `Appium` on the iPhone and on the iOS Simulator.
Every number below was measured in this run. Items that were not measured say **not measured**.

## Environment

- Host: macOS on Apple Silicon, Xcode 27.2 (27B52), Node.js from Homebrew.
- Physical iPhone: iPhone 16 Pro Max, iOS 27.3, USB-paired. `xcrun devicectl list devices` listed it
  as `available (paired)` on the first attempt. `devicectl device info lockState` reported
  `passcodeRequired: false` and `unlockedSinceBoot: true`.
- Simulator: iPhone 18 Pro, iOS 27.2.
- App: `app.thdev.moru.mobile` 26.50.4. On the Simulator the app was in its sample tour (the
  `CEO Room` screen with a composer text field and a message scroll view). On the iPhone the app
  was on its live `CEO Room` screen, which shows real data and has the same composer field. The
  benchmark never pressed Send.
- Tool versions:
  - `moru-artemis` 26.50.1 (release build of commit `599a551`)
  - `mobile-mcp` 1.0.21 (`npx -y @mobilenext/mobile-mcp@1.0.21`), with its bundled `mobilecli` 1.0.25
  - `Appium` 4.0.2 with the `xcuitest` driver 13.8.6 (`appium-webdriveragent` 17.2.1)

## Scenario and Judging

Each iteration runs six steps. Each tool ran 10 consecutive iterations after one cold start.

| Step | `moru-artemis` (MCP) | `mobile-mcp` (MCP) | `Appium` (WebDriver HTTP) |
| --- | --- | --- | --- |
| `launch_app` | `launch_app` | `mobile_launch_app` | `mobile: activateApp` |
| `snapshot` | `snapshot` | `mobile_list_elements_on_screen` | `GET /source` |
| `tap` | `tap` `{type: textfield}` | `mobile_click_on_screen_at_coordinates` `{ref}` (the TextField ref from this iteration's snapshot) | find `XCUIElementTypeTextField` + click (both timed) |
| `type` | `type` `{value, clear: true}` | `mobile_type_keys` (it has no clear option) | element clear + send keys (both timed) |
| `assert` | `assert` `text_equals` | another `mobile_list_elements_on_screen`, then read the TextField `value` | `GET` element attribute `value` |
| `scroll` | `scroll` down/up | `mobile_swipe_on_screen` up/down from the middle of the message list | `mobile: swipe` up/down |

- Text typed: `안녕하세요 모루`.
- **Korean exact** means the field value after typing is exactly the expected string. For
  `moru-artemis` and `Appium` (which clear first) that string is `안녕하세요 모루`. For `mobile-mcp`
  (no clear) it is the value read in the previous iteration with `안녕하세요 모루` appended.
- **Korean segment intact** (only for `mobile-mcp`): the new value equals the previous value with
  `안녕하세요 모루` inserted unchanged at any position.
- An iteration **passes** when no step returned an error and the Korean exact check held.
- **Cold start** is from starting the server or session to the first successful app launch. For
  `Appium`, it is the time to create the session.
- All times are client-observed wall-clock milliseconds. The tables show the **mean** of the
  10 iterations. Raw per-iteration values follow each table.
- The tools ran one after another, never at the same time. Order on each target:
  `moru-artemis`, then `mobile-mcp`, then `Appium`.

## Setup (what a user following each README has to do)

### `moru-artemis`

| Target | Step | Time | Manual step |
| --- | --- | ---: | --- |
| both | `cargo build --release` | 6.38 s (incremental; a clean build was **not measured**) | none |
| iPhone | first `launch_app` + `snapshot` with an empty runner cache (`ARTEMIS_IOS_RUNNER_CACHE` set to a new directory): build, auto-sign with Xcode's team, install and start the runner | 11.25 s | none |
| Simulator | same, with an empty cache | 25.48 s | none |

Both runs produced a fresh `.xctestrun` in the new cache directory, which shows the runner was rebuilt.
For the 10-iteration runs below, the runner was already cached.

### `mobile-mcp`

| Target | Step | Time | Result |
| --- | --- | ---: | --- |
| both | `npx -y @mobilenext/mobile-mcp@1.0.21` (first fetch) | 2.94 s | ok |
| iPhone | `mobilecli agent status --device <udid>` | 1.12 s | `Agent is not installed on the device` |
| iPhone | `mobilecli agent install --device <udid>` (the command the 2026-12-07 error message suggests) | 0.39 s | error: `--provisioning-profile is required for real iOS devices` |
| iPhone | `mobilecli agent install --device <udid> --provisioning-profile <Xcode-managed "iOS Team Provisioning Profile: *" that includes this device>` | 10.54 s | `Agent installed successfully` (`com.mobilenext.devicekit-iosUITests.xctrunner` 1.0.25) |
| Simulator | agent install | **not measured** | the agent was already on the Simulator before this run |

Manual steps on the iPhone: find a provisioning profile that covers the device and pass its path.
The mobile-mcp README says only "Device connected over USB and trusted". The `--provisioning-profile`
flag is documented in the `mobilecli` README.

### `Appium` (XCUITest)

| Target | Step | Time | Result |
| --- | --- | ---: | --- |
| both | `npm install -g appium` | 3.43 s | 4.0.2 |
| both | `appium driver install xcuitest` | 3.37 s | 13.8.6 |
| iPhone | new session with the documented automatic signing capabilities (`xcodeOrgId` = Xcode's signed-in team, the same team that `moru-artemis` auto-signing reads; `xcodeSigningId: "Apple Development"`; `updatedWDABundleId`) | 6.3 s | `xcodebuild failed with code 65` |
| iPhone | same, with `showXcodeLog: true` (as the error suggests) | — | Xcode log: `The iOS deployment target 'IPHONEOS_DEPLOYMENT_TARGET' is set to 27.3, but the range of supported deployment target versions is 15.0 to 27.2.x.` The driver derives this target from the device's `platformVersion`. |
| iPhone | same, plus `appium:platformVersion: "27.2"` | 27.55 s | session created (WebDriverAgent built, signed, installed and started) |
| Simulator | first session | **not measured** separately | failed at first (see "Interference" below); the session in the measured run took 25.26 s |

Manual steps on the iPhone: look up the team ID, set three signing capabilities, turn on
`showXcodeLog` to read the real xcodebuild error, and override `platformVersion` to the newest iOS
version that Xcode supports. In this run, the code 65 error came from the deployment target, not
from signing.

### Interference observed between tools

- After the `mobile-mcp` server exited, a `mobilecli daemon start` process stayed running with
  PPID 1 and kept TCP port 8100 open. This happened after each `mobile-mcp` session.
- While that daemon ran, `Appium` failed on the iPhone with
  `The port #8100 is occupied by an other process`. On the Simulator it failed with
  `xcodebuild failed with code 65`, and the log showed WebDriverAgent
  `Unable to start web server on port 8100`. Both worked after the daemon was stopped. In the
  other direction, a WebDriverAgent left running on the Simulator also held port 8100. It was
  stopped before each `mobile-mcp` run.
- The daemon was stopped before every `Appium` run, so the results below do not include this
  conflict.

## Results

### Physical iPhone (iPhone 16 Pro Max, iOS 27.3)

Mean ms over 10 iterations; cold start in ms.

| Tool | Cold start | `launch_app` | `snapshot` | `tap` | `type` | `assert` | `scroll` | 10x pass | Korean exact | Korean segment intact |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: | :---: |
| `moru-artemis` | 320 | 232.7 | 891.8 | 1,224.2 | 4,538.8 | 643.2 | 1,599.7 | 10/10 | 10/10 | n/a (clear + type) |
| `mobile-mcp` | 1,237 | 285.8 | 691.9 | 1,008.4 | 1,547.9 | 685.4 | 597.1 | 5/10 | 8/10 | 8/10 |
| `Appium` (XCUITest) | 1,229 | 132.1 | 2,493.0 | 624.9 | 1,225.8 | 156.3 | 2,644.2 | 10/10 | 10/10 | n/a (clear + type) |

#### `moru-artemis` raw, real, ms

- `launch_app`: `[207.2, 275.2, 236.7, 235.2, 211.2, 216.1, 220.8, 238.8, 245.8, 240.2]`
- `snapshot`: `[3130.5, 549.8, 866.9, 520.1, 528.2, 551.8, 827.8, 532.8, 836.6, 573.1]`
- `tap`: `[845.8, 1403.7, 1105.5, 1358.9, 1310.3, 1308.8, 1020.5, 1364.2, 1136.1, 1388.7]`
- `type`: `[2793.9, 4793.1, 4532.9, 4566.6, 4559.5, 4610.8, 4629.9, 4444.8, 4713.5, 5742.5]`
- `assert`: `[561.9, 637.6, 597.6, 584.3, 615.2, 615.0, 664.1, 672.5, 651.3, 832.5]`
- `scroll`: `[1804.3, 1228.2, 1795.9, 1581.3, 1599.1, 1316.0, 1801.9, 1220.1, 1836.0, 1814.5]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`

#### `mobile-mcp` raw, real, ms

- `launch_app`: `[157.0, 179.2, 161.9, 172.4, 395.7, 147.0, 146.9, 1150.5, 175.4, 171.8]`
- `snapshot`: `[659.4, 719.5, 703.9, 685.9, 705.1, 685.3, 691.3, 709.7, 677.3, 681.0]`
- `tap`: `[1121.8, 710.3, 1174.1, 656.0, 1154.2, 1115.5, 1167.4, 1130.7, 1158.5, 695.2]`
- `type`: `[1552.4, 1566.4, 1554.9, 1571.0, 1570.2, 1530.8, 1527.6, 1560.8, 1499.1, 1545.3]`
- `assert`: `[622.2, 718.5, 626.9, 708.7, 741.3, 684.8, 707.5, 660.0, 718.0, 666.5]`
- `scroll`: `[594.9, 604.4, 587.0, 606.5, 597.9, 594.2, 609.5, 604.5, 581.0, 591.2]`
- pass per iteration: `[1, 0, 1, 0, 1, 1, 1, 0, 0, 0]`
  - iter 2 `tap`: "ref @e60 not found on current screen; refs come from the latest 'dump ui'"
  - iter 4 `tap`: "ref @e63 not found on current screen; refs come from the latest 'dump ui'"
  - iter 8 `assert`: 'value None != previous + KR'
  - iter 9 `assert`: "value '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루' != previous + KR"
  - iter 10 `tap`: "ref @e57 not found on current screen; refs come from the latest 'dump ui'"
- field value before iteration 1: `'안녕하세요 모루'`
- observed field value per iteration: `['안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', None, '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루']`

#### `Appium` (XCUITest) raw, real, ms

- `launch_app`: `[85.3, 103.5, 150.0, 123.2, 142.3, 136.9, 162.0, 142.2, 143.5, 132.6]`
- `snapshot`: `[1763.1, 2735.4, 1766.7, 2724.7, 1848.3, 2710.1, 2174.6, 3590.3, 2141.4, 3475.5]`
- `tap`: `[663.9, 621.5, 490.3, 602.9, 548.9, 603.4, 668.6, 705.6, 677.7, 665.8]`
- `type`: `[1179.9, 1212.8, 1243.3, 1223.0, 1206.3, 1214.7, 1295.4, 1218.6, 1210.5, 1253.4]`
- `assert`: `[142.0, 141.9, 165.0, 157.1, 167.4, 159.9, 161.1, 164.1, 157.4, 147.0]`
- `scroll`: `[2668.3, 2647.1, 2623.8, 2600.0, 2634.7, 2658.2, 2636.7, 2627.8, 2657.3, 2688.3]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`

### iOS Simulator (iPhone 18 Pro, iOS 27.2)

Mean ms over 10 iterations; cold start in ms.

| Tool | Cold start | `launch_app` | `snapshot` | `tap` | `type` | `assert` | `scroll` | 10x pass | Korean exact | Korean segment intact |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: | :---: |
| `moru-artemis` | 991 | 257.0 | 1,911.5 | 657.5 | 2,880.8 | 183.3 | 733.4 | 10/10 | 10/10 | n/a (clear + type) |
| `mobile-mcp` | 1,107 | 247.4 | 398.1 | 788.9 | 1,646.6 | 387.4 | 548.7 | 8/10 | 8/10 | 8/10 |
| `Appium` (XCUITest) | 25,260 | 68.8 | 1,801.4 | 713.5 | 937.2 | 87.0 | 900.4 | 10/10 | 10/10 | n/a (clear + type) |

#### `moru-artemis` raw, sim, ms

- `launch_app`: `[280.9, 360.3, 235.0, 254.2, 236.8, 223.9, 253.0, 267.0, 211.4, 247.6]`
- `snapshot`: `[11231.4, 510.5, 910.8, 919.9, 916.8, 950.0, 926.8, 915.1, 918.4, 914.9]`
- `tap`: `[833.6, 591.5, 643.3, 598.6, 602.2, 844.4, 646.1, 603.4, 608.0, 603.8]`
- `type`: `[3840.6, 2763.3, 2772.3, 2786.9, 2794.5, 2778.8, 2768.8, 2800.2, 2738.6, 2764.2]`
- `assert`: `[184.9, 172.7, 191.2, 185.4, 180.2, 201.1, 173.2, 179.8, 185.1, 179.8]`
- `scroll`: `[635.7, 743.8, 759.6, 738.5, 740.7, 771.8, 731.9, 738.3, 738.6, 735.5]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`

#### `mobile-mcp` raw, sim, ms

- `launch_app`: `[142.7, 173.4, 161.5, 149.0, 186.4, 301.4, 326.3, 335.6, 285.8, 412.3]`
- `snapshot`: `[258.4, 295.6, 301.7, 332.2, 311.9, 490.6, 519.5, 442.2, 511.9, 517.2]`
- `tap`: `[615.6, 727.7, 643.9, 880.4, 698.7, 919.6, 862.3, 887.1, 874.4, 779.0]`
- `type`: `[2415.7, 1502.9, 1526.1, 1504.5, 1629.5, 1573.3, 1571.0, 1593.6, 1582.9, 1566.2]`
- `assert`: `[335.1, 299.1, 321.3, 317.1, 373.1, 516.4, 437.7, 426.2, 444.5, 404.0]`
- `scroll`: `[510.7, 482.6, 477.3, 481.6, 499.0, 579.7, 614.3, 592.2, 614.4, 635.5]`
- pass per iteration: `[1, 0, 1, 0, 1, 1, 1, 1, 1, 1]`
  - iter 2 `assert`: "value '안녕하세요 모루 안녕하세요 모루' != previous + KR"
  - iter 4 `assert`: "value '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루' != previous + KR"
- field value before iteration 1: `''`
- observed field value per iteration: `['안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루', '안녕하세요 모루 안녕하세요 모루안녕하세요 모루 안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루안녕하세요 모루']`

#### `Appium` (XCUITest) raw, sim, ms

- `launch_app`: `[79.3, 92.2, 47.2, 66.1, 58.8, 190.5, 26.1, 53.1, 15.0, 59.8]`
- `snapshot`: `[2015.9, 2958.3, 2008.6, 1965.6, 2154.6, 1930.4, 1192.4, 1397.9, 1027.0, 1363.8]`
- `tap`: `[596.0, 615.5, 603.8, 1032.9, 525.8, 575.3, 928.5, 456.9, 900.0, 900.1]`
- `type`: `[921.4, 1295.4, 910.0, 886.5, 891.9, 1129.4, 818.6, 842.4, 833.7, 843.0]`
- `assert`: `[84.8, 81.9, 70.8, 159.4, 161.1, 62.6, 65.0, 61.6, 56.8, 65.9]`
- `scroll`: `[2653.5, 504.7, 969.8, 494.5, 1008.3, 487.5, 963.5, 483.2, 968.2, 471.1]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`

### Notes on the runs above

- The first `snapshot` of each `moru-artemis` run includes starting the cached runner on the
  device (3,130.5 ms on the iPhone and 11,231.4 ms on the Simulator). The means include those
  values.
- `mobile-mcp` on the iPhone: three `tap` calls failed with `ref @eN not found on current screen`,
  even though the ref came from the snapshot taken just before. In iteration 8, the follow-up
  snapshot had no TextField value, so the value could not be read. Iteration 9 then had no
  previous value to compare against, and it is counted as a failure. Its observed value is 10
  copies of the text, which matches an exact append. In all 9 iterations where the value could be
  read, the typed text was appended exactly.
- `mobile-mcp` on the Simulator: in iterations 2 and 4, an extra space appeared before the typed
  text (`'안녕하세요 모루 안녕하세요 모루'`).
- `Appium` on the Simulator: the setup step did not find the "Try a sample tour" button. The
  composer TextField was found in all 10 iterations.
- `Appium` `tap` includes finding the element. Its `type` includes clearing the field.
  `moru-artemis` `type` also clears first (`clear: true`). `mobile-mcp` `type` does not clear.

### Earlier `mobile-mcp` runs (same actions, re-judged with the rule above)

These runs used the same tool calls. They were left out of the tables above for the reasons
listed. Each is shown here re-judged per iteration. Marks: `E` = exact append, `M` = text inserted
intact in the middle of the existing text, `X` = neither, `?` = no previous value.

| Run | Start value of the field | Pass | Per-iteration marks | Mean `tap` | Mean `type` | Why it is not in the main table |
| --- | --- | :---: | --- | ---: | ---: | --- |
| iPhone, run 1 | `'안녕하세요 모루'` (same as the main run) | 1/10 | `EMMMMMMMXM` | 1,089.3 | 1,542.7 | The pass rule at the time compared against an expected string built from the start value. Two `tap` ref errors (iterations 4 and 8). |
| Simulator, run 1 | unknown (the first read found no TextField) | 2/10 | `?EEMMMMMMM` | 682.1 | 1,531.6 | The start value was not read. The field already held text. |
| Simulator, run 2 | long leftover text | 0/10 | `MMMMMMMMMM` | 675.0 | 1,499.4 | The field started with leftover text from run 1. |

A fourth Simulator run was thrown out completely. Its setup step never opened the sample tour (the
snapshot showed the app switcher), so no iteration found a TextField.

On the iPhone, the same tool and the same start value gave mid-text insertion in 8 of 10
iterations in run 1, and in 0 of 10 iterations in the main run.

### Side observation (`moru-artemis`)

`type` with `value: ""` and `clear: true` returned `typed: true` but left the existing text in the
field. The pre-run clearing step used `Appium` element clear instead.

Re-check later the same day (see "After optimization"). On each target, `type` with
`value: ""` and `clear: true` ran 5 times on a field that held `안녕하세요 모루` (8 characters) or 10
copies of it (80 characters), with and without a target:

| Build | Simulator | iPhone | Value returned and read back afterwards |
| --- | :---: | :---: | --- |
| `588cd88` (before the changes) | 5/5 emptied | 5/5 emptied | `Message Secretary`, the field's placeholder |
| `f1d8718` | 5/5 emptied | 5/5 emptied | `""` |

A Simulator screenshot after the `f1d8718` run showed only the placeholder in the composer. The
original failure did not reproduce with either build. The call that produced it was not saved,
so its cause was not found. At `588cd88` an emptied field reported its placeholder as its value.
Since `8317e5c`, a placeholder is reported as `""`.

## Not Measured

- Clean (from-scratch) `cargo build --release` time.
- First-time `mobile-mcp` agent install on the Simulator. The agent was already installed.
- First-time WebDriverAgent build for `Appium` on the Simulator, as its own number.
- Whether the iPhone's developer-app trust prompt would appear for a team that has never been
  trusted. It did not appear in this run.
- Any target other than the two above. Android was not re-run.

## Cleanup

These were installed or created by this run and then removed:

- the global npm package `appium` 4.0.2 and `~/.appium` (the `xcuitest` driver)
- the npx cache entry for `@mobilenext/mobile-mcp@1.0.21`
- on the iPhone: `com.mobilenext.devicekit-iosUITests.xctrunner` (Device Kit 1.0.25) and
  `dev.bench.WebDriverAgentRunner.xctrunner`
- the WebDriverAgent DerivedData folder created during this run
- leftover `mobilecli daemon` processes and the Appium server process
- the temporary `moru-artemis` runner caches used for the empty-cache setup measurement

These were left in place because they were there before this run: the WebDriverAgent and Device
Kit runners on the Simulator, `~/.mobilecli`, `moru-artemis`'s own runner on the iPhone, and the
Moru app.

## Takeaways (from the numbers above only)

1. Setup: on the iPhone, `moru-artemis` needed no manual step (11.25 s from an empty cache).
   `mobile-mcp` needed one: passing a provisioning profile (agent install took 10.54 s). `Appium`
   needed four: the team ID, the signing capabilities, `showXcodeLog`, and overriding
   `platformVersion` to 27.2 (the session took 27.55 s once these were set).
2. Reliability: on the iPhone, `moru-artemis` and `Appium` passed 10/10 with exact Korean text, and
   `mobile-mcp` passed 5/10. On the Simulator, `moru-artemis` and `Appium` passed 10/10 and
   `mobile-mcp` passed 8/10. Across `mobile-mcp`'s iPhone runs, where the typed text landed in an
   existing value was not consistent.
3. Speed: `moru-artemis` had the slowest `type` on both targets (mean 4,538.8 ms on the iPhone and
   2,880.8 ms on the Simulator, clear included). `Appium` was fastest (1,225.8 ms and 937.2 ms,
   clear included). On the iPhone, `moru-artemis`'s mean `tap` (1,224.2 ms) was also the slowest
   of the three.

## After optimization (same day, same devices and harness)

The `moru-artemis` rows above were re-run after the iOS changes in commits `59b11c4` through
`285a005` (release build of `285a005`; the crate version is still 26.50.1). The last fix,
`09d6570`, was checked with one more run per target (see "Final code"). The scenario, the
benchmark script, the devices, the app and its screens are the same as above. `mobile-mcp` and
`Appium` were **not** re-run; comparisons below use their rows in "Results".

### Where the time went (`ARTEMIS_IOS_TRACE=1`)

`ARTEMIS_IOS_TRACE` (added in `59b11c4`) logs the host round trip and the runner's phase
timestamps for each runner request. One traced iteration per target (the third of three), in ms.
Phase values are milliseconds since the runner parsed the request.

| Target | Step | Client | Runner phases, before | Client | Runner phases, after |
| --- | --- | ---: | --- | ---: | --- |
| Simulator | `tap` | 695.4 | resolve 32.7, hittable 196.6, tap 610.3, done 695.0 | 359.2 | resolve 32.6, hittable 76.1, tap 358.3, done 358.3 |
| Simulator | `type` | 2,778.9 | resolve 38.2, hittable 232.0, tap 674.3, focus 1,312.0, clear 2,279.1, typeText 2,694.8, done 2,778.4 | 561.2 | clear 286.2, typeText 532.4, done 560.6 |
| Simulator | `assert` | 178.8 | done 178.3 | 56.1 | resolve 34.0, describe 55.6 |
| Simulator | `scroll` | 970.9 | done 965.1 | 749.5 | locate 79.8, drag 749.0 |
| iPhone | `tap` | 1,299.5 | resolve 73.7, hittable 344.8, tap 1,211.8, done 1,297.3 | 599.1 | resolve 94.1, hittable 308.8, tap 592.1 |
| iPhone | `type` | 4,629.1 | resolve 116.3, hittable 644.8, tap 1,371.3, focus 2,101.5, clear 3,913.3, typeText 4,440.3, done 4,626.5 | 908.3 | clear 469.6, typeText 726.7, done 902.0 |
| iPhone | `assert` | 661.1 | done 659.6 | 222.0 | resolve 114.6, describe 216.8 |
| iPhone | `scroll` | 1,790.0 | done 1,787.0 | 818.3 | locate 196.5, drag 815.0 |

Across all 164 traced requests that reused a running runner, client time minus the runner's `done`
was 0.3–19.2 ms. That gap covers the MCP server, JSON and TCP (the CoreDevice tunnel on the iPhone). The rest of the time was spent inside
XCUITest calls in the runner.

Single-call probes in the runner (two runs per target, ms):

| Call | Simulator | iPhone |
| --- | ---: | ---: |
| public `XCUICoordinate.tap()` on an element | 444–477 | 648–669 |
| one synthesized touch (`_XCT_synthesizeEvent:completion:`) | 282–314 | 277–288 |
| public `typeText` of 8 deletes + `안녕하세요 모루` | 529–538 | 642–668 |
| one synthesized text event, same keys, 240 chars/s | 280 | 284–286 |
| one synthesized text event, 1 character | 217–218 | 222–223 |
| keyboard Clear key (HID 0x07/0x9C) | 235–610 | 228–230 |
| `hasKeyboardFocus` predicate over all descendants (1 s wait) | 1,051–1,066 | 1,207–1,216 |
| one element attribute (`frame`, `isHittable`, `value`, focus) | 19–50 | 42–110 |
| public drag `press(forDuration:thenDragTo:)` | 871–887 | 1,380–1,390 |

In every synthesized-text probe, the field value afterwards was exactly `안녕하세요 모루`.

### What changed

| Commit | Change |
| --- | --- |
| `59b11c4` | `ARTEMIS_IOS_TRACE` per-phase timings |
| `beb819f` | tap is one synthesized touch at the already-read frame. The public tap is the fallback when a private selector is missing or the app is not in portrait. The last `isHittable`/frame result is kept instead of being read again, and the 80 ms sleep after a tap was removed. |
| `4b4280a`, `8317e5c` | type: a located text input polls its own `hasKeyboardFocus`. Deletes and text go out as one synthesized text event at 240 chars/s. With `clear`, a value that does not match is cleared from the trailing edge and retyped. A placeholder counts as empty. |
| `15d753f` | scroll is one synthesized drag (0.05 s press, 0.3 s travel) over the on-screen part of the largest scroll container |
| `d2b68f9`, `b202abf` | `launch_app` sends `activate` through a live runner session instead of spawning `simctl`/`devicectl`. `activate()` is always called, because `app.state` still reported `runningForeground` after the Home button. |
| `8a8ceba` | `wait`/`assert` describe the element from one snapshot instead of six property reads |
| `17ba427` | type with `clear` on a located text input that already has keyboard focus: no second tap; the keyboard Clear key empties the field |
| `b7171f9` | type without a target finds the focused field in one app snapshot instead of a predicate query |
| `285a005` | `assert` skips the `isHittable` query. `wait` still returns `hittable`. |
| `09d6570` | A synthesized event that was sent and failed returns an error instead of being replayed through the public API. A field found in the app snapshot must report focus itself before it is used. |

### Results after optimization

Mean ms over 10 iterations; cold start in ms. "Before" is the `moru-artemis` row in "Results".

| Target | Run | Cold start | `launch_app` | `snapshot` | `tap` | `type` | `assert` | `scroll` | 10x pass | Korean exact |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| iPhone | before | 320 | 232.7 | 891.8 | 1,224.2 | 4,538.8 | 643.2 | 1,599.7 | 10/10 | 10/10 |
| iPhone | after, run 1 | 214 | 68.2 | 1,703.8 | 824.4 | 868.8 | 192.1 | 781.1 | 9/10 | 10/10 |
| iPhone | after, run 2 | 239 | 69.3 | 1,126.1 | 522.9 | 871.0 | 190.3 | 781.9 | 10/10 | 10/10 |
| Simulator | before | 991 | 257.0 | 1,911.5 | 657.5 | 2,880.8 | 183.3 | 733.4 | 10/10 | 10/10 |
| Simulator | after | 664 | 28.7 | 1,936.8 | 365.8 | 562.8 | 56.2 | 751.1 | 10/10 | 10/10 |

`snapshot` without iteration 1 (iteration 1 starts the runner): iPhone 643.0 before, 906.8
(run 1) and 903.4 (run 2) after; Simulator 875.9 before, 915.4 after.

#### `moru-artemis` raw after optimization, real, run 2, ms

- `launch_app`: `[197.2, 56.6, 50.8, 67.8, 54.0, 50.0, 43.5, 55.0, 66.2, 52.3]`
- `snapshot`: `[3130.5, 1070.5, 871.7, 861.9, 825.0, 1129.9, 840.9, 814.9, 841.0, 875.0]`
- `tap`: `[562.1, 486.3, 530.8, 498.5, 525.0, 499.7, 527.1, 500.0, 538.6, 561.3]`
- `type`: `[906.4, 828.8, 902.6, 868.8, 873.8, 864.2, 876.0, 846.2, 873.0, 870.7]`
- `assert`: `[232.2, 175.0, 196.1, 173.3, 200.3, 201.5, 162.2, 148.8, 203.8, 209.6]`
- `scroll`: `[792.3, 768.8, 795.2, 759.9, 805.0, 749.9, 793.7, 746.9, 814.0, 793.6]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`

#### `moru-artemis` raw after optimization, real, run 1, ms

- `launch_app`: `[193.7, 43.9, 44.1, 60.6, 65.9, 57.6, 56.9, 48.8, 53.6, 56.8]`
- `snapshot`: `[8876.7, 1097.0, 817.7, 854.9, 828.1, 820.5, 1157.9, 850.5, 893.3, 841.3]`
- `tap`: `[3519.2, 488.2, 547.2, 496.2, 519.4, 514.2, 540.5, 529.1, 581.3, 508.1]`
- `type`: `[1019.2, 847.8, 879.1, 867.6, 861.3, 847.4, 843.7, 831.3, 861.3, 828.9]`
- `assert`: `[197.3, 191.2, 214.3, 154.4, 206.2, 199.2, 200.9, 165.2, 202.2, 190.4]`
- `scroll`: `[786.7, 774.4, 779.1, 770.7, 786.8, 762.9, 798.4, 788.2, 785.9, 777.7]`
- pass per iteration: `[0, 1, 1, 1, 1, 1, 1, 1, 1, 1]`
  - iter 1 `snapshot`: `XCUITest runner connection failed (Connection reset by peer (os error 54))`.
    This was the first session after the runner was rebuilt for `285a005`. The runner's xcodebuild
    log shows its test started and passed 0.037 s later. The next call (`tap`, 3,519.2 ms)
    started a new runner, and every later step passed. The cause was not found. Run 2, with the
    cached runner, passed 10/10.

#### `moru-artemis` raw after optimization, sim, ms

- `launch_app`: `[206.7, 7.2, 9.6, 8.5, 8.6, 12.2, 8.1, 8.2, 9.8, 8.1]`
- `snapshot`: `[11128.7, 918.2, 906.6, 916.2, 907.3, 916.8, 908.6, 914.6, 926.3, 924.3]`
- `tap`: `[369.1, 365.4, 368.6, 364.8, 367.2, 364.7, 362.3, 365.0, 367.7, 363.0]`
- `type`: `[586.1, 562.2, 553.6, 566.0, 562.2, 559.3, 562.6, 560.5, 558.8, 557.1]`
- `assert`: `[58.2, 57.2, 58.4, 55.1, 54.6, 55.0, 55.1, 54.3, 56.2, 58.2]`
- `scroll`: `[761.6, 750.9, 751.7, 749.1, 750.1, 747.8, 749.5, 749.4, 751.6, 749.9]`
- pass per iteration: `[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]`
- Iteration 1 `snapshot` includes building the runner for `285a005`. No Simulator session ran
  between that source change and this run. An earlier run of `b7171f9` with a cached runner
  measured 5,474 ms for the same step.

#### Final code (`09d6570`)

`09d6570` changes only failure handling and the no-target type lookup, which the scenario does
not use. After it, the same scenario ran once more on each target:

| Target | `launch_app` | `snapshot` | `tap` | `type` | `assert` | `scroll` | 10x pass | Korean exact |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| iPhone | 70.0 | 1,744.6 | 507.9 | 865.5 | 173.5 | 770.4 | 10/10 | 10/10 |
| Simulator | 29.0 | 1,353.6 | 383.0 | 568.5 | 57.0 | 752.7 | 10/10 | 10/10 |

On the iPhone, iteration 1's `snapshot` (9,547.8 ms) includes rebuilding the runner. On the
Simulator it took 5,498.4 ms, with the runner already built. Without iteration 1, `snapshot`
averaged 877.6 ms on the iPhone and 893.1 ms on the Simulator.

### Checks beyond the scenario

- Type variants (tap then clear, append, type without a target with clear, clear to `""`, restore):
  6/6 on both targets. On a relaunched Simulator composer that started without focus: clear on an
  empty field, append, and clear on a focused field passed 4/4.
- Scroll: full snapshots before and after each `scroll` differed for `down` and `up` on both
  targets. Each pair that did not differ was at the edge of the content.
- `launch_app` after the Home button brought the app to the front on both targets (screenshots
  via `simctl`/`devicectl`). It took 18 ms on the Simulator and 102 ms on the iPhone.
- `wait` results still include `hittable`; `assert` results do not.

### What is left, and why

- **Synthesized event floor.** One synthesized touch took 277–314 ms, and one synthesized
  1-character text event took 217–223 ms, on both targets. `WebDriverAgent` and the
  `mobile-mcp` device agent (`devicekit-ios`) send events through the same
  `_XCT_synthesizeEvent:completion:` call. No lower-latency input path for an XCUITest runner
  was found; whether one exists was not established.
- **Accessibility queries.** Each element attribute read cost 19–50 ms on the Simulator and
  42–110 ms on the iPhone. `tap` still makes a lookup, an `isHittable` check and, right after an
  action, a frame-stability check before the touch. The stability check was kept because an
  element can still be moving right after an action.
- **`snapshot` after an action.** Traced `snapshot` calls fell into two groups. The fast group
  took 77–98 ms on the Simulator and 145–187 ms on the iPhone. The slow group took 294–1,133 ms
  and 465–883 ms. In the scenario, `snapshot` runs within 0.8 s of the
  scroll, so the runner waits until two snapshots 120 ms apart agree, for at most 0.8 s. On the
  Simulator, a trace of that wait showed element frames still changing between snapshots. This wait was kept on
  purpose; removing it would report a screen that is still moving. With `launch_app` now ~55 ms on
  the iPhone instead of ~230 ms, `snapshot` starts sooner after the scroll. On the iPhone,
  the mean of `scroll` + `launch_app` + `snapshot` over iterations 2–10 went from 2,456 ms before
  to 1,739 ms after (run 2).
- **`scroll` versus `mobile-mcp`.** The synthesized drag has a 0.05 s press plus 0.3 s of finger
  travel. A shorter travel would be faster, but it changes the fling. How far the content moves
  compared with the old public drag was not measured (the Simulator list was at its content
  edge after about 50 points in both variants).
- **Runner start.** The first runner request in a session took 3.1 s on the iPhone and
  5.5 s on the Simulator with a cached build (`xcodebuild test-without-building`). How that time
  splits inside xcodebuild was not measured.
- **Simulator `scroll`.** It did not improve against the benchmark baseline (733.4 → 751.1 ms).
  Traced runs in the same session before the change measured 948–990 ms.

### Not measured in this re-run

- `mobile-mcp` and `Appium` (not re-run).
- Landscape apps. The synthesized path runs only when the app reports portrait. Other
  orientations use the public API, and that fallback was not exercised.
- A synthesized event that the daemon rejects (the `failed` path in `09d6570`). It never
  happened in these runs and was not forced.
- Type with `clear` into a field that has text but no keyboard focus. The composer draft was empty
  after a relaunch, so this case was not reproduced.
