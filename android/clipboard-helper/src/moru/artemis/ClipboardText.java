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
 * owner: on-device clipboard text helper for non-ASCII input; allowed imports:
 * java.lang.reflect, java.nio.charset, java.util; forbidden imports: android.jar
 * compile-time APIs (reflection only); callers/tests: src/adb.rs via app_process;
 * verification: build.sh + real emulator Korean type test.
 */
package moru.artemis;

import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.Base64;

/**
 * Sets the Android primary clipboard to UTF-8 text passed as Base64.
 * Run with: CLASSPATH=<jar> app_process / moru.artemis.ClipboardText set <base64>
 */
public final class ClipboardText {
    private static final String SHELL_PKG = "com.android.shell";

    private ClipboardText() {}

    public static void main(String[] args) {
        if (args.length != 2 || !"set".equals(args[0])) {
            System.out.println("error usage: set <base64>");
            System.exit(2);
        }
        try {
            byte[] decoded = Base64.getDecoder().decode(args[1]);
            String text = new String(decoded, StandardCharsets.UTF_8);
            setPrimaryClip(text);
            System.out.println("ok bytes=" + decoded.length);
        } catch (Throwable t) {
            Throwable cause = t.getCause() != null ? t.getCause() : t;
            System.out.println("error " + cause.getClass().getName() + ": " + cause.getMessage());
            System.exit(1);
        }
    }

    private static void setPrimaryClip(String text) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class).invoke(null, "clipboard");
        if (binder == null) {
            throw new IllegalStateException("clipboard service unavailable");
        }
        Class<?> binderClass = Class.forName("android.os.IBinder");
        Class<?> stub = Class.forName("android.content.IClipboard$Stub");
        Object manager = stub.getMethod("asInterface", binderClass).invoke(null, binder);

        Class<?> clipDataClass = Class.forName("android.content.ClipData");
        Method newPlainText = clipDataClass.getMethod("newPlainText", CharSequence.class, CharSequence.class);
        Object clip = newPlainText.invoke(null, "moru-artemis", text);

        for (Method m : manager.getClass().getMethods()) {
            if (!"setPrimaryClip".equals(m.getName())) {
                continue;
            }
            Class<?>[] params = m.getParameterTypes();
            if (params.length < 2 || !params[0].isAssignableFrom(clipDataClass) || params[1] != String.class) {
                continue;
            }
            if (params.length == 5 && params[2] == String.class && params[3] == int.class && params[4] == int.class) {
                m.invoke(manager, clip, SHELL_PKG, null, 0, 0);
                return;
            }
            if (params.length == 4 && params[2] == String.class && params[3] == int.class) {
                m.invoke(manager, clip, SHELL_PKG, null, 0);
                return;
            }
            if (params.length == 3 && params[2] == int.class) {
                m.invoke(manager, clip, SHELL_PKG, 0);
                return;
            }
            if (params.length == 2) {
                m.invoke(manager, clip, SHELL_PKG);
                return;
            }
        }
        throw new NoSuchMethodException("No supported IClipboard.setPrimaryClip overload found");
    }
}
