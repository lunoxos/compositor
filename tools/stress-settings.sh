#!/usr/bin/env bash
set -u

schema=org.lunox.compositor
bindings=org.lunox.compositor.keybindings
pace="${PACE:-0.3}"
chaos_seconds="${CHAOS_SECONDS:-30}"
hammer_rounds="${HAMMER_ROUNDS:-150}"
started="$(date '+%Y-%m-%d %H:%M:%S')"
compositor_pid="$(pgrep -x lucompositor | head -1)"
shell_pid="$(pgrep -x lushell | head -1)"
helpers=()
changes=0

if [ -z "$compositor_pid" ]; then
    echo "lucompositor is not running: run this from a terminal inside a Lunox session"
    exit 1
fi

restore() {
    gsettings reset-recursively "$schema"
    gsettings reset-recursively "$bindings"
    for helper in "${helpers[@]}"; do
        kill "$helper" 2>/dev/null
    done
}
trap restore EXIT

check_alive() {
    if ! kill -0 "$compositor_pid" 2>/dev/null; then
        echo
        echo "FAIL: lucompositor died right after: $1"
        exit 2
    fi
    if [ -n "$shell_pid" ] && ! kill -0 "$shell_pid" 2>/dev/null; then
        echo
        echo "FAIL: lushell died right after: $1"
        exit 3
    fi
}

apply() {
    local target="$1" key="$2" value="$3"
    changes=$((changes + 1))
    if ! gsettings set "$target" "$key" "$value" 2>/dev/null; then
        dconf write "/${target//.//}/$key" "$value" 2>/dev/null
    fi
}

sweep() {
    local key="$1"
    shift
    for value in "$@"; do
        printf '  %-34s %s\n' "$key" "$value"
        apply "$schema" "$key" "$value"
        sleep "$pace"
        check_alive "$key = $value"
    done
    gsettings reset "$schema" "$key"
    check_alive "reset $key"
}

sweep_binding() {
    local key="$1"
    shift
    for value in "$@"; do
        printf '  %-34s %s\n' "$key" "$value"
        apply "$bindings" "$key" "$value"
        sleep "$pace"
        check_alive "keybinding $key = $value"
    done
    gsettings reset "$bindings" "$key"
}

for app in xeyes gnome-text-editor foot; do
    if command -v "$app" >/dev/null; then
        "$app" >/dev/null 2>&1 &
        helpers+=("$!")
    fi
done
sleep 2

echo "== 1/4 every setting through good, bad and absurd values"
sweep disable-server-side-decorations true false
sweep disable-window-shadows true false
sweep titlebar-title-position "'left'" "'right'" "'hidden'" "'center'" "'bogus'"
sweep titlebar-title-source "'app-name'" "'both'" "'title'" "'bogus'"
sweep titlebar-font "'Sans Bold 16'" "'Monospace 6'" "''" "'NoSuchFont 999'"
sweep fallback-color "'#3355aa'" "'#zzzzzz'" "'red'" "''" "'#12345678'" "'#'"
sweep enable-fractional-scaling false true
sweep fractional-scaling-mode "'scale-up'" "'scale-down'" "'bogus'"
sweep output-scale 1.25 1.5 2.0 0.75 0.5 3.0 4.0 1.0
sweep window-placement "'cascade'" "'pointer'" "'top-left'" "'top-right'" "'bottom-left'" "'bottom-right'" "'center'" "'bogus'"
sweep drag-threshold 0 128 "uint32 999"
sweep unmaximize-on-drag false true
sweep attach-modal-dialogs false true
sweep edge-snapping false true
sweep workspace-count 9 1 4 "uint32 0" "uint32 99"
sweep workspaces-enabled false true
sweep screen-blank-timeout 600 0 "uint32 4294967295"
sweep xkb-layout "'us,gr'" "'de'" "'nonexistent'" "''"
sweep xkb-variant "'dvorak'" "'nonexistent'" "''"
sweep xkb-options "'grp:alt_shift_toggle'" "'ctrl:nocaps'" "'garbage:option'" "''"
sweep xkb-model "'pc105'" "'nonexistent'" "''"
sweep keyboard-repeat-delay 100 2000 "uint32 0"
sweep keyboard-repeat-rate 1 100 "uint32 0"
sweep allow-vt-switching false true
sweep tap-to-click false true
sweep natural-scroll true false
sweep pointer-speed -1.0 1.0 0.5 5.0 -5.0
sweep pointer-accel-profile "'flat'" "'adaptive'" "'bogus'"
sweep left-handed-pointer true false
sweep middle-click-emulation true false
sweep output-width 1024 "uint32 99999" 0
sweep output-height 768 "uint32 99999" 0
sweep output-refresh-rate 30 "uint32 9999" 0

echo "== 2/4 broken and conflicting shortcuts"
sweep_binding close-window "['<Super>w']" "[]" "['<Meta>nonsense', '<Super>w']" "['<Super><Super>q']" "['']"
sweep_binding terminal "['<Super>q']" "['<Ctrl><Alt>BackSpace']"
sweep_binding volume-up "['<Super>Up']" "[]"
sweep_binding custom-list "['../escape']" "['has space']" "['ok-id']" "[]"

echo "== 3/4 hammering live toggles ($hammer_rounds rounds, no pause)"
positions=("'left'" "'center'" "'right'" "'hidden'")
scales=(1.0 1.5 2.0 1.25)
for round in $(seq 1 "$hammer_rounds"); do
    apply "$schema" disable-server-side-decorations "$([ $((round % 2)) -eq 0 ] && echo true || echo false)"
    apply "$schema" titlebar-title-position "${positions[$((round % 4))]}"
    apply "$schema" workspace-count "$((round % 9 + 1))"
    apply "$schema" output-scale "${scales[$((round % 4))]}"
    check_alive "hammer round $round"
    printf '\r  round %d/%d' "$round" "$hammer_rounds"
done
echo
gsettings reset-recursively "$schema"
sleep 1
check_alive "reset after hammering"

echo "== 4/4 random chaos for ${chaos_seconds}s"
chaos=(
    "disable-server-side-decorations|true" "disable-server-side-decorations|false"
    "titlebar-title-position|'left'" "titlebar-title-position|'hidden'" "titlebar-title-position|'bogus'"
    "titlebar-title-source|'both'" "titlebar-font|'Serif 20'" "titlebar-font|''"
    "fallback-color|'#ff0000'" "fallback-color|'#garbage'"
    "output-scale|1.5" "output-scale|1.0" "output-scale|3.0" "enable-fractional-scaling|false"
    "enable-fractional-scaling|true" "workspace-count|1" "workspace-count|9" "workspaces-enabled|false"
    "workspaces-enabled|true" "window-placement|'pointer'" "edge-snapping|false"
    "xkb-layout|'us,gr'" "xkb-layout|''" "keyboard-repeat-rate|100" "keyboard-repeat-delay|150"
)
deadline=$((SECONDS + chaos_seconds))
while [ "$SECONDS" -lt "$deadline" ]; do
    pick="${chaos[$((RANDOM % ${#chaos[@]}))]}"
    apply "$schema" "${pick%%|*}" "${pick#*|}"
    check_alive "chaos ${pick%%|*} = ${pick#*|}"
    sleep "0.0$((RANDOM % 10))"
done

echo "== resetting everything"
restore
trap - EXIT
sleep 2
check_alive "final reset"

echo
echo "== report"
echo "  settings changes applied: $changes"
echo "  lucompositor still running: yes (pid $compositor_pid)"
if [ -n "$shell_pid" ]; then
    echo "  lushell still running: yes (pid $shell_pid)"
fi
dumps="$(coredumpctl list --since "$started" --no-pager 2>/dev/null | grep -E 'lucompositor|lushell|Xwayland')"
echo "  core dumps: ${dumps:-none}"
echo "  warnings and errors logged by Lunox during the run:"
journalctl --since "$started" --no-pager 2>/dev/null \
    | grep -E 'lucompositor|lushell' \
    | grep -E 'WARN|ERROR|panicked' \
    | sed -E 's/\x1b\[[0-9;]*m//g' \
    | awk '{ $1=$2=$3=$4=""; print }' \
    | sort | uniq -c | sort -rn | head -25
