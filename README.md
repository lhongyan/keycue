# keycue

类 KeyCue 的 Linux 全局快捷键速查与执行工具（当前适配 KDE / X11）。按全局热键弹出当前应用的快捷键速查网格，支持模糊搜索、拼音/首字母搜索、方向键选择、回车执行菜单动作或模拟按键。

## 功能

- **Qt/KDE 原生应用菜单实时读取**：通过 AT-SPI2（D-Bus）读取目标窗口所属 PID 应用的菜单栏项、快捷键和启用状态，支持子菜单分组。
- **非 Qt/Electron/浏览器快捷键包兜底**：内置 Chrome、Firefox、VS Code/Cursor、JetBrains、DBeaver、Yakuake/Konsole、KWin 全局快捷键、微信、飞书、uTools 常用快捷键表，并自动合并 VS Code/Cursor 的用户 `keybindings.json`（覆盖与解绑 `-command` 均支持）。
- **Raycast 风格深色浮层 UI**：深炭灰半透明圆角面板 + 悬浮阴影、暖橙选中态与搜索聚焦描边、无分组标题的连续两列网格（同组仍相邻排列）、组合键拆分为独立立体键帽（JetBrains Mono Medium 显示按键、Inter + Noto Sans CJK SC Bold/Regular 混排标题）；拼音首字母搜索（如 `xjc` 搜「新建窗口」）与快捷键文本搜索（如 `Ctrl+W`）。
- **多屏居中与固定尺寸**：窗口固定为配置的物理像素尺寸（默认 `1100×640`，1:1 像素不随 DPI 放大），自动出现在**鼠标指针所在显示器**的正中（X11 RandR 显示器矩形 + `query_pointer`，兼容非零偏移的多屏布局）。
- **内部归类与排序**：Qt 应用按顶层菜单（文件/编辑/视图等）归类使相关项相邻（不显示分组标题）；应用专属快捷键包在前；全局快捷键优先读取 `~/.config/kglobalshortcutsrc` 的真实 KWin 绑定（特殊键映射到 XF86 键名执行），读不到时回退内置系统包。普通模式（空搜索）下收藏项置顶（下方有收藏区时用一条横线分隔），其余按使用频率排序（常用分组块与组内常用项靠前）；搜索时按相关性排序，选中状态在按键处理前同步，保证默认回车执行相关性第 1 名；匹配字符与键帽橙色高亮。
- **双通道执行**：AT-SPI 菜单项优先走 `DoAction` 直接触发菜单动作（无需切换焦点、无快捷键菜单命令也可执行），失败时回退 `xdotool` 模拟按键；快捷键包条目走 `xdotool` 激活原窗口并发送按键序列（支持 `Ctrl+K Ctrl+S` 多段组合）。

## 构建

```bash
cargo build --release
```

二进制产物：`target/release/keycue`（单文件二进制，不依赖 Python）。

也可直接从 GitHub Releases 下载预编译产物（裸二进制 `keycue-linux-x86_64` 或压缩包 `keycue-<版本>-linux-x86_64.tar.gz`，附 `sha256sums.txt` 校验）：

```bash
install -Dm755 keycue-linux-x86_64 ~/.local/bin/keycue
```

## 使用（手动运行，不自动安装系统服务）

```bash
./target/release/keycue
```

运行后在后台常驻，无边框弹窗初始隐藏。默认全局热键为 `Alt+Shift+Space`（再按一次关闭）。命令行参数：

- `--toggle`：通过 Unix socket 通知已运行的常驻实例切换弹窗（开/关）；若实例未运行会自动拉起一个后台实例并发送开关请求。手动重复执行不带参数的 `keycue` 也会检测到已有实例并把本次开关请求转发给它（单实例，避免重复抓取热键）。
- `--window-id <XID>`：直接读取指定 X11 窗口对应应用的快捷键并打印（诊断用，不弹窗、不抓热键）。
- `--print-active`：读取当前活动窗口对应应用的快捷键并打印。
- `--exec-title <关键词>`：找到匹配的启用菜单项并执行（测试 `DoAction` 链路用，慎用）。
- `--limit <N>`：打印条数上限（默认 120）。

诊断输出（`atspi_items`、`pack_items`、扫描耗时）打印到标准输出。代码中把 `atspi_items` 读取限定为**只匹配目标窗口 PID 的应用**，不向其它应用发送属性/菜单请求；所有代理均禁用 `GetAll` 属性预取缓存，单次 D-Bus 调用超时 150ms、整棵菜单树扫描预算 650ms 截断。

## 配置

配置文件：`~/.config/keycue/config.toml`（首次运行自动生成）：

```toml
hotkey = "Alt+Shift+Space"
columns = 2
window_width = 1100.0
window_height = 640.0
show_unbound_items = false
```

- `hotkey`：支持 `Ctrl`/`Shift`/`Alt`/`Super` 与字母、数字、F1-F24、Space、Tab 等组合；设为 `"None"` 或空字符串时关闭程序自身的 X11 热键抓取（完全交给外部快捷键守护进程调用 `keycue --toggle`）。
- `window_width` / `window_height`：弹窗物理像素宽高（固定不可拖拽缩放，打开时在鼠标指针所在屏幕居中）。
- `show_unbound_items`：为 `false` 时默认只显示有快捷键的条目；在按 `:` 进入搜索模式后输入任意搜索词时，无快捷键但可 `DoAction` 执行的菜单项也会出现在搜索结果中。

### 交给外部快捷键工具（如 keyd / KDE 全局快捷键）绑定

适合与输入法层、自定义修饰键层共用修饰键（避免 X11 修饰键映射层吞掉组合键）的场景。以 `keyd` 绑定 `Alt+Enter` 为例：

1. `~/.config/keycue/config.toml` 中设 `hotkey = "None"`，然后启动一次 `keycue` 常驻后台。
2. 写一个桥接脚本（如 `~/.local/bin/keycue-bridge.sh`，权限 `755`）：由于 `keyd` 的 `command()` 以 root 身份执行，脚本需降权回桌面用户并带上会话环境再调用 `keycue --toggle`（注意确认使用正确的 `DISPLAY`、用户 UID 对应的 `/run/user/<UID>/bus`）：

   ```bash
   #!/bin/bash
   exec runuser -u <你的用户名> -- env \
       HOME=/home/<你的用户名> DISPLAY=:0 \
       DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/<UID>/bus \
       /home/<你的用户名>/.local/bin/keycue --toggle
   ```

3. `/etc/keyd/default.conf` 的 `[alt]` 段中配置 `enter = command(/path/to/keycue-bridge.sh)`，然后执行 `sudo keyd reload`。修改后按 **左 Alt+Enter** 即可开关弹窗。

自定义快捷键包：在 `~/.config/keycue/packs/*.json` 放 JSON 文件（格式与 `assets/packs/*.json` 一致），可即时生效：

```json
{
  "match": ["my-app-class"],
  "title": "我的应用",
  "groups": [
    {
      "name": "分组",
      "items": [
        { "title": "命令名", "shortcut": "Ctrl+Shift+M", "key": "ctrl+shift+m" }
      ]
    }
  ]
}
```

- `match` 支持精确匹配 `WM_CLASS`（instance/class）或进程名，或前缀 `pattern-*`；`"*"` 表示对所有应用生效（内置系统快捷键包使用）。
- `key` 可选，显式指定传给 xdotool 的键串（不填则由 `shortcut` 转换）。

## 键盘操作

默认进入 Vim 式普通模式，界面无常驻搜索框，只显示快捷键网格：

- **普通模式**：`h` / `j` / `k` / `l`（或方向键 `←` / `↓` / `↑` / `→`）左右上下移动选择（首尾循环：到末项继续向后移动回到首项，在首项向前移动跳到末项）；`Ctrl+F` / `Ctrl+B`（或 `PageDown` / `PageUp`）向下/向上翻页（每次 8 行）；`Tab` / `Shift+Tab` 逐项移动；`Enter` 执行选中项并关闭；`Esc` 直接关闭弹窗。
- **收藏 / 排除（普通模式快捷键）**：
  - `f`：收藏/取消收藏选中项。收藏的条目排在最上方独立区域，与下方列表用一条横线隔开（搜索时仍按相关性排序）。
  - `x`：排除选中项，之后在该应用的正常列表、搜索和 `Tab` 补全中都不再显示。
  - `Shift+X`：切换「已排除列表」视图（右上角有状态提示）；在该视图选中项后按 `x` 即可恢复显示，再按 `Shift+X` 或 `Esc` 返回。
  - 收藏、排除与使用次数按应用（`WM_CLASS` 小写，无则 `WM_INSTANCE`）隔离存储在 `~/.local/share/keycue/favorites.json`（原子写入，每次打开弹窗自动重载）。
- **搜索高亮**：搜索时标题中命中的字符（直接文字/模糊匹配、拼音首字母、全拼）以主题橙色高亮；若命中的是快捷键文本（如 `ctrl+n`），对应键帽文字也会变为橙色。
- **搜索模式**：按 `:`（半角冒号，Shift+`;`）或 `：`（全角中文冒号，兼容中文输入法直接上屏）后，底部栏左下角出现命令行输入提示（无任何外框；无论按的是半角还是全角冒号，提示符统一显示为加粗的英文 `:` 并在右侧留出间距，后接查询文字与光标），实时输入中文、拼音首字母（如 `xjc`）或快捷键过滤；输入时提示符右侧会以暗色文字实时预览下一个补全候选（`[Tab → 候选名]`），按 `Tab` 即可将最匹配的候选标题填入输入行（光标自动移到末尾），搜索模式下用 `↑` / `↓`（或 `Ctrl+B` / `Ctrl+F` 翻页）移动选择，`Enter` 执行选中项，`←` / `→` 编辑搜索文字；按 `Esc` 清空搜索并返回普通模式（不会直接关闭弹窗，在普通模式再按一次 `Esc` 才关闭弹窗）。
- 鼠标点击任意条目同样执行；移动选择时高亮块带约 140ms 的轻量平滑滑动与淡橙尾迹渐隐效果（文字保持清晰不抖动，动画结束后停止重绘、不增加闲置 CPU）。

## 隔离沙箱测试

为避免测试影响真实桌面，仓库提供了完全隔离的端到端测试脚本（`Xvfb` 私有显示 + `dbus-run-session` 私有会话总线 + 私有 AT-SPI 总线/launcher/registryd，测试窗口与配置目录全在临时目录内，退出时自动清理）：

```bash
cargo build
bash scripts/sandbox-test.sh
```

测试脚本自动验证：
1. AT-SPI 菜单扫描提取真实快捷键（不触发 `GetAll` 属性缓存调用）。
2. `DoAction` 直接执行菜单命令（计数器验证）。
3. 快捷键包通过模拟按键执行（组合键计数验证）。
4. 完整 GUI 常驻进程：真实 `XGrabKey` 全局热键弹出/聚焦弹窗 → 拼音 `xjc` 输入过滤 → `Enter` 执行并关闭 → 热键重开 → `Esc` 关闭，且测试应用全程无崩溃。
5. Unix socket `--toggle` 外部触发：打开弹窗、再次触发关闭弹窗。

## 架构与模块

- `src/ipc.rs`：按会话总线地址哈希隔离的 Unix socket（`/tmp/keycue-<uid>-<hash>.sock`，权限 `0600`），处理 `--toggle` 客户端与单实例转发。
- `src/x11.rs`：`x11rb` 全局热键抓取（含 NumLock/CapsLock 掩码，检测 `BadAccess` 冲突报错）、活动窗口属性读取、EWMH 激活弹窗。
- `src/atspi.rs`：`zbus` 直连 AT-SPI2 接口扫描菜单栏树与 `DoAction`。Qt 的 `GetRoleName` 返回空格分隔角色名（如 `"menu bar"`），`GetState` 返回 32 位位掩码字数组，代码内已做对应归一化与位测试。
- `src/packs.rs` / `src/kglobal.rs`：内置 JSON 包、用户目录包（每次打开/扫描实时重读，改 JSON 立即生效）、VS Code `keybindings.json`、KDE `kglobalshortcutsrc` 真实全局快捷键解析。
- `src/exec.rs`：`DoAction` 优先 + 合并单进程链式 `xdotool` 按键回退（超时保护、捕获 stderr 识别 `xdotool` 软失败）；执行失败时弹窗自动弹出并在底部输入行红字提示原因（4 秒自动消失/关闭）。
- `src/search.rs`：`fuzzy-matcher` + `pinyin` 全拼/首字母索引与排序。
- `src/fav.rs`：收藏、排除与使用次数持久化（`favorites.json` 原子读写）及普通模式置顶/常用排序。
- `src/exec.rs`：`DoAction` 优先 + 带超时保护的 `xdotool` 模拟按键回退（按键用单参数 `ctrl+alt+k` 形式传递）。
- `src/theme.rs`：Raycast 风格配色、字体加载（Inter / Noto Sans CJK SC Regular+Bold / JetBrains Mono Medium，缺字体时回退 Hack/文泉驿/Droid Sans）、组合键拆键与按像素宽度省略号截断、分组视觉顺序。
- `src/ui.rs` / `src/main.rs`：eframe 0.38 `logic`/`ui` 回调分离、消息与扫描/执行 worker 线程编排、透明背景圆角面板绘制、RandR 鼠标指针所在显示器居中定位与固定物理像素尺寸下发。

## 性能与资源实测备注（隔离沙箱测量）

在私有 Xvfb + 私有 D-Bus 沙箱中的实测（Xvfb 无硬件 GPU，使用 Mesa llvmpipe 软件 OpenGL 渲染，开销被放大）：

- **扫描速度**：240 个菜单项的 Qt 测试窗口连续 15 次全新 CLI 扫描，`atspi_items` 均为 240，`menu_scan` 中位数约 170–200ms（区间约 80–350ms）；弹窗打开时先用快捷键包即时渲染，AT-SPI 菜单项后台合并刷新。
- **隐藏常驻 CPU**：0.00%。30 次连续开合后线程数稳定（沙箱 71 个线程主要为软件渲染 `llvmpipe` 池），RSS 稳定在约 145 MiB 不持续上涨（其中约 69 MiB 是软件渲染独有的 `libLLVM` 与 `libgallium` 映射；真实硬件 GPU 桌面不含该部分）。
- **打开闲置 CPU**：已修复早期 `scroll_to_rect` 每帧触发滚动动画的问题（改为仅选中项变化时滚动一次、仅扫描期间定时刷新），打开闲置 CPU 从约 767% 降到约 18.5%，进一步关闭搜索框光标闪烁（改为常亮光标）后，隐藏闲置、弹窗打开闲置、输入后闲置三种状态的瞬时 CPU 实测均为 0.000%（不再有任何定时唤醒帧）。
