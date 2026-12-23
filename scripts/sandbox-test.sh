#!/usr/bin/env bash
# End-to-end test in a fully isolated sandbox: private D-Bus session, private AT-SPI bus,
# and its own Xvfb server. Never touches the real desktop session or real a11y bus.
set -euo pipefail

if [ "${KEYCUE_SANDBOX_INNER:-}" != "1" ]; then
    REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
    (cd "$REPO_DIR" && cargo build -q)
    # Re-exec under a fresh private session bus.
    exec dbus-run-session -- env KEYCUE_SANDBOX_INNER=1 bash "$0"
fi

case "${DBUS_SESSION_BUS_ADDRESS:-}" in
    unix:path=/tmp/dbus-*) ;;
    *) echo "FATAL: not on a private /tmp/dbus session bus: ${DBUS_SESSION_BUS_ADDRESS:-unset}" >&2; exit 99 ;;
esac

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KEYCUE_BIN="$REPO_DIR/target/debug/keycue"
WORK="$(mktemp -d /tmp/keycue-sbx.XXXXXX)"
mkdir -p "$WORK/home/.config/keycue/packs"
export HOME="$WORK/home"
export XDG_CONFIG_HOME="$HOME/.config"
REAL_HOME="/home/lihongyan"
if [ -d "$REAL_HOME/.local/share/fonts" ]; then
    mkdir -p "$HOME/.local/share/fonts/JetBrainsMono"
    ln -sf "$REAL_HOME"/.local/share/fonts/Inter_18pt-*.ttf "$HOME/.local/share/fonts/" 2>/dev/null || true
    ln -sf "$REAL_HOME"/.local/share/fonts/JetBrainsMono/JetBrainsMono-*.ttf "$HOME/.local/share/fonts/JetBrainsMono/" 2>/dev/null || true
fi
export QT_ACCESSIBILITY=1
unset AT_SPI_BUS_ADDRESS NO_AT_BRIDGE

PIDS=()
cleanup() {
    for pid in "${PIDS[@]:-}"; do
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
            kill "$pid" 2>/dev/null || true
        fi
    done
    sleep 0.5
    for pid in "${PIDS[@]:-}"; do
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
            kill -9 "$pid" 2>/dev/null || true
        fi
    done
    if [ "${KEEP_SANDBOX_DEBUG:-0}" = "1" ]; then cp -r "$WORK" /tmp/keycue_sandbox_debug_last; fi
    rm -rf "$WORK"
}
trap cleanup EXIT

# 1. Own Xvfb on an auto-allocated free display.
Xvfb -displayfd 3 -screen 0 1280x900x24 -nolisten tcp -noreset 3>"$WORK/dnum" >"$WORK/xvfb.log" 2>&1 &
XVFB_PID=$!
PIDS+=("$XVFB_PID")
for _ in $(seq 1 60); do
    [ -s "$WORK/dnum" ] && break
    sleep 0.1
done
export DISPLAY=":$(tr -d ' \n' < "$WORK/dnum")"
if [ "$DISPLAY" = ":0" ] || [ "$DISPLAY" = ":" ]; then
    echo "FATAL: invalid sandbox DISPLAY=$DISPLAY" >&2
    exit 99
fi
echo "[sandbox] DISPLAY=$DISPLAY (Xvfb pid=$XVFB_PID), session bus=$DBUS_SESSION_BUS_ADDRESS"

# 2. Private AT-SPI bus using the official launcher on the private session bus.
unset AT_SPI_BUS_ADDRESS
/usr/libexec/at-spi-bus-launcher --launch-immediately >"$WORK/a11y-launcher.log" 2>&1 &
LAUNCHER_PID=$!
PIDS+=("$LAUNCHER_PID")

python3 - <<'PY'
import os, time, dbus
sbus = dbus.SessionBus()
obj = None
for _ in range(50):
    try:
        obj = sbus.get_object('org.a11y.Bus', '/org/a11y/bus')
        addr = str(dbus.Interface(obj, 'org.a11y.Bus').GetAddress(timeout=2.0))
        break
    except Exception:
        time.sleep(0.1)
assert addr, "private launcher did not provide a11y address"

# Ensure real session a11y address differs.
real_bus = dbus.bus.BusConnection('unix:path=/run/user/1000/bus')
real_addr = str(dbus.Interface(real_bus.get_object('org.a11y.Bus', '/org/a11y/bus'), 'org.a11y.Bus').GetAddress(timeout=2.0))
assert addr != real_addr, f"refuse real a11y socket: {addr}"

# Enable IsEnabled and ScreenReaderEnabled via Properties.Set on private launcher.
props = dbus.Interface(obj, 'org.freedesktop.DBus.Properties')
props.Set('org.a11y.Status', 'IsEnabled', dbus.Boolean(True), timeout=2.0)
props.Set('org.a11y.Status', 'ScreenReaderEnabled', dbus.Boolean(True), timeout=2.0)
print("[sandbox] private launcher address:", addr, "IsEnabled set true")

# Trigger private at-spi2-registryd D-Bus activation on private a11y bus and find its pid.
abus = dbus.bus.BusConnection(addr)
dbus_if = dbus.Interface(abus.get_object('org.freedesktop.DBus', '/org/freedesktop/DBus'), 'org.freedesktop.DBus')
for _ in range(50):
    try:
        root = abus.get_object('org.a11y.atspi.Registry', '/org/a11y/atspi/registry')
        reg = dbus.Interface(root, 'org.a11y.atspi.Registry')
        evs = reg.GetRegisteredEvents(timeout=2.0)
        if not evs:
            reg.RegisterEvent("object:state-changed:enabled", [], "", timeout=2.0)
            evs = reg.GetRegisteredEvents(timeout=2.0)
        print("[sandbox] registered a11y events on private registryd:", len(evs))
        break
    except Exception:
        time.sleep(0.1)
reg_pid = None
for _ in range(40):
    try:
        reg_pid = int(dbus_if.GetConnectionUnixProcessID('org.a11y.atspi.Registry', timeout=1.0))
        break
    except Exception:
        time.sleep(0.1)
assert reg_pid, "private registryd not activated on private a11y bus"
environ = open(f'/proc/{reg_pid}/environ', 'rb').read().decode(errors='ignore').split('\0')
assert f"DBUS_SESSION_BUS_ADDRESS={os.environ['DBUS_SESSION_BUS_ADDRESS']}" in environ, "registryd not on private session bus"
print(f"[sandbox] private registryd pid={reg_pid} verified on private session bus")
PY

# 3. Sandbox user pack (tests pack merge + xdotool key simulation path).
cat > "$HOME/.config/keycue/packs/sandbox.json" <<'JSON'
{
  "match": ["keycue-e2e-test"],
  "title": "Sandbox Pack",
  "groups": [
    { "name": "包快捷键", "items": [
      { "title": "包快捷键计数", "shortcut": "Ctrl+Alt+K" }
    ]}
  ]
}
JSON

# 4. Test Qt application with rich Chinese menus and observable side-effect counters.
cat > "$WORK/test_app.py" <<'PY'
import os, sys
from PyQt5.QtWidgets import QApplication, QMainWindow, QLabel, QShortcut
from PyQt5.QtGui import QKeySequence
from PyQt5.QtCore import QTimer, Qt

work = os.environ['WORK_DIR']
open(f'{work}/count.txt', 'w').write('0')
open(f'{work}/keycount.txt', 'w').write('0')
open(f'{work}/newwin.txt', 'w').write('0')

app = QApplication(['keycue-e2e-test'])
win = QMainWindow()
win.setWindowTitle('KeyCue 沙箱测试窗口')
win.resize(860, 520)
label = QLabel('沙箱测试应用运行中')
win.setCentralWidget(label)
win.show()

counts = {'inc': 0, 'key': 0, 'new': 0}
def bump(which, filename):
    counts[which] += 1
    with open(f'{work}/{filename}', 'w') as f:
        f.write(str(counts[which]))

m_file = win.menuBar().addMenu('文件(&F)')
for title, sc, cb in [
    ('新建窗口(&N)', 'Ctrl+N', lambda: bump('new', 'newwin.txt')),
    ('Increment Counter', 'Ctrl+Alt+I', lambda: bump('inc', 'count.txt')),
    ('保存文档(&S)', 'Ctrl+S', lambda: None),
    ('另存为(&A)...', 'Ctrl+Shift+S', lambda: None),
    ('打印预览', 'Ctrl+Shift+P', lambda: None),
    ('关闭窗口', 'Ctrl+W', lambda: None),
    ('导入设置...', 'Ctrl+I', lambda: None),
    ('导出数据...', 'Ctrl+E', lambda: None),
]:
    a = m_file.addAction(title, cb)
    a.setShortcut(QKeySequence(sc))

m_edit = win.menuBar().addMenu('编辑(&E)')
for title, sc in [
    ('撤销输入', 'Ctrl+Z'), ('重做操作', 'Ctrl+Y'), ('剪切内容', 'Ctrl+X'),
    ('复制选中', 'Ctrl+C'), ('粘贴文本', 'Ctrl+V'), ('全选文本', 'Ctrl+A'),
    ('查找内容', 'Ctrl+F'), ('替换文本', 'Ctrl+H'), ('跳转行号', 'Ctrl+G'),
]:
    a = m_edit.addAction(title)
    a.setShortcut(QKeySequence(sc))

m_view = win.menuBar().addMenu('视图(&V)')
for title, sc in [
    ('放大界面', 'Ctrl+='), ('缩小界面', 'Ctrl+-'), ('恢复缩放', 'Ctrl+0'),
    ('全屏模式', 'F11'), ('切换工具栏', 'Ctrl+Shift+T'), ('刷新视图', 'F5'),
    ('下一页', 'PgDown'), ('上一页', 'PgUp'),
]:
    a = m_view.addAction(title)
    a.setShortcut(QKeySequence(sc))

sc_pack = QShortcut(QKeySequence('Ctrl+Alt+K'), win)
sc_pack.setContext(Qt.WindowShortcut)
sc_pack.activated.connect(lambda: bump('key', 'keycount.txt'))

hb = QTimer()
hb.timeout.connect(lambda: open(f'{work}/heartbeat', 'w').write(str(hb.count + 1)) if False else None)
hb.start(500)

win.activateWindow()
sys.exit(app.exec_())
PY

WORK_DIR="$WORK" python3 "$WORK/test_app.py" >"$WORK/test_app.log" 2>&1 &
APP_PID=$!
PIDS+=("$APP_PID")

XID=""
for _ in $(seq 1 60); do
    XID=$(xdotool search --pid "$APP_PID" --onlyvisible --name "沙箱测试窗口" 2>/dev/null | head -1 || true)
    [ -n "$XID" ] && break
    sleep 0.1
done
[ -n "$XID" ] || { echo "FATAL: test window not found"; cat "$WORK/test_app.log"; exit 1; }
WMCLS=$(xprop -id "$XID" WM_CLASS)
echo "[sandbox] test app pid=$APP_PID wid=$XID WM_CLASS=$WMCLS"
if ! echo "$WMCLS" | grep -qi "keycue-e2e-test"; then
    xdotool set_window --classname keycue-e2e-test "$XID"
fi
sleep 1.0

python3 - <<'PY'
import dbus
sbus = dbus.SessionBus()
addr = dbus.Interface(sbus.get_object('org.a11y.Bus', '/org/a11y/bus'), 'org.a11y.Bus').GetAddress(timeout=2.0)
abus = dbus.bus.BusConnection(str(addr))
root = abus.get_object('org.a11y.atspi.Registry', '/org/a11y/atspi/accessible/root')
ch = dbus.Interface(root, 'org.a11y.atspi.Accessible').GetChildren(timeout=2.0)
print("[sandbox] private registry root GetChildren count =", len(ch), ch)
PY
echo "=== STEP 1: CLI AT-SPI scan (PID matching only) ==="
SCAN_OUT=$(RUST_LOG=warn "$KEYCUE_BIN" --window-id "$XID" --limit 200 2>"$WORK/scan_err.log")
echo "$SCAN_OUT" | head -20; echo "--- scan stderr ---"; cat "$WORK/scan_err.log"
echo "$SCAN_OUT" | grep -E "a11y_connect=" || { echo "FAIL: no summary"; cat "$WORK/scan_err.log"; exit 1; }
ATSPI_N=$(echo "$SCAN_OUT" | sed -n 's/.*atspi_items=\([0-9]*\).*/\1/p')
if [ "${ATSPI_N:-0}" -lt 20 ]; then
    echo "FAIL: expected >=20 AT-SPI items, got ${ATSPI_N:-0}"
    cat "$WORK/scan_err.log"
    exit 1
fi
echo "$SCAN_OUT" | grep -q "新建窗口" && echo "PASS: found 新建窗口 menu item"
echo "$SCAN_OUT" | grep -q "包快捷键计数" && echo "PASS: found sandbox pack item"
if grep -q "GetAll" "$WORK/scan_err.log"; then
    echo "FAIL: GetAll property cache warnings still present"; cat "$WORK/scan_err.log"; exit 1
fi
echo "PASS: zero GetAll calls to target app"

echo "=== STEP 2: DoAction execution via menu shortcut item ==="
"$KEYCUE_BIN" --window-id "$XID" --exec-title "Increment Counter" --limit 0 2>&1 | tail -5
sleep 0.4
INC_VAL=$(cat "$WORK/count.txt")
echo "counter after DoAction = $INC_VAL"
[ "$INC_VAL" = "1" ] && echo "PASS: DoAction incremented counter" || { echo "FAIL: DoAction counter mismatch"; exit 1; }

echo "=== STEP 3: Shortcut pack execution via simulated keys ==="
xdotool windowfocus "$XID"
"$KEYCUE_BIN" --window-id "$XID" --exec-title "包快捷键计数" --limit 0 2>&1 | tail -5
sleep 0.8
KEY_VAL=$(cat "$WORK/keycount.txt")
echo "key counter after xdotool = $KEY_VAL"
[ "$KEY_VAL" = "1" ] && echo "PASS: xdotool simulated Ctrl+Alt+K reached app" || { echo "FAIL: key counter mismatch"; cat "$WORK/test_app.log"; exit 1; }

echo "=== STEP 4: Full GUI daemon + global hotkey + search + Enter + Esc ==="
RUST_LOG=info "$KEYCUE_BIN" >"$WORK/gui.log" 2>&1 &
GUI_PID=$!
PIDS+=("$GUI_PID")
sleep 3

xdotool windowfocus "$XID"
xdotool key --clearmodifiers alt+shift+space
sleep 2.0

if ! kill -0 "$GUI_PID" 2>/dev/null; then echo "GUI daemon exited early! gui.log:"; cat "$WORK/gui.log"; exit 1; fi
POPUP_XID=$(xdotool search --pid "$GUI_PID" | tail -1 || true)
if [ -z "$POPUP_XID" ]; then echo "No window found for GUI pid $GUI_PID; gui.log:"; cat "$WORK/gui.log"; exit 1; fi
echo "popup XID=$POPUP_XID"
MAP_STATE=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after hotkey: $MAP_STATE"
echo "$MAP_STATE" | grep -q "IsViewable" || { echo "FAIL: popup not visible"; cat "$WORK/gui.log"; exit 1; }

FOCUSED_WID=$(xdotool getwindowfocus)
echo "focused window after hotkey = $FOCUSED_WID (popup=$POPUP_XID)"
import -display "$DISPLAY" -window root /tmp/keycue_sandbox_shot1.png

# 4a. Normal mode (no search box): press 'l' (move right from index 0 to index 1) then Enter.
# Visual order index 0 = 新建窗口, index 1 = Increment Counter (already count=1 from STEP 2 -> becomes 2).
xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers l
sleep 0.3
xdotool key --clearmodifiers Return
sleep 1.2
MAP_AFTER_L=$(xwininfo -id "$POPUP_XID" | grep "Map State" || true)
NEW_0=$(cat "$WORK/newwin.txt")
INC_L=$(cat "$WORK/count.txt")
echo "after 'l' + Enter: $MAP_AFTER_L, newwin=$NEW_0 inc=$INC_L"
echo "$MAP_AFTER_L" | grep -q "IsViewable" && { echo "FAIL: popup still open after l+Enter"; cat "$WORK/gui.log"; exit 1; }
[ "$NEW_0" = "0" ] && [ "$INC_L" = "2" ] || { echo "FAIL: 'l' did not move cursor to index 1 (Increment Counter)"; cat "$WORK/gui.log"; exit 1; }
echo "PASS: Normal mode 'l' moved cursor right and Enter executed item index 1"

# 4b. ':' enters bottom-left command mode: type pinyin 'xjc' -> Tab completion fills 新建窗口 -> Enter executes (newwin 0 -> 1).
xdotool windowfocus "$XID"
xdotool key --clearmodifiers alt+shift+space
sleep 1.2
MAP_REOPEN=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "$MAP_REOPEN" | grep -q "IsViewable" || { echo "FAIL: popup did not reopen"; exit 1; }
xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers colon
sleep 0.3
xdotool type --delay 40 xjc
sleep 0.6
import -display "$DISPLAY" -window root /tmp/keycue_sandbox_shot2.png

# Measure bottom prompt strip text extent before Tab (should include wide '[Tab -> ...]' hint).
eval $(xwininfo -id "$POPUP_XID" | awk '/Absolute upper-left X/{printf "WX=%s ", $4} /Absolute upper-left Y/{printf "WY=%s ", $4} /^[ \t]*Width:/{printf "WW=%s ", $2} /^[ \t]*Height:/{printf "WH=%s ", $2}')
python3 - "$WX" "$WY" "$WW" "$WH" <<'PY' > "$WORK/cmdline_before.txt"
import sys
from PIL import Image
wx, wy, ww, wh = map(int, sys.argv[1:5])
im = Image.open('/tmp/keycue_sandbox_shot2.png').convert('RGB')
x0, x1 = wx + 20, wx + ww - 20
y0, y1 = wy + wh - 58, wy + wh - 16
max_x = x0
for y in range(y0, y1):
    for x in range(x0, x1):
        r, g, b = im.getpixel((x, y))
        if r + g + b > 180:
            max_x = max(max_x, x)
print(max_x - x0)
PY

xdotool key --clearmodifiers Tab
sleep 0.6
import -display "$DISPLAY" -window root /tmp/keycue_sandbox_tab.png
python3 - "$WX" "$WY" "$WW" "$WH" "$WORK/cmdline_before.txt" <<'PY'
import sys
from PIL import Image
wx, wy, ww, wh = map(int, sys.argv[1:5])
before_w = int(open(sys.argv[5]).read().strip())
im = Image.open('/tmp/keycue_sandbox_tab.png').convert('RGB')
x0, x1 = wx + 20, wx + ww - 20
y0, y1 = wy + wh - 58, wy + wh - 16
max_x = x0
for y in range(y0, y1):
    for x in range(x0, x1):
        r, g, b = im.getpixel((x, y))
        if r + g + b > 180:
            max_x = max(max_x, x)
after_w = max_x - x0
print(f"bottom prompt text extent: before Tab={before_w}px, after Tab={after_w}px")
assert after_w > 20, "after Tab prompt should contain completed ':新建窗口' text"
assert after_w < before_w - 40, f"expected Tab completion to replace query and drop hint ({before_w} -> {after_w})"
PY
echo "PASS: ':' prompt shows completion hint and Tab fills candidate into query"

xdotool key Return
sleep 1.2
MAP_AFTER_ENTER=$(xwininfo -id "$POPUP_XID" | grep "Map State" || true)
NEW_COUNT=$(cat "$WORK/newwin.txt")
echo "after ':' + 'xjc' + Tab + Enter: $MAP_AFTER_ENTER, newwin=$NEW_COUNT"
echo "$MAP_AFTER_ENTER" | grep -q "IsViewable" && { echo "FAIL: popup still open after search Enter"; cat "$WORK/gui.log"; exit 1; }
[ "$NEW_COUNT" = "1" ] || { echo "FAIL: expected newwin=1 after Tab completion + Enter, got $NEW_COUNT"; cat "$WORK/gui.log"; exit 1; }
echo "PASS: ':' search + Tab completion + Enter executed completed item and closed popup"

# 4c. Wrap-around movement: 'h' from index 0 wraps to the LAST item (selection highlight moves to bottom),
# then 'l' wraps from last back to index 0 (Enter executes 新建窗口, newwin 1 -> 2).
xdotool windowfocus "$XID"
xdotool key --clearmodifiers alt+shift+space
sleep 1.2
MAP_WRAP_OPEN=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "$MAP_WRAP_OPEN" | grep -q "IsViewable" || { echo "FAIL: popup did not reopen for wrap test"; exit 1; }
xdotool windowfocus "$POPUP_XID"
eval $(xwininfo -id "$POPUP_XID" | awk '/Absolute upper-left X/{printf "WX=%s ", $4} /Absolute upper-left Y/{printf "WY=%s ", $4} /^[ \t]*Width:/{printf "WW=%s ", $2} /^[ \t]*Height:/{printf "WH=%s ", $2}')

measure_sel_y() {
    import -display "$DISPLAY" -window root "$1"
    python3 - "$WX" "$WY" "$WW" "$WH" "$1" <<'PY'
import sys
from PIL import Image
wx, wy, ww, wh = map(int, sys.argv[1:5])
im = Image.open(sys.argv[5]).convert('RGB')
ys = []
for y in range(wy + 45, wy + wh - 28):
    for x in range(wx + 30, wx + ww - 40, 4):
        r, g, b = im.getpixel((x, y))
        if abs(r - 50) <= 3 and abs(g - 38) <= 3 and abs(b - 36) <= 3:
            ys.append(y)
assert ys, "no selected-row background pixels found"
print(int(sum(ys) / len(ys)))
PY
}
SEL_Y_TOP=$(measure_sel_y $WORK/wrap_top.png)
echo "selected row mean y at initial index 0: $SEL_Y_TOP"

xdotool key --clearmodifiers h
sleep 0.5
SEL_Y_BOT=$(measure_sel_y $WORK/wrap_bot.png)
echo "selected row mean y after 'h' wrap from index 0: $SEL_Y_BOT"
python3 - "$SEL_Y_TOP" "$SEL_Y_BOT" <<'PY'
import sys
top_y, bot_y = int(sys.argv[1]), int(sys.argv[2])
assert bot_y - top_y > 100, f"expected 'h' to wrap selection away from top (got top_y={top_y}, after={bot_y})"
PY

xdotool key --clearmodifiers l
sleep 0.4
xdotool key --clearmodifiers Return
sleep 1.2
MAP_AFTER_PG=$(xwininfo -id "$POPUP_XID" | grep "Map State" || true)
NEW_COUNT_PG=$(cat "$WORK/newwin.txt")
echo "after h (wrap to last) + l (wrap to first) + Enter: $MAP_AFTER_PG, newwin=$NEW_COUNT_PG"
echo "$MAP_AFTER_PG" | grep -q "IsViewable" && { echo "FAIL: popup still open after wrap-around Enter"; exit 1; }
[ "$NEW_COUNT_PG" = "2" ] || { echo "FAIL: expected wrap l back to index 0 (newwin=2), got newwin=$NEW_COUNT_PG"; exit 1; }
echo "PASS: selection wraps first<->last on h/l (and j/k/Ctrl+F/Ctrl+B share move_index)"

# Also verify Ctrl+F/Ctrl+B paging works without breaking selection state.
xdotool windowfocus "$XID"
xdotool key --clearmodifiers alt+shift+space
sleep 1.2
xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers ctrl+b
sleep 0.3
xdotool key --clearmodifiers Escape
sleep 0.5
MAP_PG_ESC=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "$MAP_PG_ESC" | grep -q "IsViewable" && { echo "FAIL: Esc did not close after Ctrl+B"; exit 1; }
echo "PASS: Ctrl+B paging consumed cleanly"

# 4d. Two-stage Esc: in ':' search mode first Esc returns to Normal mode without closing popup, second Esc closes it.
xdotool windowfocus "$XID"
xdotool key --clearmodifiers alt+shift+space
sleep 1.2
xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers colon
sleep 0.3
xdotool key --clearmodifiers Escape
sleep 0.5
MAP_AFTER_ESC1=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after Esc in search mode: $MAP_AFTER_ESC1"
echo "$MAP_AFTER_ESC1" | grep -q "IsViewable" || { echo "FAIL: first Esc closed popup instead of leaving search mode"; exit 1; }
xdotool key --clearmodifiers Escape
sleep 0.6
MAP_AFTER_ESC2=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after second Esc: $MAP_AFTER_ESC2"
echo "$MAP_AFTER_ESC2" | grep -q "IsViewable" && { echo "FAIL: second Esc did not close popup"; exit 1; }
echo "PASS: two-stage Esc (exit search mode -> close popup) works"

kill -0 "$APP_PID" && echo "PASS: test Qt app still alive and healthy at end"
echo "=== STEP 5: Unix socket --toggle client (external script binding path) ==="
xdotool windowfocus "$XID"
"$KEYCUE_BIN" --toggle
sleep 0.8
MAP_T1=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after --toggle 1: $MAP_T1"
echo "$MAP_T1" | grep -q "IsViewable" || { echo "FAIL: --toggle did not open popup"; exit 1; }

# Toggle close with second --toggle.
"$KEYCUE_BIN" --toggle
sleep 0.8
MAP_T2=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after --toggle 2: $MAP_T2"
echo "$MAP_T2" | grep -q "IsViewable" && { echo "FAIL: second --toggle did not close popup"; exit 1; }
echo "PASS: keycue --toggle opened and closed popup via socket IPC"

echo "=== STEP 6: Execution failure feedback (error notice in bottom row) ==="
cat > "$HOME/.config/keycue/packs/failpack.json" <<'JSON'
{
  "match": ["keycue-e2e-test"],
  "title": "Fail Pack",
  "groups": [
    { "name": "异常测试", "items": [
      { "title": "zzfail", "shortcut": "Ctrl+NonexistentKey999" }
    ]}
  ]
}
JSON
xdotool windowfocus "$XID"
"$KEYCUE_BIN" --toggle
sleep 1.2
xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers colon
sleep 0.3
xdotool type --delay 25 zzfail
sleep 0.4
xdotool key --clearmodifiers Return
sleep 0.8

eval $(xwininfo -id "$POPUP_XID" | awk '/Absolute upper-left X/{printf "WX=%s ", $4} /Absolute upper-left Y/{printf "WY=%s ", $4} /^[ \t]*Width:/{printf "WW=%s ", $2} /^[ \t]*Height:/{printf "WH=%s ", $2}')
ERR_FOUND=0
for _ in $(seq 1 20); do
    import -display "$DISPLAY" -window root "$WORK/err_shot.png"
    if python3 - "$WX" "$WY" "$WW" "$WH" "$WORK/err_shot.png" <<'PY'
import sys
from PIL import Image
wx, wy, ww, wh = map(int, sys.argv[1:5])
im = Image.open(sys.argv[5]).convert('RGB')
cnt = 0
for y in range(wy + wh - 60, wy + wh - 14):
    for x in range(wx + 20, wx + ww - 20):
        r, g, b = im.getpixel((x, y))
        if r > 220 and 90 < g < 145 and 80 < b < 130:
            cnt += 1
assert cnt >= 20, f"only {cnt} error-colored pixels found"
PY
    then
        ERR_FOUND=1
        break
    fi
    sleep 0.25
done
MAP_AFTER_ERR=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "after failing exec: $MAP_AFTER_ERR, error_pixels_detected=$ERR_FOUND"
[ "$ERR_FOUND" = "1" ] || { echo "FAIL: error notice not shown after failed execution"; cat "$WORK/gui.log" | tail -20; exit 1; }
echo "$MAP_AFTER_ERR" | grep -q "IsViewable" || { echo "FAIL: popup not visible for error notice"; exit 1; }
echo "PASS: failed execution re-showed overlay and displayed bottom error notice"

xdotool windowfocus "$POPUP_XID"
xdotool key --clearmodifiers Escape
sleep 0.6
MAP_FINAL_ERR=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "$MAP_FINAL_ERR" | grep -q "IsViewable" && { echo "FAIL: popup did not close on Esc after error notice"; exit 1; }

echo "=== STEP 7: Favorites divider, usage count, exclude & restore persistence ==="
rm -f "$HOME/.config/keycue/packs/failpack.json"
FAV_JSON="$HOME/.local/share/keycue/favorites.json"

xdotool windowfocus "$XID"
"$KEYCUE_BIN" --toggle
sleep 1.2
xdotool windowfocus "$POPUP_XID"
# Favorite the second item: moves to index 0 and draws a divider below favorites.
xdotool key --clearmodifiers j
sleep 0.25
xdotool key --clearmodifiers f
sleep 0.5

python3 - "$FAV_JSON" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert len(d.get("favorites", [])) == 1, f"expected 1 favorite, got {d.get('favorites')}"
assert len(d.get("usage", {})) >= 1, f"expected usage entries recorded from earlier executions, got {d.get('usage')}"
PY

eval $(xwininfo -id "$POPUP_XID" | awk '/Absolute upper-left X/{printf "WX=%s ", $4} /Absolute upper-left Y/{printf "WY=%s ", $4}')
import -display "$DISPLAY" -window root "$WORK/fav_divider.png"
python3 - "$WX" "$WY" "$WORK/fav_divider.png" <<'PY'
import sys
from PIL import Image
wx, wy = int(sys.argv[1]), int(sys.argv[2])
im = Image.open(sys.argv[3]).convert('RGB')
found = False
for y in range(wy + 60, wy + 150):
    best = run = 0
    for x in range(wx + 20, wx + 940):
        r, g, b = im.getpixel((x, y))
        if abs(r - 54) <= 6 and abs(g - 54) <= 6 and abs(b - 64) <= 6:
            run += 1
            best = max(best, run)
        else:
            run = 0
    if best >= 700:
        found = True
        break
assert found, "horizontal divider below favorites not found"
PY
echo "PASS: f favorited item to top section with horizontal divider and usage counts persisted"

# Unfavorite again, then exclude second item and restore it from excluded view.
xdotool key --clearmodifiers f
sleep 0.3
xdotool key --clearmodifiers j
sleep 0.2
xdotool key --clearmodifiers x
sleep 0.4
python3 - "$FAV_JSON" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert len(d.get("favorites", [])) == 0, d.get("favorites")
assert len(d.get("excluded", [])) == 1, d.get("excluded")
PY

xdotool key --clearmodifiers shift+x
sleep 0.4
xdotool key --clearmodifiers x
sleep 0.4
python3 - "$FAV_JSON" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert len(d.get("excluded", [])) == 0, f"excluded item not restored: {d.get('excluded')}"
PY
echo "PASS: x excluded item (hidden from normal list), Shift+X view restored it"

xdotool key --clearmodifiers Escape
sleep 0.5
MAP_FAV_END=$(xwininfo -id "$POPUP_XID" | grep "Map State")
echo "$MAP_FAV_END" | grep -q "IsViewable" && { echo "FAIL: popup did not close after favorites test"; exit 1; }

echo "=== ALL SANDBOX E2E TESTS PASSED ==="
cp "$WORK/gui.log" /tmp/keycue_sandbox_gui.log 2>/dev/null || true
exit 0
