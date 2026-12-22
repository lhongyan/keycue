# keycue-rs 设计文档（类 KeyCue 的 Linux 全局快捷键速查与执行工具）

日期：2026-12-22
状态：已批准

## 1. 目标与范围

在光标所在的当前应用窗口按下全局热键，弹出该应用快捷键速查表（KeyCue 风格多栏网格），支持模糊/拼音搜索、上下移动选择、回车执行。

- 运行环境：Linux，KDE Plasma 5.27，X11 会话（Wayland 不在第一版范围）。
- 技术栈：Rust 单二进制。GUI 用 `egui` / `eframe`（仅启用 `x11` 后端，`glow` 渲染）；X11 窗口/全局热键用 `x11rb`；AT-SPI2 菜单读取用 `zbus` 直连 D-Bus 接口；按键模拟与窗口激活调用系统已装的 `xdotool`。
- 第一版不做：Wayland 支持、dbusmenu 读取、JetBrains XML keymap 解析、连续长按修饰键触发（KeyCue 的按住 Cmd 模式）。默认使用按下式 toggle 热键。

## 2. 进程与线程模型

常驻进程，内嵌一个 egui 窗口与后台工作线程，线程间用 `std::sync::mpsc` 传递消息，跨线程调用 `egui::Context::request_repaint()` 唤醒 UI。

- **主线程（eframe / egui）**
  - 窗口无边框、置顶、跳过任务栏，尺寸约 `1100×700`，居中显示。
  - 启动时预创建并隐藏（`ViewportBuilder::with_visible(false)`），拦截关闭请求（点关闭时发 `ViewportCommand::CancelClose` 再设 `Visible(false)`，不退出进程）。
  - 弹窗打开期间，第一次渲染内容先来自快捷键包（或上次缓存），AT-SPI 扫描完成后合并结果并刷新。
- **热键线程（x11rb）**
  - 独立 X11 连接到 root window，调用 `grab_key` 监听配置的全局组合键（同时注册基础掩码、`LockMask`、`Mod2Mask` 及其组合，避免 CapsLock/NumLock 干扰）。
  - 收到热键 KeyPress 时，**立即记录当前活动窗口信息**（X11 window ID、`_NET_WM_PID`、`WM_CLASS`、`_NET_WM_NAME`、事件时间戳），再向主线程发 `Toggle` 消息，并向工作线程发 `Fetch { window_context }` 请求。
  - 再按一次热键关闭弹窗（toggle）；如果活动窗口变成了弹窗自身，则视为关闭请求。
- **扫描与执行工作线程（tokio multi-thread runtime）**
  - 执行 AT-SPI 扫描（D-Bus 调用），与 JSON 快捷键包合并去重，经 mpsc 发回主线程刷新。
  - 执行回车命令（`DoAction` 或 `xdotool`）。
- **超时与容错**
  - 单次 AT-SPI D-Bus 调用超时 150ms，单次完整菜单树扫描总预算 600ms（到点截断，返回已收集部分）。
  - 所有节点属性/方法调用失败（如节点被销毁导致 `No such object`）只跳过该子树并记 `debug!` 日志，不向上 panic。
  - 弹窗先显示不等待扫描完成，体感无卡顿。

## 3. 数据模型与快捷键来源

```rust
pub struct ShortcutItem {
    pub group: String,          // 分组，如 "文件" / "标签页"
    pub title: String,          // 显示标题（去掉末尾 "(F)" 助记符）
    pub search_name: String,    // 原始标题（保留助记符等，供搜索）
    pub shortcut: String,       // 规范化快捷键字符串，如 "Ctrl+N"；可为空字符串
    pub enabled: bool,
    pub action: ExecAction,
}

pub enum ExecAction {
    MenuAction {
        bus: zbus::names::UniqueName<'static>,
        path: zbus::zvariant::OwnedObjectPath,
        action_index: i32,
        fallback_key: String,
    },
    Key(String),
}
```

合并去重键：`(group, title, shortcut)`。展示时保持来源分组的先后顺序（同一分组内保持原菜单顺序）。

### 3.1 AT-SPI2 实时菜单源（zbus）

以下所有 D-Bus 接口、路径、方法与属性签名均已通过内省在真机确认：

1. **建立连接**：
   - 在 session bus 上对 `/org/a11y/bus`（接口 `org.a11y.Bus`）调用 `GetAddress() -> String` 获取无障碍总线地址（首次调用可能触发 `at-spi-bus-launcher` 按需启动而瞬时报对象不存在，遇到一次此类错误后 sleep 100ms 重试一次）。
   - 用 zbus 5（关闭默认特性，只开 `tokio` + `proxy` feature）的 `ConnectionBuilder::address(addr)` 建立到 a11y bus 的连接；worker 线程跑 `tokio` multi_thread runtime，所有 D-Bus 调用统一套 `tokio::time::timeout`。
   - a11y 无障碍树根：服务 `org.a11y.atspi.Registry`、对象路径 `/org/a11y/atspi/accessible/root`（`/org/a11y/atspi/registry` 只有 Registry 接口，不实现 Accessible）。
2. **按 PID 匹配应用**：
   - 对根调用 `GetChildren()`（返回类型标注为 `Vec<(String, OwnedObjectPath)>`，D-Bus 签名 `a(so)`，元组顺序为 `(bus_name, object_path)`；若 `bus_name` 为空字符串则继承父节点 bus_name）。
   - 对每个应用根节点，用 a11y bus 上的 `org.freedesktop.DBus` 调 `GetConnectionUnixProcessID(bus_name)` 得 PID，与目标窗口 `_NET_WM_PID` 匹配。匹配不到时回退匹配 `WM_CLASS` / application `Name`（大小写不敏感子串）。
3. **受控树遍历**（`org.a11y.atspi.Accessible` 已确认签名）：
   - `GetChildren() -> Vec<(String, OwnedObjectPath)>`、`GetRoleName() -> String`、`GetState() -> Vec<u32>`、`GetInterfaces() -> Vec<String>`。
   - `Name` 属性（`String`）、`ChildCount` 属性（`i32`），通过 zbus `Proxy::get_property` 读取。
   - `GetState() -> Vec<u32>` 中包含数值 `8` 表示 `Enabled`（实测 `pyatspi.STATE_ENABLED == 8`）。
   - 容器角色集合：`application`、`frame`、`window`、`dialog`、`panel`、`filler`、`root-pane`、`scroll-pane`、`viewport`、`menu-bar` 时继续向下找菜单栏。
   - 进入 `menu-bar` 后，只允许沿 `menu-bar`、`menu`、`popup-menu`、`menu-item`、`check-menu-item`、`radio-menu-item`、`separator` 递归；其它角色（`document-web`、`table`、`list`、`tree` 等）一律剪枝。
4. **叶子菜单项**（`org.a11y.atspi.Action` 已确认签名）：
   - 先通过 `GetInterfaces()` 确认含 `"org.a11y.atspi.Action"`。
   - 优先调一次 `GetActions()`（D-Bus `out a(sss)`，返回 `Vec<(String, String, String)>`，每项 `(action_name, description, keybinding)`；一次往返拿全快捷键。本机 pyatspi 的 `get_actions` 报错只是 Python GI 包装函数缺失，底层 D-Bus 方法存在）。若 `GetActions` 失败则回退读属性 `NActions`（`i32`）+ `GetKeyBinding(index: i32) -> String`。
   - 叶子角色为 `menu-item` / `check-menu-item` / `radio-menu-item` 且无菜单子节点；顶层菜单栏直属菜单项（如 `文件(F)` 的 `Alt+F` 助记键）只作为分组名，不作为独立条目。
   - `action_index` 取第一个 `keybinding` 非空的 action 索引（全空则取 `0`）；`shortcut` 取该非空 keybinding（或空串）。
   - 执行用 `DoAction(index: i32) -> bool`（`org.a11y.atspi.Action`）。

### 3.2 快捷键包源（JSON）

- 内置包放在 `assets/packs/*.json`，用 `include_str!` 编译进二进制。用户自定义包放 `~/.config/keycue/packs/*.json`（启动时与每次弹窗打开时加载，文件变化即时生效）。
- JSON 结构：
  ```json
  {
    "match": ["google-chrome", "chrome"],
    "title": "Chrome",
    "groups": [
      {
        "name": "标签页",
        "items": [
          { "title": "关闭标签页", "shortcut": "Ctrl+W", "key": "ctrl+w" }
        ]
      }
    ]
  }
  ```
  - `match`：匹配 `WM_CLASS` 实例名/类名或进程 basename（大小写不敏感）。
  - 可选 `key`：显式指定传给 xdotool 的按键串；不填则由 `shortcut` 转换。
- 内置覆盖四类（第一版预置精简常用表，各 20~60 条，确保实用）：
  - 浏览器：Google Chrome、Firefox（标签页、导航、页面操作、开发者工具）。
  - 开发工具：VS Code / Cursor、JetBrains IDEA 等（通用默认键位）、DBeaver 常用键。
  - 终端 / 系统：Yakuake、Konsole、KWin 常见全局快捷键（如切窗口、桌面切换等，标明为系统快捷键）。
  - 国产通讯与工具：微信 Linux、飞书 / Lark、uTools。
- **VS Code / Cursor 用户配置同步（第一版包含）**：
  - 读取 `~/.config/Code/User/keybindings.json` 和 `~/.config/Cursor/User/keybindings.json`（若存在）。
  - 用轻量 JSONC 清洗（去除 `//` 与 `/* */` 注释、尾随逗号，注意保留字符串内部的 `//` 或逗号——用状态机字符扫描而非正则粗暴删除），解析为 `[{ key, command, when? }]`。
  - `command` 作为 `title`（若内置表里有 command id 到中文名的映射则显示中文名 + 原名，否则用 command id），`key` 转标准显示格式（`ctrl+shift+n` → `Ctrl+Shift+N`）与 xdotool 格式。
  - 支持 chord（空格分隔的两段键，如 `"ctrl+k ctrl+s"`）：显示保留空格分隔，执行时拆成多次 `xdotool key` 顺序发送。
  - 同名 command 以用户 keybindings.json 中的条目为准（用户条目排在前面并覆盖内置同 command 项）。

## 4. KeyCue 式界面与交互（egui）

- **外观**：
  - 深色半透明圆角面板（`egui::Frame` 圆角填充），顶部标题行（应用名 + 匹配来源说明）+ 搜索框。
  - 中文字体：启动时按顺序尝试加载 `/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc`、`/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc`、`/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf`，插入 egui 字体族，避免中文方框。
- **网格与分组**：
  - 为了方向键导航严格可预期，采用固定列数 `N`（默认 3，可配置，宽窗口可调 4）的均匀网格，条目按过滤后的扁平列表行优先排列（索引 `i` 位于第 `i / N` 行、第 `i % N` 列）。条目中显示分组小标签或分组名徽标 + 命令名（左）+ 快捷键胶囊（右），既保留分组信息又保持网格规整。
  - 选中项高亮背景 + 外框描边；禁用的项文字暗色；无快捷键的项快捷键位置留空（仅在搜索非空时进入结果，或设置项 `show_unbound_items` 默认 `true` 控制无快捷键项是否常驻——默认 `false`，即默认只显示带快捷键项，搜索时同时返回无快捷键项，更符合「快捷键速查」定位；此行为在实现中做成常量/配置项并配测试）。
- **搜索**：
  - 匹配字段：`title`、`search_name`、`group`、`shortcut` 字符串本身（输入 `ctrl+s` 或 `ctrl` 也能搜快捷键！）。
  - 匹配算法：`fuzzy-matcher` 的 SkimMatcherV2 打分；额外支持中文拼音与首字母缩写（用 `pinyin` crate 预计算 `title` 的全拼无调字符串与首字母串，查询串若是纯 ASCII 则同时与拼音串做子串/fuzzy 匹配）。
  - 排序：有快捷键的排前面，模糊分高的排前面，同分保持原顺序。
- **键盘交互**（在 `ui.update` 早期统一处理，避免 TextEdit 吞键）：
  - `↑` / `↓`：索引 `-N` / `+N`（clamp 到有效范围，不跨行乱跳）。
  - `Tab` / `Shift+Tab`：索引 `+1` / `-1`。
  - `PageUp` / `PageDown`：索引 `±N*3`。
  - `←` / `→`：留给搜索框移动文本光标（当输入框聚焦时）。
  - `Enter`：执行当前选中项。
  - `Esc`：关闭弹窗（并清空本次搜索输入，恢复焦点前状态）。
  - 自动 `ScrollArea` 滚动使选中项可见（用 `scroll_to_rect` 保证选中条目矩形可见）。

## 5. 执行流程

回车触发后按顺序执行：

1. 弹窗隐藏（`ViewportCommand::Visible(false)`），清空搜索框。
2. 工作线程收到执行请求：
   - `MenuAction`：用 zbus 在 a11y 连接上对 `(bus, path)` 的 `org.a11y.atspi.Action` 调 `DoAction(action_index)`，若返回 `Ok(true)`，执行完成（无需激活原窗口焦点，菜单命令直接触发）。
   - 若 `DoAction` 报错或返回 `false` 且 `fallback_key` 非空：走模拟按键流程。
   - 模拟按键流程：
     1. `xdotool windowactivate --sync <original_wid>`（带超时，若窗口已不存在则记录 warn 并终止）。
     2. 将 `shortcut` / `key` 转成 xdotool 键串（映射表如 `Del`→`Delete`、`Esc`→`Escape`、`PgUp`→`Page_Up` 或直接用 `Prior`/`Next`，`Return`/`Enter`→`Return`，普通字母数字转小写并加修饰键前缀 `ctrl+`/`shift+`/`alt+`/`super+`）。
     3. 按空格拆分成多个 chord 段，逐段执行 `xdotool key --clearmodifiers --window <original_wid>`？——**不**，`--window` 在某些应用会被忽略，应不带 `--window` 发向当前焦点窗口（前一步已 `--sync` 激活原窗口），并在段与段之间 `sleep 40ms`。

## 6. 热键与配置

- 配置文件 `~/.config/keycue/config.toml`（首次运行若不存在则生成默认文件）：
  ```toml
  hotkey = "Alt+Shift+Space"
  columns = 3
  window_width = 1100.0
  window_height = 700.0
  show_unbound_items = false
  ```
- 热键解析器把 `Alt+Shift+Space` 解析为 keysym + modifier mask（用 `x11rb::keysym` 常量映射表 + 常见键名映射，含字母数字、F1-F24、Space、Tab、Return、Esc、方向键、标点等），转成 X11 keycode 后用 `x11rb` 的 `grab_key` 在 root window 上抓键。

## 7. 窗口属性与 KWin 兼容

- 通过 eframe `ViewportBuilder` 设置 `with_decorations(false)`、`with_always_on_top()` / `WindowLevel::AlwaysOnTop`、`with_visible(false)`、`with_resizable(false)`。
- 窗口显示后设置 `_NET_WM_STATE` 含 `_NET_WM_STATE_ABOVE`、`_NET_WM_STATE_SKIP_TASKBAR`（如 winit builder 已支持则直接用 winit/egui 能力），位置居中于屏幕可用区域。
- 由于弹窗由后台进程在收到 X11 热键事件后显示，向窗口属性设置 `_NET_WM_USER_TIME` 为热键 KeyPress 的服务器时间戳，并调用 `ctx.send_viewport_cmd(ViewportCommand::Focus)` 请求键盘焦点（X11 下 winit 会发激活请求，时间戳新鲜则 KWin 允许激活）。
- 验证兜底：若发现 KWin 防焦点窃取导致搜索框收不到按键，热键线程可直接通过 X11 向弹窗窗口调 `set_input_focus`（`x11rb::protocol::xproto::set_input_focus` 或发 `client_message` 让 KWin 激活），实现时实测验证并选用稳定方案。

## 8. 模块划分

- `src/main.rs`：入口、runtime 初始化、线程编排、eframe 启动与 App 生命周期。
- `src/config.rs`：配置结构、默认值、`config.toml` 读写。
- `src/model.rs`：`ShortcutItem`、`ExecAction`、`WindowContext`（wid、pid、wm_class、title）等共享类型。
- `src/x11.rs`：x11rb 封装——root window 热键抓取、读取 `_NET_ACTIVE_WINDOW` / `_NET_WM_PID` / `WM_CLASS` / `_NET_WM_NAME`、发送激活窗口 client message、获取热键事件时间戳。
- `src/atspi.rs`：AT-SPI2 zbus 连接与受控菜单树遍历，产出 `Vec<ShortcutItem>`（含 `DoAction` 执行函数）。内部定义 minimal D-Bus proxy（`#[zbus::proxy(...)]` 只声明用到的接口方法，减少高层 crate 依赖不确定性）。
- `src/packs.rs`：内置 JSON 包解析、用户目录覆盖合并、`keybindings.json`（JSONC）解析、应用匹配逻辑。
- `src/keys.rs`：快捷键显示规范化、解析为 xdotool 参数（修饰键 + keysym 映射、chord 拆分）。
- `src/search.rs`：模糊匹配 + 拼音索引 + 排序 + 网格导航索引计算（纯函数，便于单元测试）。
- `src/ui.rs`：egui 界面渲染、中文字体加载、键盘事件处理、消息收发与状态机。
- `src/exec.rs`：执行入口（调 `DoAction` 或 `xdotool windowactivate` + `key`），带超时与错误日志。

## 9. 测试与验收

- `cargo test` 单元测试覆盖：
  - `keys.rs`：Qt 快捷键（`Ctrl+Shift+N`、`Del`、`Alt+Return`、`F2`、`Ctrl+K Ctrl+S`）到显示格式与 xdotool 参数的双向转换，无效字符串容错。
  - `packs.rs`：内置包 JSON 全部可解析、无空标题/空快捷键、JSONC 注释与尾逗号清洗（含字符串内 `http://...` 和注释标记不误删）、用户覆盖合并去重、WM_CLASS 匹配优先级。
  - `search.rs`：子串与模糊搜索排序、拼音首字母匹配中文菜单（`xjc` 命中「新建窗口」）、无快捷键项在搜索时出现/不搜索时隐藏规则、网格索引上下移动边界。
  - `config.rs`：默认配置生成与热键字符串解析。
- 构建验收：`cargo build --release` 无错误通过，`cargo clippy` 无高危警告（或关键警告清零）。
- 端到端桌面手工验收清单（需真实桌面，由代理自动运行测试脚本或直接运行二进制配合日志验证，必要时请用户按热键确认）：
  1. 进程启动后常驻、不弹多余窗口、日志正常。
  2. 聚焦 Dolphin 按 `Alt+Shift+Space` 弹出窗口，搜索框有焦点，能列出 `文件` 等分组下的 `Ctrl+N`（新建窗口）等真实快捷键。
  3. 输入 `xjc` 或 `新建` 过滤出「新建窗口」，按 `↓` 移动选中项，回车后 Dolphin 执行对应菜单动作（选无害项验证，如切换视图/新建标签页后手动关闭标签页清理，测试时不点「删除」等破坏性项）。
  4. `Esc` 关闭弹窗且焦点回到原应用。
  5. 聚焦 Chrome 弹出时至少显示快捷键包内容，回车执行一条无害快捷键（如 `Ctrl+L` 聚焦地址栏）验证 `xdotool` 链路。

## 10. 风险与回退

- **AT-SPI 节点不响应或签名差异**：实测确认 a11y 总线上存在对某些 `GetRoleName` 请求长时间不返回的应用节点，因此**每一个** a11y D-Bus 调用都必须套 `tokio::time::timeout(150ms, ...)`（含 `GetConnectionUnixProcessID`），整体扫描套 600ms 预算；类型签名已在设计阶段内省钉死（见 3.1），若有出入立即用内省 XML 修正并加测试。
- **zbus runtime**：明确启用 zbus 的 `tokio` feature，worker 用 `tokio::runtime::Runtime`（multi_thread）运行扫描与执行 future，超时也基于 `tokio::time::timeout`。
- **KWin 焦点/输入框中文 IME**：第一版搜索框支持 ASCII/拼音搜索和中文直接粘贴/输入；若 egui 在 X11 下 IME 候选框定位异常，拼音首字母搜索（`xjc`）是可靠的无 IME 依赖路径。

## 附录：实现与沙箱实测修正（2026-12-22）

实测实现阶段确认以下底层细节并已反映在代码中：

- Qt `GetRoleName` 原始 D-Bus 返回空格分隔角色名（`"menu bar"`、`"menu item"`），代码用 `norm_role` 统一转连字符。
- Qt `GetState()` 返回的 `au` 是 32 位位掩码字（word0 的第 8 位 `1<<8` 表示 Enabled），不是枚举值列表。
- 快捷键提取优先用属性 `NActions` + `GetKeyBinding(i)`（Qt 的 `GetActions` 三元组中 keybinding 字段为空）。
- 禁用 zbus 代理的 `GetAll` 属性预取缓存（`CacheProperties::No`），且只与 PID 匹配目标窗口 `_NET_WM_PID` 的应用进程通信（PID 查询通过 a11y 总线的 `org.freedesktop.DBus` 守护进程完成，不向非目标应用发任何 AT-SPI 消息）。
- AT-SPI 应用菜单桥懒加载：a11y 注册器上存在事件监听（`RegisterEvent`）时 Qt 应用才实例化 AT-SPI 菜单树。
- `xdotool key` 组合键必须以单个参数 `ctrl+alt+k` 传入（拆成多个参数会变成依次按下三个独立按键）；调用子进程全部加超时与 kill 保护，避免无 WM 环境下 `--sync` 卡住。
