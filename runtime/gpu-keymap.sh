#!/bin/bash
# Gives the GPU display the key numbering the browser side sends.
#
# The host injects a key as its Linux evdev number plus 8. This X server has no input
# devices and does not look for any, and such an Xorg starts with its older numbering.
# Letters, digits and the left modifiers sit on the same numbers in both; the arrow keys,
# Home, End, the page keys, Insert, Delete, the keypad's Enter and divide, right Ctrl,
# AltGr and the Meta keys do not, and arrive as other keys or as none.
#
# Run against a ready display, before any client reads the key map.
set -euo pipefail
setxkbmap -rules evdev -model pc105 -layout us
# One key of each group that differs: evdev 103, 111, 97, 100 and 125, each plus 8.
map=$(xmodmap -pke)
for key in '111 = Up' '119 = Delete' '105 = Control_R' '108 = Alt_R' '133 = Super_L'; do
  grep "^keycode $key " <<<"$map" >/dev/null || { echo "GPU display key map: no keycode $key" >&2; exit 1; }
done
