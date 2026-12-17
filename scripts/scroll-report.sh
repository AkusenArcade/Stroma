#!/usr/bin/env bash
# Mouse wheel report for Bioma / Stroma support.
#
# Collects what the wheel actually sends, the session it runs in and the
# settings that change scrolling, then records a few seconds of wheel
# events. Writes everything to one text file to send back.
#
# Nothing personal is read: only input devices, package versions and the
# scrolling lines of the compositor configs. Keys are never recorded.
# The recording step asks for sudo (libinput reads /dev/input directly).

set -u
out="$HOME/scroll-report-$(date +%Y%m%d-%H%M%S).txt"
exec 3>"$out"
say() { printf '%s\n' "$*" >&3; }
section() { printf '\n===== %s =====\n' "$*" >&3; }
run() { printf '$ %s\n' "$*" >&3; "$@" >&3 2>&1 || printf '(exit %s)\n' "$?" >&3; }

echo "Writing the report to $out"

section "System"
say "date: $(date -Is)"
say "kernel: $(uname -r)"
[ -r /etc/os-release ] && say "distro: $(. /etc/os-release; echo "$PRETTY_NAME")"

section "Session"
for v in XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE WAYLAND_DISPLAY DISPLAY; do
    say "$v=${!v:-}"
done
for c in stroma niri Hyprland umbriel genoma; do
    pgrep -x "$c" >/dev/null 2>&1 && say "running: $c"
done

section "Versions"
if command -v pacman >/dev/null; then
    pacman -Q stroma bioma-shell genoma niri hyprland umbriel libinput 2>/dev/null >&3
fi
command -v libinput >/dev/null && say "libinput: $(libinput --version 2>/dev/null)"

section "Mice (kernel)"
# REL bitmask bit 11 is REL_WHEEL_HI_RES: the wheel reports fractions of
# a notch (120 per notch), which some mice do in very fine steps.
awk -v RS= '/Handlers=[^\n]*mouse/' /proc/bus/input/devices | while IFS= read -r line; do
    case "$line" in
        N:*|H:*|I:*) say "$line" ;;
        B:\ REL=*)
            say "$line"
            rel=${line#B: REL=}
            if (( (16#${rel##* } >> 11) & 1 )); then say "   -> high-resolution wheel (REL_WHEEL_HI_RES)"; else say "   -> classic wheel only"; fi
            ;;
        "") say "" ;;
    esac
done

section "Mice (udev)"
for ev in $(awk -v RS= '/Handlers=[^\n]*mouse/' /proc/bus/input/devices | grep -o 'event[0-9]*'); do
    say "/dev/input/$ev"
    udevadm info -q property -n "/dev/input/$ev" 2>/dev/null \
        | grep -E '^(NAME|ID_VENDOR|ID_MODEL|ID_VENDOR_ID|ID_MODEL_ID|ID_BUS|ID_INPUT_MOUSE|MOUSE_|LIBINPUT_)' >&3
    say ""
done

section "Kernel drivers"
lsmod 2>/dev/null | grep -E '^hid_' >&3

section "Settings that change scrolling"
for f in /etc/libinput/local-overrides.quirks /etc/udev/hwdb.d/*.hwdb; do
    [ -r "$f" ] && { say "--- $f"; cat "$f" >&3; }
done
stroma_cfg="${XDG_CONFIG_HOME:-$HOME/.config}/stroma/config.toml"
if [ -r "$stroma_cfg" ]; then
    say "--- Stroma: [input] sections of $stroma_cfg"
    awk '/^\[/{p = ($0 ~ /^\[input/)} p' "$stroma_cfg" >&3
fi
for f in "${XDG_CONFIG_HOME:-$HOME/.config}"/niri/*.kdl; do
    [ -r "$f" ] && grep -nE 'scroll|accel' "$f" | sed "s|^|$f:|" >&3
done
for f in "${XDG_CONFIG_HOME:-$HOME/.config}"/hypr/*.conf; do
    [ -r "$f" ] && grep -nE 'scroll|accel|sensitivity' "$f" | sed "s|^|$f:|" >&3
done
for f in "${XDG_CONFIG_HOME:-$HOME/.config}"/umbriel/*; do
    [ -r "$f" ] && [ -f "$f" ] && grep -nE 'scroll|accel' "$f" | sed "s|^|$f:|" >&3
done
say "GDK_BACKEND=${GDK_BACKEND:-} QT_QPA_PLATFORM=${QT_QPA_PLATFORM:-} MOZ_ENABLE_WAYLAND=${MOZ_ENABLE_WAYLAND:-}"

section "Questions"
ask() { local a; read -r -p "$1 " a; say "Q: $1"; say "A: $a"; }
ask "Mouse model (brand and name)?"
ask "Where does it scroll too fast: everywhere, or only some apps (which)?"
ask "About how many lines does ONE notch move, and how many did you expect?"
ask "Is the wheel in free-spin (no clicks) mode, if the mouse has one?"

section "Wheel recording"
echo
echo "Next: 15 seconds of wheel events (sudo asks for your password)."
echo "When it starts, put the pointer over any window and:"
echo "  1. scroll DOWN exactly 5 notches, slowly, one at a time;"
echo "  2. wait two seconds;"
echo "  3. scroll UP 5 notches quickly."
read -r -p "Press Enter to start... " _
if command -v libinput >/dev/null; then
    say "(only scroll events are kept; keys are not recorded)"
    sudo timeout 15 stdbuf -oL libinput debug-events 2>&1 \
        | grep --line-buffered -E 'POINTER_(AXIS|SCROLL_WHEEL)|DEVICE_ADDED.*(pointer|mouse)' \
        | tee /dev/fd/3 | sed -u 's/^/  /' | tail -n 3
elif command -v python3 >/dev/null; then
    # No libinput tools (libinput-tools on Arch): the kernel's own events,
    # the wheel's notches (REL_WHEEL) and its 120ths (REL_WHEEL_HI_RES).
    say "(libinput tools missing: raw kernel events; keys are not recorded)"
    nodes=$(awk -v RS= '/Handlers=[^\n]*mouse/' /proc/bus/input/devices | grep -o 'event[0-9]*' | sed 's|^|/dev/input/|')
    # shellcheck disable=SC2086
    sudo python3 -I -c '
import os, select, struct, sys, time
names = {8: "REL_WHEEL", 6: "REL_HWHEEL", 11: "REL_WHEEL_HI_RES", 12: "REL_HWHEEL_HI_RES"}
fds = {}
for path in sys.argv[1:]:
    try:
        fds[os.open(path, os.O_RDONLY | os.O_NONBLOCK)] = path
    except OSError as e:
        print(path, e, flush=True)
size = struct.calcsize("llHHi")
start = time.monotonic()
while time.monotonic() - start < 15:
    ready, _, _ = select.select(list(fds), [], [], 0.2)
    for fd in ready:
        data = os.read(fd, size * 64)
        for i in range(0, len(data) - size + 1, size):
            sec, usec, kind, code, value = struct.unpack_from("llHHi", data, i)
            if kind == 2 and code in names:
                print("%8.3f  %-18s %-18s %d" % (time.monotonic() - start, os.path.basename(fds[fd]), names[code], value), flush=True)
' $nodes 2>&1 | tee /dev/fd/3 | sed -u 's/^/  /' | tail -n 3
else
    say "neither libinput-tools nor python3: no recording"
    echo "Neither libinput-tools nor python3 is installed: the recording was skipped."
fi

echo
echo "Done. Please send this file: $out"
