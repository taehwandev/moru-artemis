// owner: MCP surface of the screen-off mode (schema + argument handling);
// allowed imports: crate::adb, power::guard, serde_json; forbidden imports:
// crate::mcp, crate::elements; callers/tests: mcp.rs tools/list and
// tools/call, mcp tests; verification: cargo test + real-device MCP run.

use serde_json::{json, Map, Value};

use super::guard::PowerGuard;
use crate::adb::AdbClient;

pub struct ScreenOffTool;

impl ScreenOffTool {
    pub const NAME: &'static str = "screen_off_mode";

    pub fn definition() -> Value {
        json!({
            "name": Self::NAME,
            "description": "Turn only the display panel off (device stays awake, like Android Studio \
                Running Devices / scrcpy --turn-screen-off) or back on. Omit enabled to read status. \
                Other tools keep working with the panel off; a sleeping device is woken first and a \
                locked device returns an error asking for a manual unlock.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "device_serial": { "type": "string", "description": "Target ADB device serial" },
                    "enabled": {
                        "type": "boolean",
                        "description": "true: panel off; false: restore panel; omit: status only"
                    }
                },
                "required": ["device_serial"]
            }
        })
    }

    pub async fn call(
        guard: &PowerGuard,
        adb: &AdbClient,
        args: &Map<String, Value>,
    ) -> Result<Value, String> {
        let serial = args
            .get("device_serial")
            .and_then(Value::as_str)
            .ok_or_else(|| "device_serial must be a string".to_string())?;
        match args.get("enabled") {
            None | Some(Value::Null) => guard.status(adb, serial).await,
            Some(Value::Bool(enabled)) => guard.set_screen_off(adb, serial, *enabled).await,
            Some(_) => Err("enabled must be a boolean".to_string()),
        }
    }
}
