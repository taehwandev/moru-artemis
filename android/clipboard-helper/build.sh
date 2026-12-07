#!/usr/bin/env bash
# Rebuild assets/moru-clipboard-helper.jar (dex) from ClipboardText.java.
# Needs a JDK (javac) and Android build-tools d8. The helper uses reflection
# only, so no android.jar is required on the compile classpath.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
d8="${D8:-$(ls -d "$sdk"/build-tools/*/d8 2>/dev/null | sort -V | tail -1)}"
if [ -z "$d8" ] || [ ! -x "$d8" ]; then
  echo "d8 not found; set D8 or ANDROID_HOME" >&2
  exit 1
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
javac --release 11 -d "$work/classes" "$here/src/moru/artemis/ClipboardText.java"
"$d8" --min-api 26 --output "$work/helper.jar" "$work/classes/moru/artemis/ClipboardText.class"
cp "$work/helper.jar" "$root/assets/moru-clipboard-helper.jar"
echo "wrote assets/moru-clipboard-helper.jar"
