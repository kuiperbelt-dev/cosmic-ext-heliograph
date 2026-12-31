#!/bin/bash
# The window and the panel icon in a virtual desktop (vdesk) with a daemon and made-up phones on 127.0.0.1. Nothing here touches the
# live desktop, the session bus, the network or any real KDE Connect device or setting.
#
#   tools/gui-demo.sh OUTDIR     screenshots of each state, at 1100x720 and 460 wide, and checks of what the
#                                daemon did (THEMES="dark" narrows it, ONLY=preview_scenes runs that alone)
#
# Needs a build: cargo build --release --examples -p heliograph-core && cargo build --release
set -euo pipefail
# Sockets the live session's panel hands its programs, which are not for the virtual desktop.
unset WAYLAND_SOCKET X_PRIVILEGED_WAYLAND_SOCKET
# Every daemon stays on this computer, however it is started: also one the virtual desktop's bus starts.
export HELIOGRAPH_BIND_ONLY=127.0.0.1
# Every line of the log in the scene's own file, none in the system log.
export KUIPERBELT_LOG=stderr
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(dirname "$HERE")
OUT=${1:?usage: gui-demo.sh OUTDIR}
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
TARGET=${CARGO_TARGET_DIR:-$REPO/target}/${PROFILE:-release}
BIN=$TARGET/cosmic-ext-heliograph
DEMO=$TARGET/examples/demo_phone
FAKE=$TARGET/examples/fake_phone
UDP=17160
fails=0

ts() { date +%H:%M:%S.%3N; }
say() { echo "$(ts) $*" >&2; }
check() { local d=$1; shift; if "$@"; then say "ok:   $d"; else say "FAIL: $d"; fails=$((fails + 1)); fi; }

[ -x "$BIN" ] && [ -x "$DEMO" ] && [ -x "$FAKE" ] || { echo "build first (see the header)" >&2; exit 1; }
command -v ss > /dev/null || { echo "ss is not installed" >&2; exit 1; }
command -v vdesk > /dev/null || { echo "vdesk is not installed" >&2; exit 1; }

# Everything runs with HOME inside the scratch folder.
WORK=$(mktemp -d "${TMPDIR:-/tmp}/heliograph-gui.XXXXXX")
export VDESK_NAME=heliograph-demo-$$
PIDS=()
# Processes whose home is in the folder given: everything a scene starts has its home there.
in_scene() {
    grep -lz "^HOME=$1/" /proc/[0-9]*/environ 2> /dev/null | cut -d/ -f3 || true
}
# Nothing a scene started may listen on any address but 127.0.0.1.
only_local() {
    local p open
    for p in $(in_scene "$1"); do
        open=$(ss -lntupH | grep "pid=$p," | awk '$5 !~ /^127\.0\.0\.1:/ { print $1, $5 }' || true)
        [ -z "$open" ] && continue
        say "FAIL: process $p listens beyond 127.0.0.1: $(tr '\n' ' ' <<< "$open")"
        fails=$((fails + 1))
    done
}
# Nothing a scene started may outlive it. What does is named, stopped and counted as a failure.
none_left() {
    local p
    for _ in $(seq 30); do
        [ -z "$(in_scene "$1")" ] && return 0
        sleep 0.1
    done
    for p in $(in_scene "$1"); do
        say "FAIL: still running after its scene: $p $(tr '\0' ' ' < "/proc/$p/cmdline" 2> /dev/null)"
        kill "$p" 2> /dev/null || true
        fails=$((fails + 1))
    done
}
end_scene() {
    # The window goes first: one that outlives its daemon would start an unrestricted one.
    local i
    [ -z "${SCENE:-}" ] || only_local "$SCENE"
    for ((i = ${#PIDS[@]} - 1; i >= 0; i--)); do kill "${PIDS[$i]}" 2> /dev/null || true; done
    PIDS=()
    vdesk stop > /dev/null 2>&1 || true
    sleep 0.3
    [ -z "${SCENE:-}" ] || none_left "$SCENE"
}
trap 'end_scene; rm -rf "$WORK"' EXIT

run() { # CMD... : runs inside vdesk with the scene's home, and remembers the pid
    # Whatever starts a daemon in here, the window or the panel icon too, starts one that stays on this computer.
    local out; out=$(vdesk run env HELIOGRAPH_BIND_ONLY=127.0.0.1 HOME="$H" XDG_CONFIG_HOME="$H/.config" XDG_CACHE_HOME="$H/.cache" \
        XDG_DATA_HOME="$H/.local/share" XDG_STATE_HOME="$H/.local/state" COSMIC_DISABLE_DIRECT_SCANOUT=1 "$@")
    local pid; pid=$(sed -n 's/.*pid \([0-9]*\).*/\1/p' <<< "$out")
    [ -n "$pid" ] || { say "could not start: $out"; exit 1; }
    PIDS+=("$pid")
}
api() { vdesk sh busctl --user call dev.kuiperbelt.Heliograph.Daemon \
    /dev/kuiperbelt/Heliograph/Daemon dev.kuiperbelt.Heliograph.Daemon1 "$@"; }
devices() { api ListDevices 2> /dev/null || true; }
has() { devices | grep -q "$1"; }
wait_for() { # SECONDS CMD...
    local s=$1; shift
    for _ in $(seq $((s * 10))); do "$@" > /dev/null 2>&1 && return 0; sleep 0.1; done
    return 1
}
phone_id() { # NAME
    vdesk sh busctl --user --json=short call dev.kuiperbelt.Heliograph.Daemon \
        /dev/kuiperbelt/Heliograph/Daemon dev.kuiperbelt.Heliograph.Daemon1 \
        ListDevices | python3 -I -c '
import json, sys
for d in json.load(sys.stdin)["data"][0]:
    if d["name"]["data"] == sys.argv[1]: print(d["id"]["data"])' "$1"
}

# A new desktop, home and vdesk keyboard and pointer.
desktop() { # THEME WIDTH HEIGHT
    end_scene
    THEME=$1; W=$2; HT=$3
    [ "$W" -ge 700 ] && SIZE=wide || SIZE=narrow
    SCENE=$(mktemp -d "$WORK/scene.XXXXXX")
    H=$SCENE/home
    local c=$H/.config/cosmic
    mkdir -p "$c/com.system76.CosmicTheme.Mode/v1" "$c/com.system76.CosmicAppletTime/v1" "$H/Downloads" \
        "$H/.local/share/icons/hicolor/scalable/apps"
    cp "$REPO"/res/*heliograph.svg "$H/.local/share/icons/hicolor/scalable/apps/" 2> /dev/null || true
    [ "$THEME" = dark ] && printf true > "$c/com.system76.CosmicTheme.Mode/v1/is_dark" \
        || printf false > "$c/com.system76.CosmicTheme.Mode/v1/is_dark"
    printf true > "$c/com.system76.CosmicAppletTime/v1/military_time"
    head -c 900 /dev/zero > "$H/Downloads/Lease.pdf"
    vdesk start "${W}x${HT}" > /dev/null
    local sock=$XDG_RUNTIME_DIR/$(sed -n 's/^WAYLAND_DISPLAY=//p' "$XDG_RUNTIME_DIR/vdesk-$VDESK_NAME/env")
    python3 -I "$HERE/vinput.py" "$sock" "$W" "$HT" --listen "$SCENE/vi.sock" > "$SCENE/vi.out" 2>&1 &
    PIDS+=($!)
    wait_for 5 test -S "$SCENE/vi.sock"
    LOG=$XDG_RUNTIME_DIR/vdesk-$VDESK_NAME/run.log
}
daemon() { # [env arguments for the daemon]
    run env "$@" "$BIN" daemon --bind-only 127.0.0.1 --udp-port $UDP --name "Demo desktop" \
        --state-dir "$H/state" --download-dir "$H/Downloads"
    check "the daemon starts" wait_for 20 grep -q "The daemon is ready" "$LOG"
}
window() {
    run "$BIN" gui
    check "the window starts" wait_for 30 grep -q "The window has started" "$LOG"
    sleep 2
}
copied_text() { # true or false, for both directions
    local s; s=$(api ClipboardSettings s "$ID")
    grep -q "\"send\" b $1" <<< "$s" && grep -q "\"receive\" b $1" <<< "$s"
}
# A paired phone with pictures and files, and one that is away.
paired() { # [demo_phone options]
    run "$DEMO" --state-dir "$H/state" --dir "$SCENE/phone" --target 127.0.0.1:$UDP --away "Old Pixel" "$@"
    check "the demo phone is ready" wait_for 20 grep -q "demo-phone: ready" "$LOG"
}
linked() {
    check "the phone connects" wait_for 20 has '"reachable" b true'
    ID=$(phone_id "Galaxy Z Flip")
    sleep 3
}
with_history() {
    api SendFile sss "$ID" "$H/Downloads/Lease.pdf" "" > /dev/null
    sleep 1
}
with_pictures() {
    api SetPictureSync sb "$ID" true > /dev/null
    sleep 2
    api FetchOlderPictures s "$ID" > /dev/null
    sleep 4
}

vi() { # COMMAND... : one line to vinput.py
    python3 -I -c '
import socket, sys
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); f = s.makefile("rw")
f.write(sys.argv[2] + "\n"); f.flush(); f.readline()' "$SCENE/vi.sock" "$*"
    sleep 0.1
}
point() { vi move "$(($1 - 6))" "$2"; vi move "$1" "$2"; sleep 0.25; }
click() { point "$1" "$2"; vi down; vi up; sleep 0.8; }
wkey() { vdesk sh wtype "$@"; sleep 0.8; }
ctrl() { wkey -M ctrl -k "$1" -m ctrl; }
shot() { vdesk shot "$OUT/$1-$SIZE-$THEME.png" > /dev/null; say "shot $1-$SIZE-$THEME"; }

sorted_by() { grep -q "\"column\":\"$1\",\"reverse\":$2" "$H/.local/state/cosmic-ext-heliograph/window.json"; }
panel_has() { grep -q "$1" "$H/.config/cosmic/com.system76.CosmicPanel.Panel/v1/$2" 2> /dev/null; }
pictures_on() { api PictureSettings s "$1" | grep -q '"on" b true'; }

# Coordinates are for a window at scale 1, 1100x720 or 460x800.
tab_files() { if [ $SIZE = wide ]; then click 408 142; else click 159 186; fi; sleep 2; }
row() { # NUMBER from 0 : the middle of a file row's check box
    if [ $SIZE = wide ]; then ROW_X=313; ROW_Y=$((337 + 45 * $1)); else ROW_X=63; ROW_Y=$((421 + 45 * $1)); fi
}
pick() { row "$1"; click "$ROW_X" "$ROW_Y"; }

phone_scenes() { # THEME WIDTH HEIGHT
    desktop "$@"; paired --big 600; real_video; daemon; window; linked
    shot first
    with_history; with_pictures
    shot main
    if [ $SIZE = wide ]; then
        click 628 664; shot share-copied
        check "one switch turns copied text on in both directions" copied_text true
        click 628 664
        check "and off again" copied_text false
    fi
    ctrl comma
    shot settings
    if [ $SIZE = wide ]; then
        # Into the panel and out again: only our name comes and goes.
        click 1027 664; shot settings-in-panel
        check "the icon is added to the panel" panel_has dev.kuiperbelt.Heliograph.Applet plugins_wings
        check "the panel keeps what it had" panel_has CosmicAppletAudio plugins_wings
        click 1027 664
        check "the icon is taken out of the panel" \
            bash -c "! grep -q dev.kuiperbelt.Heliograph '$H/.config/cosmic/com.system76.CosmicPanel.Panel/v1/plugins_wings'"
        point 900 500; vi scroll 20; sleep 0.5
        shot settings-end
    fi
    wkey -k Escape
    if [ $SIZE = narrow ]; then
        wkey -k F9; shot sidebar; wkey -k F9
    fi
    tab_files
    shot files
    if [ $SIZE = wide ]; then
        click 362 290; shot files-by-name
        check "the list is sorted by name" sorted_by Name false
        click 362 290; shot files-by-name-turned
        check "a second click turns it around" sorted_by Name true
        click 894 290; shot files-by-size
        click 1006 290
        check "newest first again" sorted_by Changed false
    fi
    pick 2; pick 3
    shot files-selected
    wkey -k Delete
    shot delete
    wkey -k Escape
}

# A clip in place of the made-up phone's video, where ffmpeg can make one, for a thumbnail of a video.
real_video() {
    command -v ffmpeg > /dev/null || { say "no ffmpeg: the video keeps its mark"; return 0; }
    local f=$SCENE/phone/storage/DCIM/Camera/VID_1199.mp4
    ffmpeg -y -loglevel error -f lavfi -i testsrc2=duration=3:size=640x360 -pix_fmt yuv420p "$f"
    touch -d "100 minutes ago" "$f"
}

# The camera folder, which holds pictures: a grid with previews.
grid_scenes() { # THEME WIDTH HEIGHT
    desktop "$@"; paired; daemon; window; linked
    tab_files
    wkey -k BackSpace; wkey -k Home; wkey -k Return; wkey -k Home; wkey -k Return; sleep 3
    shot grid
    wkey -k Home; wkey -M shift -k Right -m shift; wkey -M shift -k Down -m shift
    shot grid-selected
    wkey -k Escape
    if [ $SIZE = wide ]; then
        click 183 23; shot grid-menu-view; point 229 237; sleep 1; shot grid-menu-sort; wkey -k Escape; wkey -k Escape
        click 1040 203; sleep 1; shot camera-list
        check "the list is chosen for folders of pictures" grep -q '"pictures_as_list":true' \
            "$H/.local/state/cosmic-ext-heliograph/window.json"
    fi
}

# A window the panel icon opened is not in PIDS. It goes while the daemon is still there: without one it starts
# a daemon of its own, which is not held to this computer.
close_opened_window() {
    local p
    for p in $(pgrep -f "^$BIN\$" || true); do
        grep -qz "^HOME=$H\$" "/proc/$p/environ" 2> /dev/null && kill "$p"
    done
    sleep 0.5
}

# The panel icon by itself, floating where a panel would have it. A click on it opens the popup.
panel_icon() {
    [ "$THEME" = dark ] || vdesk sh swaymsg 'output * bg #d8d8d8 solid_color' > /dev/null
    vdesk sh swaymsg 'for_window [app_id=".*Applet"] "floating enable, move position 1040 0"' > /dev/null
    run "$BIN-applet"
    check "the panel icon starts" wait_for 20 grep -q "The panel icon has started" "$LOG"
    sleep 2
}
press_icon() { point 1052 14; vi down; vi up; sleep 2; }

panel_scenes() { # THEME
    desktop "$1" 1100 720; paired; real_video; daemon; linked; with_pictures; panel_icon
    shot panel-icon
    press_icon; shot panel-popup-nothing-copied
    wkey -k Escape
    vdesk sh env HOME="$H" wl-copy "Gate code 4071"
    press_icon; shot panel-popup
    click 857 318; shot panel-copied
    check "the copied text is sent on purpose" bash -c "$(declare -f api); api History | grep -q 'Gate code 4071'"
    click 857 141; shot panel-popup-other-phone
    wkey -k Escape
    press_icon
    click 819 421; sleep 3
    check "Open Heliograph starts the window" grep -q "The window has started" "$LOG"
    shot panel-opened-window
    close_opened_window

    # Nothing connected: the icon is dim.
    desktop "$1" 1100 720; paired; daemon; linked; with_pictures; panel_icon
    kill "${PIDS[1]}"; sleep 2
    check "the phone is gone" wait_for 20 bash -c "$(declare -f api); ! api ListDevices | grep -q '\"reachable\" b true'"
    shot panel-icon-away
    press_icon; shot panel-popup-away

    # No phone paired.
    desktop "$1" 1100 720; daemon; panel_icon
    press_icon; shot panel-popup-no-phone
}

# Stand-ins for Previewer and for the usual program, which note what they were given: name and file mode.
stand_ins() {
    local apps=$H/.local/share/applications
    mkdir -p "$apps"
    : > "$SCENE/opened.log"
    printf '%s\n' '#!/bin/sh' "echo \"\$(date +%H:%M:%S.%3N) \$1 \$(stat -c %a \"\$2\") \$2\" >> '$SCENE/opened.log'" > "$SCENE/stand-in.sh"
    chmod +x "$SCENE/stand-in.sh"
    printf '[Desktop Entry]\nType=Application\nName=Previewer\nExec=%s previewer %%f\nMimeType=application/pdf;video/mp4;image/jpeg;image/png;\n' \
        "$SCENE/stand-in.sh" > "$apps/dev.kuiperbelt.Previewer.desktop"
    printf '[Desktop Entry]\nType=Application\nName=Player\nExec=%s usual %%f\nMimeType=audio/mpeg;\n' \
        "$SCENE/stand-in.sh" > "$apps/usual.desktop"
    printf '[Default Applications]\naudio/mpeg=usual.desktop\n' > "$H/.config/mimeapps.list"
}
opened() { grep -q "$1" "$SCENE/opened.log"; }
looks() { api Transfers 2> /dev/null | grep -o '"look" b true' | wc -l; }
double_click() { point "$1" "$2"; vi down; vi up; vi down; vi up; sleep 1; }

# COSMIC's spacious density: the theme's gaps and the toolkit's sizes.
spacious() {
    local c=$H/.config/cosmic t
    mkdir -p "$c/com.system76.CosmicTk/v1"
    printf Spacious > "$c/com.system76.CosmicTk/v1/interface_density"
    printf Spacious > "$c/com.system76.CosmicTk/v1/header_size"
    for t in Dark Light; do
        mkdir -p "$c/com.system76.CosmicTheme.$t/v1"
        echo "(space_none: 4, space_xxxs: 8, space_xxs: 12, space_xs: 16, space_s: 24, space_m: 32, space_l: 48, space_xl: 64, space_xxl: 128, space_xxxl: 160)" \
            > "$c/com.system76.CosmicTheme.$t/v1/spacing"
    done
}

# A file opened for a look. Rows: 0 a folder, 1 a package, 2 and 3 PDFs, 6 a sound file, 8 a large video.
preview_scenes() { # THEME WIDTH HEIGHT [DENSITY]
    desktop "$1" "$2" "$3"; stand_ins
    [ -z "${4:-}" ] || spacious
    paired --big 30 --slow
    printf 'package' > "$SCENE/phone/storage/Download/Game.apk"
    daemon; window; linked
    # By key: the tabs stand elsewhere at another density.
    ctrl 2; sleep 2
    shot preview-files${4:+-$4}
    [ -z "${4:-}" ] || return 0
    local x=450
    [ $SIZE = wide ] || x=170
    row 2; click $x "$ROW_Y"
    check "one click opens nothing" test ! -s "$SCENE/opened.log"
    wkey -k space; sleep 1
    check "Space shows a PDF in Previewer, read-only" opened "previewer 400 $H/.cache/cosmic-ext-heliograph/preview/.*/Boarding pass.pdf"
    row 3; double_click $x "$ROW_Y"
    check "a double click shows a file" opened "previewer 400 .*/Recipe scan.pdf"
    row 6; click $x "$ROW_Y"; wkey -k Return
    check "Enter shows a sound file in the usual program" wait_for 60 opened "usual 400 .*/podcast-114.mp3"
    row 1; click $x "$ROW_Y"; wkey -k space
    shot preview-none
    check "a package is not opened" bash -c "! grep -q apk '$SCENE/opened.log'"
    check "nor fetched" bash -c "! find '$H/.cache/cosmic-ext-heliograph' -name '*.apk' | grep -q ."
    check "nothing is in Downloads" bash -c "! find '$H/Downloads' -name '*.mp3' | grep -q ."
    sleep 5
    row 2; point $x "$ROW_Y"; vi rightclick; sleep 1; shot preview-context-menu; wkey -k Escape
    wkey -k Escape
    row 2; click $x "$ROW_Y"; wkey -k Down; wkey -M ctrl -k space -m ctrl
    shot preview-ctrl-space
    wkey -k Escape
    if [ $SIZE = wide ]; then
        click 122 23; shot preview-menu-edit; wkey -k Escape
        ctrl slash; shot preview-shortcuts; wkey -k Escape
    fi
    # The large video, the last but one: End and Up reach it also where the list is short.
    wkey -k End; wkey -k Up; wkey -k space; wkey -k space; sleep 1
    shot preview-coming
    check "a second press does not start it twice" test "$(looks)" = 1
    ctrl 1; sleep 2
    check "leaving Files cancels it" test "$(looks)" = 0
    ctrl 2; sleep 3
    check "and nothing pops up" bash -c "! grep -q 'Holiday' '$SCENE/opened.log'"
    shot preview-left
    check "no part of it is left" bash -c "! find '$H/.cache/cosmic-ext-heliograph' \( -name '*.part' -o -name '*.mp4' \) | grep -q ."
    wkey -k End; wkey -k Up; wkey -k space
    check "the large file arrives and opens" wait_for 60 opened "previewer 400 .*/Holiday video.mp4"
}

# A press that moves, from one point to another, then the button goes up.
drag() { # X Y TO_X TO_Y [SHOT]
    point "$1" "$2"; vi down
    vi move "$(($1 + 30))" "$(($2 + 4))"; sleep 1
    local i
    for i in 1 2 3 4 5 6; do vi move "$(($1 + ($3 - $1) * i / 6))" "$(($2 + ($4 - $2) * i / 6))"; sleep 0.1; done
    sleep 0.6
    [ -z "${5:-}" ] || shot "$5"
    vi up; sleep 1.5
}
# How many things were sent to the phone.
sent() { api History | grep -o '"sent" b true' | wc -l || true; }
# The bytes that arrived are the phone's.
same() { diff -r "$SCENE/phone/storage/Download/$1" "$SCENE/dropped/$2/$1" > /dev/null; }
arrived() { [ -f "$SCENE/dropped/$1.done" ] && ! grep -q '^failed' "$SCENE/dropped/$1.done"; }
count_in() { [ "$(ls "$SCENE/dropped/$1" | wc -l)" = "$2" ]; }

# Files and folders dragged out of the phone's list into another program, and let go on our own.
drag_scenes() { # THEME WIDTH HEIGHT [DENSITY]
    [ "$2" = 1100 ] && [ -z "${4:-}" ] || return 0
    desktop "$1" 1500 720; SIZE=wide
    paired; daemon; window; linked
    local d=$SCENE/phone/storage/Download
    head -c 212000 /dev/urandom > "$d/Boarding pass.pdf"; touch -d "30 minutes ago" "$d/Boarding pass.pdf"
    head -c 1400000 /dev/urandom > "$d/Recipe scan.pdf"; touch -d "1 day ago" "$d/Recipe scan.pdf"
    head -c 120000 /dev/urandom > "$d/Quick Share/Tickets.pdf"
    touch -d "20 minutes ago" "$d/Quick Share"
    mkdir "$SCENE/dropped"
    run python3 -I "$HERE/drop-target.py" "$SCENE/dropped"
    sleep 2
    vdesk sh swaymsg '[title="drop-target"] resize set width 400 px' > /dev/null
    sleep 1
    tab_files
    shot drag-before
    # Rows: 0 the folder, 1 and 2 PDFs.
    drag 500 382 1300 360 drag-one
    check "a dragged file arrives" wait_for 20 arrived 1
    check "with the phone's bytes" same "Boarding pass.pdf" 1
    check "and alone" count_in 1 1
    check "a drag opens nothing and leaves the folder shown" test ! -d "$SCENE/dropped/2"
    # After a drag, only a press on an entry starts another: not the space below the list, nor its scroll bar.
    drag 600 690 1300 360
    check "a drag from below the list carries nothing" test ! -d "$SCENE/dropped/2"
    for i in $(seq 20); do touch -d "$((30 + i)) days ago" "$d/old-$i.txt"; done
    wkey -k F5; sleep 2
    shot drag-long
    drag 1062 340 1300 560
    check "a drag of the scroll bar carries nothing" test ! -d "$SCENE/dropped/2"
    shot drag-scrolled
    wkey -k Home; wkey -k Escape; rm "$d"/old-*.txt; wkey -k F5; sleep 2
    wkey -k Escape; pick 0; pick 1; pick 2
    drag 500 427 1300 360 drag-three
    check "a selection arrives" wait_for 20 arrived 2
    check "all of it" count_in 2 3
    check "the folder in it with the phone's bytes" same "Quick Share" 2
    check "and the files" same "Recipe scan.pdf" 2
    wkey -k Escape
    drag 500 337 1300 360
    check "a folder alone arrives" wait_for 20 arrived 3
    check "with what is in it" same "Quick Share" 3
    shot drag-after
    # Let go on our own list: nothing is sent back to the phone.
    local before; before=$(sent)
    drag 500 382 700 520
    sleep 2
    check "a drop on our list sends nothing" test "$(sent)" = "$before"
    check "nothing new is in the phone's folder" bash -c "! ls '$d' | grep -q '(2)'"
    shot drag-own
    # A click still selects a file and opens a folder, and a double click shows a file.
    wkey -k Escape; click 500 382; shot drag-click-file
    click 500 337; sleep 1
    shot drag-click-folder
    # From the grid, and into COSMIC Files where it is installed.
    click 463 203; sleep 1
    click 1035 203; sleep 1
    shot drag-grid
    drag 493 300 1300 360
    check "a file dragged from the grid arrives" wait_for 20 arrived 4
    check "with the phone's bytes too" same "Boarding pass.pdf" 4
    command -v cosmic-files > /dev/null || { say "no COSMIC Files: not tried"; return 0; }
    kill "${PIDS[-1]}"; sleep 1
    mkdir "$SCENE/files"
    run cosmic-files "$SCENE/files"
    sleep 4
    vdesk sh swaymsg '[app_id="com.system76.CosmicFiles"] resize set width 400 px' > /dev/null
    sleep 1
    drag 493 300 1300 500 drag-cosmic-files-over
    check "a file dropped on COSMIC Files is copied there" wait_for 20 cmp -s "$SCENE/phone/storage/Download/Boarding pass.pdf" "$SCENE/files/Boarding pass.pdf"
    shot drag-cosmic-files
    check "as a copy" test -f "$SCENE/phone/storage/Download/Boarding pass.pdf"
}

# Files on their way when the phone goes away: nothing is lost without a word.
unsent_scenes() { # THEME WIDTH HEIGHT [DENSITY]
    [ -z "${4:-}" ] || return 0
    desktop "$1" "$2" "$3"; paired; daemon; linked
    with_history
    local n
    for n in "Garden plan.pdf" "Beach day.mp4"; do
        truncate -s 3G "$H/Downloads/$n"
        api SendFile sss "$ID" "$H/Downloads/$n" "" > /dev/null
    done
    sleep 0.4
    kill "${PIDS[1]}"
    failed() { [ "$(api History | grep -o '"failed" b true' | wc -l)" = "$1" ]; }
    check "both files are listed as not sent" wait_for 60 failed 2
    window
    shot unsent-away
    run "$DEMO" --state-dir "$H/state" --dir "$SCENE/phone2" --target 127.0.0.1:$UDP
    linked
    truncate -s 1M "$H/Downloads/Garden plan.pdf" "$H/Downloads/Beach day.mp4"
    shot unsent
}

# A phone that asks to pair, and a picture folder that cannot be written to.
trouble_scenes() { # THEME WIDTH HEIGHT [DENSITY]
    [ -z "${4:-}" ] || return 0
    desktop "$1" "$2" "$3"; paired; daemon; linked; with_pictures
    chmod -R a-w "$H/Pictures"
    truncate -s 40K "$SCENE/phone/storage/DCIM/Camera/IMG_1300.jpg"
    touch "$SCENE/phone/storage/DCIM/Camera/IMG_1300.jpg"
    api CheckPictures s "$ID" > /dev/null
    denied() { api PictureStatus s "$ID" | grep -q folder-denied; }
    # A picture is left to settle first.
    check "the copy fails" wait_for 30 denied
    window
    shot pictures-denied
    if [ $SIZE = wide ]; then click 994 78; else click 160 145; fi
    shot ringing
    chmod -R u+w "$H/Pictures"
    api CheckPictures s "$ID" > /dev/null
    sleep 3
    shot pictures-back
}

if [ -n "${ONLY:-}" ]; then
    for THEME in ${THEMES:-dark light}; do
        say "=== $THEME"
        "$ONLY" "$THEME" 1100 720
        "$ONLY" "$THEME" 460 800
        "$ONLY" "$THEME" 1100 720 Spacious
        "$ONLY" "$THEME" 460 800 Spacious
    done
    end_scene
    [ "$fails" = 0 ] && say "all checks passed; shots in $OUT" || { say "$fails checks failed"; exit 1; }
    exit 0
fi

for THEME in ${THEMES:-dark light}; do
    say "=== $THEME"
    panel_scenes "$THEME"
    phone_scenes "$THEME" 1100 720

    # The menus, the context menu and the drawers.
    point 700 318; vi rightclick; sleep 1; shot context-menu; wkey -k Escape
    click 183 23; shot menu-view; wkey -k Escape
    ctrl slash; shot shortcuts; wkey -k Escape
    click 183 23; click 229 274; shot about; wkey -k Escape

    # A file that changed on the phone after it was listed is kept, and the window says why.
    wkey -k Escape
    pick 7
    wkey -k Delete
    printf 'new' >> "$SCENE/phone/storage/Download/Floor plan.png"
    click 773 418
    sleep 2
    shot kept
    check "the changed file is still on the phone" test -f "$SCENE/phone/storage/Download/Floor plan.png"

    # The phone that is away.
    # A line about KDE Connect stands above the tabs of a phone that is away.
    click 130 197; click 328 179; shot away
    click 409 179; shot away-files
    # Its pictures are turned on and set up while it is away.
    click 328 179
    OLD=$(phone_id "Old Pixel")
    click 675 393; sleep 1
    check "pictures are on for the phone that is away" wait_for 5 pictures_on "$OLD"
    shot away-pictures-on

    # Copying to the computer over a slow connection, under way and done.
    desktop "$THEME" 1100 720; paired --big 30 --slow; daemon; window; linked
    tab_files
    pick 7
    ctrl s
    sleep 1
    shot copying
    check "the copy arrives" wait_for 60 test -f "$H/Downloads/Holiday video.mp4"
    sleep 1
    shot copied

    phone_scenes "$THEME" 460 800
    grid_scenes "$THEME" 1100 720
    grid_scenes "$THEME" 460 800
    preview_scenes "$THEME" 1100 720
    preview_scenes "$THEME" 460 800
    drag_scenes "$THEME" 1100 720
    unsent_scenes "$THEME" 1100 720
    trouble_scenes "$THEME" 1100 720

    # The phone does not let its files be read.
    desktop "$THEME" 1100 720; paired --refuse; daemon; window; linked
    tab_files
    shot files-refused

    # No clipboard for the daemon: copied text cannot be synced.
    desktop "$THEME" 1100 720; paired; daemon -u WAYLAND_DISPLAY; window; linked
    ctrl comma
    shot clipboard-unavailable

    # No daemon. The window is started through the dynamic loader, so that the daemon it tries to start is the
    # loader with no program and ends at once: nothing that could announce itself to a network runs.
    desktop "$THEME" 1100 720
    run "$(echo /lib64/ld-linux-*.so.2)" "$BIN" gui
    sleep 9
    shot service-lost

    # Pairing, from either side.
    desktop "$THEME" 1100 720; daemon; window
    shot add-empty
    run "$FAKE" --state-dir "$SCENE/fake" --target 127.0.0.1:$UDP --name "Pixel 8 Ana" --battery 78 --accept-after 6
    check "an announced phone is listed" wait_for 20 has "Pixel 8 Ana"
    sleep 1
    shot add-nearby
    click 1022 237
    check "Pair sends a request" wait_for 10 has '"state" s "requested"'
    shot pairing-requested
    check "the phone accepts" wait_for 15 has '"state" s "paired"'
    sleep 2
    shot paired

    desktop "$THEME" 1100 720; daemon; window
    run "$FAKE" --state-dir "$SCENE/fake" --target 127.0.0.1:$UDP --name "Moto Cy" --battery 41 --pair
    check "a phone asks to pair" wait_for 20 has '"state" s "incoming"'
    sleep 1
    shot pairing-incoming
done
end_scene
[ "$fails" = 0 ] && say "all checks passed; shots in $OUT" || { say "$fails checks failed"; exit 1; }
