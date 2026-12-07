//! Device wake/keyguard checks and the "panel off" (screen-off) mode.
//!
//! Panel-off mode keeps the device Awake and asks SurfaceFlinger to power the
//! display panel down (scrcpy `--turn-screen-off` / Android Studio Running
//! Devices style), so screencap, uiautomator and input keep working. The power
//! mode is applied by a tiny dex helper (`assets/moru-panel-helper.jar`, built
//! from `android/panel-helper`) run through `app_process`.

// owner: power package facade; allowed imports: its submodules; forbidden
// imports: crate::mcp, crate::elements; callers/tests: mcp.rs, main.rs;
// verification: cargo test + real-device check.

mod device;
mod guard;
mod panel;
mod state;
mod tool;
mod wakefulness;

pub use guard::PowerGuard;
pub use tool::ScreenOffTool;
