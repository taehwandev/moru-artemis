/*
 * Copyright 2026 the moru-artemis contributors
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 *
 * The technique (SurfaceControl.setDisplayPowerMode on physical display
 * tokens, with DisplayControl from services.jar on Android 14+) follows the
 * approach used by scrcpy (https://github.com/Genymobile/scrcpy, Apache-2.0,
 * Copyright Genymobile/Romain Vimont). This file is an independent
 * reflection-only implementation; see NOTICE.
 *
 * owner: on-device display panel power helper; allowed imports: java.lang.reflect,
 * java.util; forbidden imports: android.jar compile-time APIs (reflection only);
 * callers/tests: src/power/panel.rs via app_process; verification: build.sh +
 * real-device screen_off_mode run.
 */
package moru.artemis;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.List;

/**
 * Turns only the physical display panel off or back on while the device stays
 * awake. Run with: CLASSPATH=<jar> app_process / moru.artemis.PanelPower off|on
 *
 * The power mode lives in SurfaceFlinger, so the system keeps composing frames
 * (screencap, uiautomator and input keep working). Any later system display
 * state change (sleep, wake) resets the panel to the system-requested mode.
 */
public final class PanelPower {
    private static final int POWER_MODE_OFF = 0;
    private static final int POWER_MODE_NORMAL = 2;

    private PanelPower() {}

    public static void main(String[] args) {
        if (args.length != 1 || !("off".equals(args[0]) || "on".equals(args[0]))) {
            System.out.println("error usage: off|on");
            System.exit(2);
        }
        int mode = "off".equals(args[0]) ? POWER_MODE_OFF : POWER_MODE_NORMAL;
        try {
            Class<?> surfaceControl = Class.forName("android.view.SurfaceControl");
            Class<?> binderClass = Class.forName("android.os.IBinder");
            Method setMode = surfaceControl.getMethod("setDisplayPowerMode", binderClass, int.class);
            List<Object> tokens = physicalDisplayTokens(surfaceControl);
            if (tokens.isEmpty()) {
                System.out.println("error no physical display token");
                System.exit(1);
            }
            for (Object token : tokens) {
                setMode.invoke(null, token, mode);
            }
            System.out.println("ok " + args[0] + " displays=" + tokens.size());
        } catch (Throwable t) {
            Throwable cause = t.getCause() != null ? t.getCause() : t;
            System.out.println("error " + cause.getClass().getName() + ": " + cause.getMessage());
            System.exit(1);
        }
    }

    private static int sdkInt() throws Exception {
        Class<?> props = Class.forName("android.os.SystemProperties");
        String value = (String) props.getMethod("get", String.class).invoke(null, "ro.build.version.sdk");
        return Integer.parseInt(value.trim());
    }

    private static List<Object> physicalDisplayTokens(Class<?> surfaceControl) throws Exception {
        List<Object> tokens = new ArrayList<>();
        int sdk = sdkInt();
        if (sdk >= 34) {
            // Android 14+: physical display ids/tokens moved to DisplayControl in services.jar.
            Class<?> loaderFactory = Class.forName("com.android.internal.os.ClassLoaderFactory");
            Method create = loaderFactory.getDeclaredMethod("createClassLoader", String.class,
                    String.class, String.class, ClassLoader.class, int.class, boolean.class,
                    String.class);
            ClassLoader loader = (ClassLoader) create.invoke(null, "/system/framework/services.jar",
                    null, null, ClassLoader.getSystemClassLoader(), 0, true, null);
            Class<?> displayControl = loader.loadClass("com.android.server.display.DisplayControl");
            Method loadLibrary = Runtime.class.getDeclaredMethod("loadLibrary0", Class.class, String.class);
            loadLibrary.setAccessible(true);
            loadLibrary.invoke(Runtime.getRuntime(), displayControl, "android_servers");
            long[] ids = (long[]) displayControl.getMethod("getPhysicalDisplayIds").invoke(null);
            Method token = displayControl.getMethod("getPhysicalDisplayToken", long.class);
            for (long id : ids) {
                Object t = token.invoke(null, id);
                if (t != null) {
                    tokens.add(t);
                }
            }
        } else if (sdk >= 29) {
            Object t = surfaceControl.getMethod("getInternalDisplayToken").invoke(null);
            if (t != null) {
                tokens.add(t);
            }
        } else {
            Object t = surfaceControl.getMethod("getBuiltInDisplay", int.class).invoke(null, 0);
            if (t != null) {
                tokens.add(t);
            }
        }
        return tokens;
    }
}
