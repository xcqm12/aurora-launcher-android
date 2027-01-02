# Aurora Launcher · 安卓线

Android 上直接 `dlopen libjvm.so` 起**进程内 JVM** 跑 Minecraft 26.4.1 的启动器：Rust 后端 + 自编 bionic 原生层 + SDL 官方窗口层 + 自研屏上虚拟按键层。不 exec 外部进程、不要求手机装 Java、不复制任何 GPL / LGPL / AGPL 启动器的代码，本仓库自己写的部分按 MIT 开源。

这条线想说的是那半句站得住的话：**MIT 许可、纯自研、Rust 进程内 JVM 架构的 26.4+ 启动器**——不是「首个跑 26.4 的启动器」（安卓生态里已有 GPL / AGPL 系的实现，逐条见[来源与许可](#来源与许可)）。真正独有的是分阶段记账的启动链、按 `javap` 枚举出来的原生库清单、渲染档位数据表，以及这一层：**触屏 → SDL 鼠标 / 键盘事件的注入层**——MC 的事件契约是照它自己的字节码数出来的，SDL 的事件结构布局是照上游头文件逐字段对出来的，不是猜的。

## 仓库与下载

这条安卓线是**独立仓库**。它原来是桌面版仓库里的 `aurora-launcher-android` 分支，2027-01-01 拆成独立仓，34 个安卓提交连着祖先历史一起搬过来，桌面仓的分支列表里已经不再有它。两条线共用同一份 Rust 后端，只在启动链上分叉。

| 线 | GitHub | Gitee |
| --- | --- | --- |
| **安卓线（本仓库）** | <https://github.com/xcqm12/aurora-launcher-android> | <https://gitee.com/xcqmtd/aurora-launcher-android> |
| 桌面线 | <https://github.com/xcqm12/aurora-launcher> | <https://gitee.com/xcqmtd/aurora-launcher> |

- 分发下载页（APK 与安卓 Java 运行层索引）：<https://aurora.qlm.org.cn/>，运行层索引 <https://aurora.qlm.org.cn/download/runtimes/android/aurora-android-jre-index.json>
- 在线 Wiki：<https://aurora.qlm.org.cn/wiki/>
- 版本只发 **`android-*`** tag，绝不蹭桌面的 `v*`——原因写在[踩到了什么坑](#踩到了什么坑)
- 历史版本更新记录：[RELEASE_NOTES.md](RELEASE_NOTES.md)

## 现在能做到什么

下面这些是**已经在真机上量出来**的（测试机：25102RKBEC，Adreno 840，Android 17，arm64-v8a，2608×1200，Minecraft 26.4.1，序列号 `ff56b154`）：

- **进程内 JVM 跑通**：`dlopen libjvm.so` → `JNI_CreateJavaVM` → 反射调用 `net.minecraft.client.main.Main`。运行层按 Termux 口径的 `aarch64` / `arm` 索引下载官方 OpenJDK（sha512 校验后解到 `<数据目录>/android-runtime/jre<主版本>-<abi>/`），并按实例版本 JSON 挑 Java 大版本：26.4.1 要 25、1.20.5–1.21.x 要 21、1.17–1.20.4 要 17——索引里 17 / 21 / 25 三档都是双 ABI（`aarch64` + `arm`）。
- **十颗致命原生库点齐**：core / opengl / stb / vma / openal / freetype / shaderc / spirv-cross / jnidispatch / SDL3。清单是照 MC 自己的 `NativeLibrariesBootstrap` 用 `javap -c` 数出来的——`liblwjgl_vma.so` 就是这样多出来的第十颗，因为七个 loader 里只有 `tryLoadingVulkan()` 自带 catch，缺任何一颗都当场致命，所以预检放在创建 JVM 之前。
- **窗口层成立**：自编 bionic 版 `libSDL3.so` + 原样 vendor 的 SDL 官方 Java 胶水，真机日志 `Created window using SDL video driver: android`。游戏 boot 跑在 SDL 的 `SDLThread` 上，`SDL_CreateWindow` / 上下文切换 / 渲染循环同线程——这是桌面端的形状。
- **第一帧真的上屏了，而且真的玩到了**：整条链路跑到主菜单，再进第一人称世界——系统 Vulkan 可用（`Using graphics backend Vulkan … Adreno Vulkan Driver`）、swapchain 建成、全景在转、触摸有响应、`SDLThread` 持续高 CPU；进世界之后 `破坏` 按下去有反应、`背包` 打开的是生存物品栏，一轮里 `exited due to signal 11` 为 0。代价是启动器必须自己补做 26.x 的 asset 预取：26.x 用 LinkFS 把 `assets/objects` 挂成只读、游戏自己不下东西，所以由启动器按版本清单先下齐。
- **默认档就是 HotSpot 的分层编译**：属性一个都没设的常规启动，回执 `java.vm.info=mixed mode`，F3 同一屏读到 **`79 fps` / `Server: Integrated @ 5.1/50.0 ms`**（这条链上每一步的读数与前后对照在[修复了哪些问题](#修复了哪些问题)）。
- **横屏在真机上改对了**：钉死方向（清单 + `setOrientationBis` 都固定 landscape）只是第一层；第二层是本仓库自写的 Vulkan Surface 垫片，只拦 LWJGL 与 `SDL_Vulkan_LoadLibrary` 的取址入口，把 `currentTransform` 归一成 `IDENTITY`、`supportedTransforms` 收窄到只剩 `IDENTITY`，让游戏没有「需要预旋转」这个选项。
- **触屏能玩**：屏上虚拟按键 + 鼠标指针 + 可自定义键鼠映射（108 键随便绑，按钮还能自己加、位置大小自己摆），**绘制、绑定和布局编辑都在真机截图与 `aurora-input` 日志里对过账**；开合成台 / 背包时浮层会自己从摇杆档切到指针档，ESC 之后切回来。
- **模组加载器：Fabric 与 Forge 都在真机上有画面了**。Fabric 26.4.1 / loader 0.20.1 走 `Created window using SDL video driver: android` 到主菜单；**Forge 26.4.1 / 68.0.4 走得更远**——主菜单写着 `Forge Beta 68.0.4 (2 mods loaded)`，新建世界 `Loading terrain…` 之后人真的进了世界（`Player joined the game`），安装产物 sha1 与宿主逐字节相同，全程 APK 里没有 exec 过 java。这一步差的是两件启动器侧的事：加载器版本 JSON 里的 `--add-modules` 一类模块参数在进程内 JVM 上本来一条都不生效（没有 `libjli`），以及 `main.invoke` 之前原生线程的 TCCL 是空的——详见[修复了哪些问题](#加载器版本-json-里的模块参数其实一条都没生效过因为我们没有-libjli)。**NeoForge 按未验记**（同一条通道，但它那份 JSON 里的 `--module-path` 我们明确不翻译），**OptiFine 官方最新只到 26.3**，而 26.3 已经落在跑通的 SDL 那一代上——卡它的是安装器（要反射调 `optifine.Installer.doInstall`），不是 glfw。运行层这边 8 / 17 / 21 / 25 四档都是双 ABI，`pick_entry_for` 按实例要求的 Java 主版本取「够用的里面最小那份」，所以 1.12.2 现在装到的是 Java 8 而不是被顶成 17。
- **崩溃可见性**：这条路上一切可见性通道都被 ROM 掐着（crash buffer 空、无 dropbox、`run-as` 不可用、hs_err 默认落在 CWD `/`），所以自己在原生侧接信号（`sigaltstack` + `sigaction`），解析 `/proc/self/maps` 把现场还原成「哪颗 `.so` + 文件偏移」。判据是「交回原 handler 前后 pc 有没有被挪走」而不是「调用返回了没有」——HotSpot 的 safepoint 轮询与隐式空检查本来就是靠改现场恢复再正常返回的，旧判据把这类可恢复信号当成死局补一发 `_exit(139)`，round D 那 22 次「崩」其实是启动器杀的。

同一轮还加了**低负载 `options.txt` 预设**：第一次启动时按《Minecraft》自己的写格式（`键:值`，读侧是 `Splitter.on(':').limit(2)`）补 20 项手机友好的值，其中 `inactivityFpsLimit:minimized` 是关键的一条——默认值 `afk` 会让游戏在 60 秒没有输入时把帧率上限压到 `min(framerateLimit, 30)`、600 秒压到 10，手机上「盯着屏幕看两秒就变幻灯片」就是它。预设**只补玩家没设过的键**，且靠一个 stamp 文件保证覆盖只发生一次；要关掉对照：`setprop debug.aurora.lowload 0`，要强制重来：`force`。

## 屏上操作层（虚拟按键 + 鼠标指针）

MC 26.4 的 `SDLEventHandler.pollEvents()` 只分派这几类事件：`KEY_DOWN`/`KEY_UP`（768/769）、`TEXT_EDITING`/`TEXT_INPUT`（770/771）、`KEYMAP_CHANGED`（772）、`MOTION`/`BUTTON_DOWN`/`BUTTON_UP`/`WHEEL`（1024–1027）、`DROP_*`（4096/4098/4099）。**没有触屏分支**——所以「能点、能挖、能打怪、能打字、能开作弊」只能靠合成鼠标 + 键盘事件，这一层干的就是这件事。

三个通道必须同时喂，少一个就是静默失败（这三条都是照字节码与头文件核对出来的）：

| 通道 | 谁在读 | 只喂这一种的后果 |
| --- | --- | --- |
| 事件队列 `SDL_PushEvent` | `pollEvents()` 的分派表 | `InputConstants.isKeyDown` 不看队列——走路键时好时坏 |
| 状态数组 `SDL_GetKeyboardState()` | `InputConstants.isKeyDown` 每帧轮询 | 队列喂了也没用——按住类动作（疾跑、潜行、持续挖方块）不生效 |
| 全局修饰键 `SDL_SetModState()` | 鼠标事件的按钮修饰位现问这里 | 按键事件里的 `mod` 字段不算数——Shift+点击这类别名对不上 |

同理，`MouseHandler.onMove(window, x, y, dx, dy)` 在指针抓取状态下用 `dx/dy`、没抓取时用 `x - xpos`，所以视角拖动与菜单点选**必须同时给绝对坐标和相对位移**，只给一种就会「转视角正常但点不准」。文本也不能逐键发 `KEY_DOWN`：`TEXT_INPUT` 才是输入法那条路，而且 `SDL_AddEvent` 会接管并 `SDL_free` 事件里的文本指针——所以字符串用 `SDL_malloc` 分配、交出去之后绝不自己释放。

### 屏幕上看得见、改得动的东西

- **两种模式**，右上角一颗 chip 切换，状态存 SharedPreferences：
  - **操作**：左下摇杆走路，空白处拖动转视角；右手区是「破坏 / 放置 / 跳跃 / 潜行 / 疾跑 / 飞行」，顶部一排快捷栏 1–9 与滚轮 ±，底边一排界面键（背包 / 聊天 / 指令 / 暂停 / 丢弃 / 调试 / 视角）。
  - **指针**：拖动移动红色十字光标（会按实测窗口尺寸换算 View 像素 → 窗口像素），单击 = 左键，双指上下滑 = 滚轮一格。菜单里的确认、滑块、重命名全靠它。
- **开界面自动换档**：合成台 / 背包一开，摇杆档那种「一次点击 = 拖镜头」在菜单里点不动任何东西，所以浮层读 SDL 的窗口状态自动切到指针档，界面关掉再切回摇杆档。判据不读 MC，读 `nativeWindowGrab()` 打包过来的位——**bit 16（relative mode）才是这台设备上真正变化的那位**，只看 `SDL_GetWindowMouseGrab` 永远判不出来，所以两者取或。起步还有一条校准：没在这台设备上见过「抓着」之前先落指针档，否则浮层停在摇杆档连菜单都点不动（第一版就是这么失败的）。手动点那颗 chip 会置 `autoFollowGui=false` 脱离自动，免得玩家刚按下「操作」又被界面事件抢回去。
- **27 条内置动作，5 个分组**（移动 / 姿态 / 交互 / 界面 / 快捷栏）。点面板里任意一行 → 从**一把 108 键的键盘**里挑一颗换绑定（功能 16 / 主键 61 / 编辑 6 / 方向 4 / 小键盘 17 / 媒体 4，另给 3 颗鼠标键），键帽按物理分区一排一排摆、每排横向滚动；长按一行 = 恢复该条默认；「内置键位全部恢复默认」只回内置那 27 条，玩家自己加的按钮留着。
- **按键自己摆、按钮自己加**（2027-01-02 已在真机验过：选中、拖拽、改大小、删除、新增并按下真的发出绑的那颗键）：面板 →「布局编辑」进来之后，键帽**可拖动挪位置、拖右下角改大小、点右上角 × 删除**，选中后再原地按一下才弹键表换键（拖出去那一指算挪位置，不算换键）；「＋新增」造一颗玩家自己的按钮——先起名、再从同一张 108 键表里挑键，**挑中键才真的落到布局上**，取消不会留下一颗按了没反应的死键。位置按**占安全区宽高的比例**存盘，转屏 / 换分辨率 / 改缩放都不会把按钮留在屏外或系统栏底下；没编辑过的设备仍走写死的出厂几何，画面一个像素都不变。自定义按钮的 id 是 `cu-` 前缀，但它和内置那 27 条**共用同一张覆盖表、同一个 `nativeAction`**，所以键语义仍然在 Rust 侧、仍然被 `cargo test` 覆盖。

```text
108 键就是这一张表（面板里的排布与分区同名，逐颗给的是《Minecraft》认的那条 scancode）
  功能键      Esc  F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12  打印  滚动锁  暂停键     16
  主键·数字行   `  1 2 3 4 5 6 7 8 9 0  -  =  退格                                  14
  主键·上排     Tab  Q W E R T Y U I O P  [  ]  \                                   14
  主键·中排     大写锁  A S D F G H J K L  ;  '  回车                                13
  主键·下排     左 Shift  Z X C V B N M  ,  .  /  右 Shift                          12
  主键·底排     左 Ctrl  左 Win  左 Alt  空格  右 Alt  右 Win  菜单键  右 Ctrl         8
  编辑键      插入  Home  PgUp  删除  End  PgDn                                     6
  方向键      上  左  下  右                                                        4
  小键盘      Num 锁  除  ×  −  ＋  数字回车  7 8 9  4 5 6  1 2 3  0  .              17
  媒体键      静音  音量 +  音量 −  播放/暂停                                        4
                                                                        合计 = 108
```

主键盘的 1 与小键盘的 1 是**两颗不同的 scancode**（30 与 89），《Minecraft》那边也分开认（`INPUT_K_1` / `INPUT_K_KP_1`），所以两排都得给出来、不能合成一排。媒体键那几颗编号超出 255，走的是键码规则里 `SDLK_SCANCODE_MASK` 那一支——这也是它们以前进不了候选表、现在绑得出去的原因。
- **「可执行操作」直接列在屏幕上**：数据源是 Rust 里的动作目录（`nativeActionCatalog()` 出一份 JSON，含中文名、一句说明、当前绑的键、按住还是点按、全部候选项），Kotlin 侧只负责渲染。所以面板上写着什么键，按下去发出去的就是什么键——不存在第二套真相。键帽右上角印的是**这颗实际发的键**（`背包 E`、`丢弃 Q`、`调试屏 F3`…），动作目录读不到时只显示中文名、不瞎猜一个键。
- **聊天 / 指令 / 开作弊**：面板里点「聊天」或「指令」会弹我们自己的输入框（指令预填 `/`），下面一排预设能一键填好——创造 / 生存 / 死亡不掉落 / 白天 / 和平 / 晴天 / 清怪 / `op`（只填不发，`/op` 要玩家名，看一眼再改比盲发安全）；发送排的是三步事件——开聊天框 → `TEXT_INPUT` 发文本 → 回车提交。开作弊的官方入口（暂停 →「对局域网开放」→ 允许作弊 → 创建局域网游戏）就写在输入框下面，从「暂停」那颗键进得去。
- **飞行**：MC 里飞行是连点两下跳跃，间隔太短会被并成一次、太长就真跳了一下，所以这一颗不放在动作目录里（没有对应的键），由 Kotlin 侧按 90 ms 节奏发。
- **手感可调**：视角灵敏度、单次拖动上限（防甩飞）、摇杆死区、按钮与字体缩放、上下视角反转。
- **诊断行**：面板里有「注入层状态」，屏幕上也常驻一行——窗口 ID、窗口尺寸、光标位置、正在按住哪些槽位、改过几个键位、当前灵敏度。真机上一眼能看出「没接上 SDL」还是「接上了但窗口还没建」。
- **兜底**：退到后台、下拉通知栏、失焦都会 `nativeReleaseAll()` 松开所有按住项并清修饰键——MC 收不到 UP 就会永远卡在下行状态，这是这类注入层最容易踩的坑。窗口失焦时那条「自动换档」的信号也不作数（弹通知、下拉状态栏都会让 MC 暂时放开相对模式，那不是玩家开了界面），判据是 `hasWindowFocus()`。

### 这一层怎么验的

```bash
cd src-tauri
cargo test --offline --lib android_input          # 21 个测试：事件布局偏移、键码规则、摇杆算式、映射往返、目录 JSON、108 键表完整性、自定义按钮往返
cd src-tauri/gen/android && ./gradlew --offline :app:compileArm64ReleaseKotlin   # 布局编辑与键位表都在 Kotlin 侧，编译门归这条
cargo check --offline --target aarch64-linux-android --lib
cargo check --offline --target armv7-linux-androideabi --lib   # Windows 的 cargo check 默认根本不编译 cfg(target_os = "android")，32 位那遍才是门
```

桌面端整仓 `cargo test --offline --lib` 是 **292 个用例，287 passed / 5 ignored**（2027-01-02 实跑，含 GLFW 闸门、加载器 JVM 参数与模块属性翻译、Java 8 运行层、加载器标签与版本 JSON 一致性、键位表与自定义按钮这五批各 3–5 个用例；比上一版少 1 条是删掉了 `launch.rs` 里那个连写两遍的 `#[test]`）。把语义放在 Rust、几何与绘制放在 Kotlin，正是为了让这套映射逻辑能被 `cargo test` 覆盖到——事件结构 128 字节、各字段偏移、可打印键码规则、`SDL_BUTTON_MASK(X) = 1u << (X - 1)` 这些断言都在桌面测试里钉着。这一轮它确实抓到过一个真错：HID 使用表里字母是**按字母序**排的（A=4…Z=29），所以 Q=20、R=21、T=23，而按键盘物理位置猜出来的 16/17/19 会静默把「聊天」键发到别的键上——编译过、不报错、真机上就是不对。

真机这一侧只看两样东西：**日志原文**和**截图**。帧率一律以 F3 截图为准（`dumpsys gfxinfo` 量的是应用 UI 层，`T: 120 (mailbox) @120Hz` 是同步模式与刷新率，两个都不是帧率）。

布局编辑器也走了同样两轮：`0.7.5.8-t27` 第一次上屏就把四处按坏了，`0.7.5.8-t27b` 修完在同一台 25102RKBEC 上逐条重验（包 sha256 `1d095426fc89c2ca7cdcd0563219e80de1ce7f9cb0d577b6c1050cbebf384c16`，三道装机闸门全过，五颗 `debug.aurora.*` 先逐个 `getprop` 回读确认为空）。四处都是**编译门一句都不报**的那种：

1. 拖拽不跟手——`editDrag` 直接把手指当前位置当键帽中心，按下点偏出中心多远就凭空跳多远，往左上拖还会被比例夹到 `(0, 0)`；现在起手同时记「中心」和「落点」，每帧按中心 + 位移折算。
2. 第二下无条件弹键表——按住已选中的那颗往外拖，那一指本来要挪位置，却被当成换键；现在分岔挪到松手时，位移不足 12 px 才算原地换键。
3. 按过「恢复布局」之后整个编辑器失灵——恢复把内存比例表清成 `null`（存档写 0 条等价，不是丢数据），此后找不到条目就直接返回；现在就地按当前画面重新折算一份再改。
4. 同样在恢复之后删除是空操作却照打成功日志——`removeSpec` 只在已有存档的表上摘；现在当前模式走那份折算表，另一模式仍只在真有存档时摘。

```text
进入布局编辑：点一下选中、再点一下换键，拖中心挪位置，拖右下角改大小，点右上角 × 删除
已挪位 pick_block → 中心 (0.753, 0.524) · 尺寸 (0.11, 0.111)，这一指走了 (-455, -182) px
已新增自定义按钮 cu-911819（自定义）→ 键 F5
布局已存盘：操作模式 0 个元素，指针模式 11 个元素（0 = 这一模式按出厂几何摆）
已删除按钮 cu-911819 的绑定
```

（上面是 `adb logcat | grep aurora-input` 里当场抄下来的消息体，时间戳没一起抄，所以这里也不补。）
第一行是跟手判据本身：安全区 x∈[166, 2606.6]（宽 2440.6）/ y∈[146, 1200]（高 1054），把结果反算回去，起手势中心 = (2458, 880)，正是指针档右列第三行那颗——那一指往左上走了 (-455, -182)，中心就该落在 (2003, 698)，折算成比例是 (0.753, 0.524)。另一指 `(-442, 187)` 落 `(0.222, 0.856)`，拖右下角把手那一指改大小落 `(0.202, 0.288)`。存盘之后 `install -r` 与整进程重启都还在（删掉的中键仍是删掉，自定义那颗位置和角标原样回来），所以这条链的持久化一起验了。

## 修复了哪些问题

按「症状 → 根因 → 修法 → 回执」记，四条都是有真机日志或截图对账的，不是推断。

### 一开 JIT 就段错误（这是这条线上最大的一笔）

- **症状**：六轮测试里只要 HotSpot 开分层编译，进世界前后必死；只有 `-Xint` 活得下来，代价是 3–7 fps。当时所有人第一反应都是「安卓的 JIT 不能开」，其实不是。
- **根因**：致死那一发的三十行之前有这条链（`tier-g1-tiered.log` 14:06:53.767）——JNA 在 `Looking for library 'flite'` 的引导里 `Runtime.exec` → `libjava.so (Java_java_lang_ProcessImpl_forkAndExec)` → `libandroid-spawn.so` → `libsigchain.so (sigaction)` → `Setting SIGSEGV to SIG_DFL`。安卓的 `posix_spawn` 是 **vfork 语义**，`exec` 之前那段父子共用同一张信号表，所以**子进程**把 SIGSEGV 设成默认动作，改的却是**父进程**的处置。之后一发本来 HotSpot 会自己挪 pc 修掉的轮询缺页没人接，libsigchain 只能打 `reverting to SIG_DFL handler for signal 11`，进程退场。`-Xint` 不发这类缺页，所以看起来像「JIT 的锅」。
- **修法**（两道）：`android_boot.rs` 内置注入 `-Djdk.lang.Process.launchMechanism=FORK`（真 fork 的子进程碰不到父进程那张表），外加 `aurora-sigwatch` 线程 10 ms 查一次处置、真被改回 `SIG_DFL`/`SIG_IGN` 才按装机那份装回（封顶 16 次，`debug.aurora.sigwatch=0` 关掉）。
- **回执**：同一台机四计数对照（改写 / reverting / signal 11 退场 / 结果）——默认分层走 posix_spawn 是 `5 / 6 / 5` 全死；只编译 `net/minecraft/server|world` 那轮侥幸只撞 1 次改写没死；仍走 posix_spawn 但看守开着的那轮打出 `sig 11 的处置被改成 0x0，已按装机那份装回（第 1 次）`、隔 13 ms、后续进世界成功；内置 FORK 之后是 **`0 / 0 / 0`，且 `libandroid-spawn.so` 在这份包里一次都没被加载**。A/B 开关 `debug.aurora.witness=0` 留着当对照组。

### 出厂档因此从 `-Xint` 换回分层编译

`ANDROID_JIT_DEFAULT` 现在是空串 = 什么都不注入、走 VM 默认。判据是屏幕不是日志：常规启动 `java.vm.info=mixed mode`，F3 读到 `64 fps` / `Server: Integrated @ 6.6/50.0 ms`，同机四轮 `65 / 59 / 64 / 60 fps`、`6.2 / 6.6 / 5.5 / 7.0 ms`；解释模式的读数是 `7 fps` / `100.9/50.0 ms` / `Performance Impactors: JIT: Off`，仍能用 `setprop debug.aurora.jvmopts -Xint` 拿回来做对照。

### 顺手去掉的一笔隐性开销：垫片每帧刷日志

Vulkan Surface 垫片原本每次 `vkGetPhysicalDeviceSurfaceCapabilitiesKHR` 都打两行，而它在渲染线程上——稳定游玩约 **128 行/秒、占整份 logcat 的 18%**（23,783 / 129,881）。改成只在前六次调用说话（`scripts/vk-surface-pack.sh` 内嵌 C 里的 `budget`）。真机复测：进世界后稳态 23 秒窗口里 `aurora-vksurf` **增加 0 行**，我们自己的标签占整份 logcat 从 18% 掉到 0.8%（剩下的是 MIUI / QCOM 系统日志），同一屏 **`79 fps` / `Server: Integrated @ 5.1/50.0 ms`**。`__android_log_print` 在渲染线程上本身就是开销，这笔账以前没人算过。

### 横屏画面歪 90°

MC 26.4 的 Vulkan 后端把 `currentExtent` 与 `currentTransform` 原样拿去建 swapchain，而竖直面板在横屏 Activity 下报的是「横屏 extent + 90° 预旋转」；游戏走的是桌面代码路径，没有预旋转这条分支。第一层是钉死方向（清单 + `setOrientationBis`），第二层是自写垫片把 `currentTransform` 归一 `IDENTITY`、`supportedTransforms` 收窄到只剩 `IDENTITY`，让游戏没有「需要预旋转」这个选项。test21 真机画面正了。**改写前后的原始值都进 logcat**（前缀 `aurora-vksurf`），不然这类问题只能靠肉眼猜。

### 第十颗致命原生库 `liblwjgl_vma.so`

`javap -c` 数 `NativeLibrariesBootstrap` 的七个 loader 时发现的：只有 `tryLoadingVulkan()` 自带 catch，其余六颗缺库当场致命，而 VMA 这颗在发行物清单之外（LWJGL 只 vendored `vk_mem_alloc.h` 头文件，`.so` 要自己出）。补上之后 test12 才第一次开出窗口。

### flite 找不到时不是报错而是 SIGSEGV

`libflite.so` 在安卓上根本不存在（flite 放音走 OSS/ALSA，bionic 两条都没有），MC 的 JNA 查找路径把这件事变成一个原生崩溃。修法是自写一颗只对齐 `javap -p` 读到的符号名的桩，让「库在、函数返回失败」这个形状把问题交回 Java 侧兜底——test14 真机确认 narrator 回到了 Java 兜底。

### 开合成台 / 背包时菜单点不动

摇杆档里一次点击是「拖镜头」（`lookId` 分支），界面弹出来也点不动。修法是上面写的那条自动换档（bit 16 判据 + 起步校准）。真机回执：`还没见过这台设备抓鼠标，先切指针模式让菜单点得动（位=0x7）` → `第一次看到窗口抓鼠标（位=0x17），界面自动切指针开始生效` → 四对 `界面开（抓鼠标位=0x7…）` / `界面关（抓鼠标位=0x17…）`，截图里合成台九格对应角标「指针」、ESC 之后回到「操作」。

### 通知栏一来，浮层以为自己开了界面

上一版把「放开鼠标」直接当成「玩家开了界面」，结果一发系统通知就误切档：日志里 `15:21:37.701 FocusPlugin onNotificationPosted` 之后 **1 ms** 就打出 `界面开（抓鼠标位=0x7）`，摇杆白闪一秒。修法是加焦点守卫（`hasWindowFocus()` 之前直接返回）。复测一轮里 210 条通知事件，与 `界面开` 最近的两条相差 0.894 秒 / 0.423 秒，没有再贴脸出现。

### 屏上点背包没反应

**不是注入坏了**——设备上存着一份把「背包」映射到 T 的旧覆盖，而 T 已经是「聊天」，`restoreKeymap()` 照单恢复持久化值，默认键 E 就被盖掉了。清掉之后日志是 `映射 背包 → E`，状态行从 `改过的键=1` 回到 `改过的键=0`。为了让「屏上写的键按下去没反应」这类事不再发生，键帽改成印**这颗实际发的键**，并由 `interface_chips_show_the_key_the_game_actually_uses` 这个测试钉住。

### 崩溃现场把可恢复信号当成死局

目击者原本用「调用返回了没有」判断信号是否致命，于是给本来会被 HotSpot 自己修掉的轮询缺页补了一发 `_exit(139)`——round D 那 22 次「崩」其实是启动器自己杀的。改成看「交回原 handler 前后 pc 有没有被挪走」，并把可恢复信号与真段错误**分开计数**，另加 `debug.aurora.witness=0` 整档关掉。

### Forge 装完了却起原版：校验门把自己算出的期望哈希判成不等

- **症状**：真机上 Forge 68.0.4 给 26.4.1 打补丁那一步确实跑完了（binarypatcher 1351 条补丁、产物 85,473,380 B），装完再点进程内启动，启动计划那行却还是原版的 `net.minecraft.client.main.Main`。界面只留一句 `产物校验 ✗`，看不出「装没装上」。
- **根因**：期望哈希取的是 `sha_token.to_string()`——serde_json 的 `Value::to_string()` 输出的是**序列化结果**，于是 `"{PATCHED_SHA}"` 这个 token 变成 16 个字符、替换完首尾各留一个字面 `"`。`f665d229…` 和 `"f665d229…"` 永远不等。第二笔更坏：校验失败之后 `launch_version_id` 不写，启动链**静默回落原版**，没有任何一处说「这次起的是原版不是 Forge」。
- **修法**：取字符串值本身（`as_str`）再替换，首尾的单/双引号一起裁掉；顺带删掉「耗时个位数秒就是没跑完」那条推断——它已被这颗逐字节相同的 sha1 否掉，判据只剩哈希。另外把产物校验、写入版本清单两条结论打进 logcat，别只留在会消失的 toast 里。
- **回执**（2027-01-02 真机 logcat 原文）：
  ```
  产物校验 ✓ forge-26.4.1-68.0.4-client.jar sha1 f665d229b83c07c8dea0ea784d7de6c609c7ce2d
  写入版本清单：/data/user/0/com.aurora.launcher/instances/-----7876-1798820864/game/versions/26.4.1-forge-68.0.4/26.4.1-forge-68.0.4.json
  计划：mainClass net.minecraftforge.bootstrap.ForgeBootstrap · 要求 Java 25 · jar 107 条（缺 0）· natives 可解压 0 个（缺原生包 0）· 游戏参数 22 个 · 资源 已就绪 · natives 目录 /data/user/0/com.aurora.launcher/instances/-----7876-1798820864/game/natives/26.4.1-forge-68.0.4
  ```
- **当时到的是「装得上、起不来、屏幕上没有画面」**：计划切到 Forge 之后死在 ⑥调用，链是 `InvocationTargetException ← ExceptionInInitializerError ← RuntimeException: ClassNotFoundException: jdk.nio.zipfs.ZipPath`——securejarhandler 的 `UnionFileSystem` 静态块要 JDK 的 zipfs 类。这一条下一节给了根因和修法，**画面已经在那一轮真机拿到了**，别把两句混着读成「Forge 还起不来」。

### 加载器版本 JSON 里的模块参数其实一条都没生效过（因为我们没有 `libjli`）

- **症状**：Forge 26.4.1 的实例，`⑥调用` 稳定死在 `InvocationTargetException ← ExceptionInInitializerError ← RuntimeException: ClassNotFoundException: jdk.nio.zipfs.ZipPath`，而启动计划明明打印了 16 条加载器 JVM 参数，里面有 `--enable-native-access=ALL-UNNAMED` 和 `--add-exports=java.base/jdk.internal.misc=ALL-UNNAMED`。往里灌 `-Djdk.module.addmods.0=jdk.zipfs` 之后 boot 层确实多出了 `jdk.zipfs`，那发 CNFE 却一动不动。
- **根因（两层，都不是「模块不在镜像里」）**：
  1. `--add-modules` / `--add-exports` / `--add-opens` / `--add-reads` / `--patch-module` / `--enable-native-access` / `--limit-modules` 全是**启动器** `libjli` 的选项，而 `libjli` 做的事只是把它们翻译成 system property 交给 `ModuleBootstrap` 读（JDK 25 源码：`jdk.module.addmods.` 645、`jdk.module.addreads.` 688、`jdk.module.addexports.` 726、`jdk.module.addopens.` 734、`jdk.module.enable.native.access.` 862、`jdk.module.patch.` 635、`jdk.module.limitmods` 669）。我们直接 dlopen `libjvm.so` 调 `JNI_CreateJavaVM`，中间没有这一层，再加上 `-XX:+IgnoreUnrecognizedVMOptions`，这些写法**连报错都不报**就没了——所以「加载器 JVM 参数 16 条」那行日志一直在谎报。
  2. `jdk.nio.zipfs` 是**平台**模块。Forge 26.4 的模块层用 `Thread.currentThread().getContextClassLoader()` 当父加载器（`Bootstrap.java:112` 取值 → `:121` `defineModulesWithOneLoader(cfg, cl)`；同文件 `:88` 的注释写着「Use Platform so any modules that arn't explicitly asked for can be found/hot loaded」）。桌面主线程的 TCCL 天生是 `AppClassLoader`，父链平台层齐全；我们这条 `SDL_main` 是 `AttachCurrentThread` 出来的原生线程，**TCCL 是空的** → 层的 `jdk.internal.loader.Loader.parent == null` → 只能看 boot 层。
- **修法**：`module_property_opts()` 自己做 `libjli` 那步翻译（`--flag=值` 与 `--flag 值` 都吃，按通道各自从 `.0` 递增索引），`--module-path` / `--upgrade-module-path` / `--module` 这三条是我们这条启动机器明确不走的路（`-cp` → `URLClassLoader` → 反射 main），遇到只报警 + 原样下发、不假装翻过；再加一步 `⑤.5 TCCL`，在 `main.invoke` 之前把上下文加载器换成我们那个带 107 个 jar 的 `URLClassLoader`，`debug.aurora.tccl=0` 留作对照。
- **回执**（2027-01-02 真机，`f1-forge/slice9.log` 原样）：
  ```
  [aurora-boot] 模块注入：-Djdk.module.addmods.0=jdk.zipfs
  [aurora-boot] JPMS 普查：boot 层模块 61 个，含 zip 的 [jdk.zipfs] / boot ✗（java.lang.ClassNotFoundException: jdk/nio/zipfs/ZipPath） / platform ✓ / system ✓ / 我们的 ✓
  [aurora-boot] 堆栈 1/22 java.base/jdk.internal.loader.Loader.loadClass(Loader.java:510)
  [aurora-boot] 堆栈 6/22 cpw.mods.securejarhandler/cpw.mods.util.ZipUtils.<clinit>(ZipUtils.java:35)
  ```
  这三行是判据本身：模块进了 boot 层（61 个，名单里有 `jdk.zipfs`），platform / system / 我们的加载器三种都看得见它，只有那个模块层 `Loader` 看不见——所以缺的是**父链**，不是镜像，也不是注入通道。
- **TCCL 上真机之后的回执**（`0.7.5.13-modprops`，同一台 25102RKBEC，`f1-forge/tccl1.log`（12 MB，当时是 adb 边导边写的抓取，设备侧没留副本，2027-01-02 本地清理时删掉了，补不回原文件）——下面这几行是当场逐字抄进本文的片段；四张截图仍在，本轮补上文件指纹：`tccl1.png` 1,746,783 B `c280adc996b984e7fe38737783cab589`、`tccl1-b.png` 1,334,815 B `0f90619e093a010fbb364403cbbe4de6`、`tccl1-in.png` 1,288,953 B `adf36eb8439116858b739be292f0cc0f`、`tccl1-gen.png` 1,211,563 B `687161b1c194a4c9be68a6d148a2f80e`、`tccl1-sp.png` 1,134,397 B `76a46107aae3f51c3d98c2f097c75957`（md5 取的是这五个文件此刻的字节，不是当轮 logcat 的指纹）；装机 APK 与本地 md5 逐字节相同，五个 `debug.aurora.*` 先逐个 `getprop` 回读确认全空，所以跑的是出厂档）：
  ```
  [aurora-boot] 模块参数改写 2 条：-Djdk.module.enable.native.access.0=ALL-UNNAMED | -Djdk.module.addexports.0=java.base/jdk.internal.misc=ALL-UNNAMED
  [aurora-boot] 模块注入：-Djdk.module.addmods.0=jdk.zipfs
  [aurora-boot] TCCL：✓ 空 → 我们的加载器
  [aurora-boot] 【进程内启动·已排队】已排队：classpath 107 条（缺 0 个库）、游戏参数 22 个、mainClass net.minecraftforge.bootstrap.ForgeBootstrap
  [03:16:05] [Render thread/INFO] [mojang/Window]: Created window using SDL video driver: android
  [03:18:16] [Server thread/INFO] [minecraft/MinecraftServer]: System chat: Player joined the game
  ```
  判据不是「日志没报错」，是屏幕：主菜单写着 `Forge Beta 68.0.4 (2 mods loaded)` / `Minecraft 26.4.1`，连续两张截图 md5 不同（在出活帧），新建世界 → `Loading terrain…` → 世界真的渲染出来、`Player joined the game`。栈帧里也留下了层名证据：`SECURE-BOOTSTRAP/authlib@13.0.85/...` 和 `net.minecraftforge.bootstrap@2.1.7/…Bootstrap.moduleMain(Bootstrap.java:188)`——那是 Forge 自己的模块层，不是启动器替它模拟的。同一轮 69 发 signal 11 全被目击者记账、`reverting to SIG_DFL` 计数 0，所以这批是可恢复缺页；`Services are unavailable` 是 MinecraftServices 发现那一侧的，属账号/网络，不影响进单人世界。**NeoForge 没在这条链上真机验过**，别读成「Forge 通了所以 NeoForge 也通了」。

### 其余几条一次性修掉的

- **进程内 JVM 的 `java.io.tmpdir` 指回实例目录**，JNA 的临时产物不再落在不可写的地方；`.mrpack` 交接改流式写、逐块收局部引用，启动结论要活过进程（`f70edc4` / `7829c8e`）。
- **渲染自测谎报 0 个扩展**：GL 扩展要按 GLES3 索引枚举（`glGetStringi`），旧写法在 GLES 上下文上必然读到空（`768a3ae`）。
- **32 位少扫了系统库目录**：armv7 也要带 `/system/lib` 与 `/vendor/lib`，且注释里不许写没核对过的 linker 说法（`31eae9f`）。
- **盯两秒屏幕就变幻灯片**：`inactivityFpsLimit` 默认 `afk`，见上面那条低负载预设。
- **安卓线与桌面线在外部服务侧分不开人**：`launcher_user_agent()` 原来固定输出 `AuroraLauncher/CARGO_PKG_VERSION`，四段小版本期间 `CARGO_PKG_VERSION` 停在大版本不动，登记说的是「版本号随发布更新」而实际发不出去，且两条线在 MCIM 镜像看来是同一个客户端。现在取 `build_version()`（CI 注入的 tag 全量版本，本地构建回落），安卓构建在斜杠后追加 `(Android; +安卓仓地址)`——斜杠前的名字仍是 `AuroraLauncher`，镜像按名字放行不受影响。口径已按代码实际写的补登记在 [mcim-rust-api issue #12](https://github.com/mcmod-info-mirror/mcim-rust-api/issues/12)：接镜像的只有 `/modrinth/v2/search`、`/curseforge/v1/mods/search` 与 `POST /translate/curseforge` 三个接口，项目详情、文件列表与 jar 本体都不经镜像。

### 代码体检（Gitee CodeCheck）：1843 → 1741 → 1631，剩下的绝大多数是上游代码与误判

报告入口是安卓仓的 `codecheck/report?branch=main`，服务由华为云 CodeArts Check 提供。三轮口径都取自报告头部：2027-01-02 11:12 那次是 1843 条（致命 1 / 严重 6 / 一般 504 / 提示 1332，圈复杂度 3.76、重复率 26.2、有效代码 32,082 行），13:21 那次是 **1741 条（致命 1 / 严重 3 / 一般 448 / 提示 1289，圈复杂度 3.8、重复率 25.89、有效代码 32,467 行）**。

14:30 那次是 **1631 条（致命 1 / 严重 2 / 一般 382 / 提示 1246，圈复杂度 3.8、重复率 25.92、有效代码 32,427 行）**——这一次跑在第二轮提交之后，所以 1631 已经包含第二轮的收口效果。`参数设置` 弹窗里能勾的只有 Java 编译工具、Maven 命令、Python 开关与 HTML 开关——**没有路径排除，也没有规则集入口**（CodeArts Check 自己那套「设置 > 检查模式 > 忽略的文件集合」在 Gitee 内嵌版没露出），所以只能逐条判定。

**第三轮（本提交）改掉的**——按报告分组逐条配对后，只动我们自己那份代码：

- **28 个我们自己的 Java 文件（27 个 `mod/**/*.java` + `src-tauri/resources/AuroraOptiFineDriver.java`）的注释版式**：66 处单行 `/** 说明 */` 拆成三行（规则「Javadoc content should appear in lines between the first line and the last line」），7 处紧贴代码的独立注释前补空行（「Missing empty line between code and comment」），20 处类级文档补 `@since 1.0.3`（对齐 `gradle.properties` 里三个模组的实际版本）。
- **6 处 `x.equals("字面量")` 翻成 `"字面量".equals(x)`**（三个 `XiaoqiEntity.java` 各两处：`normalizeKind` 里的 `"wood"` / `"木材"` 与战斗分支里的 `"log"`）——判等方向本来就等价，翻过来顺带把潜在 NPE 关掉。
- **382 行 import 按规则要求的桶序重排**：`static → android → com.huawei → com.* → 其他 → net/org → javacard → java → javax`。MC/Fabric 侧习惯把 `java.*` 放最前，正是这条规则报的点；重排只动顺序，作为集合逐字节相同。
- **`scripts/jre-pack.py` 四处切片空格**：`blob[pos : pos + 60]` → `blob[pos:pos + 60]`（PEP8 E203）；`scripts/mcmod-search-proxy.py` 补一处函数后的空行（E305）。
- **闸门**：28 个文件全部过 `javac` 语法（无 expected / illegal start / reached end of file 一类解析错误）；用「剥掉注释后的代码流逐行比对」证明除那 6 行 equals 方向之外一字未改、行数不变、import 作为集合不变；`pycodestyle --max-line-length=120 --select=E1,E2,E3,W2,W3 scripts/*.py` 归零，`py_compile` 过。

**归属更正（上一版记错了）**：「javadoc 描述与标签之间要有空行」那几条我先前记在 `XiaoqiEntity.java` 名下，那是把整页条目平铺抓取时把描述和文件组对错了。按 `.report-single-group` 分组解析后，它们落在 `SDLActivity.java:293 / 317 / 892 / 1579` 和 `SDLControllerManager.java`。全仓 Java 扫同一形状一共 12 处（SDLActivity 10 / SDLControllerManager 2），**我们自己的代码 0 处**——所以这三条按上游原样记，不动。教训与抓取写法写进 Wiki 的「代码体检与批量改写的规矩」。

**第三轮明确不改的**：

- **`Missing copyright description in the file header comment. Copyright description should be: Copyright (c) Huawei Technologies Co., Ltd. 2027-2027. All rights reserved.`**：规则要求写死华为版权头。我们的文件头写的是自己的 MIT 声明与 `LICENSE`，不会去冒领别人的版权，按拒绝记。
- **`Do not use floating number to compute with precision`（我们这边 27 条）**：Minecraft 的实体坐标、距离、伤害本来就是 `double`，换成 `BigDecimal` 等于改语义；只在真的做金额/比分那种场景才适用，模组里没有。
- **`The length of this method should not exceed N`（16 条）与 `lambda/method 嵌套深度`（14 条）**：`XiaoqiEntity` 的 `tick*` 一族确实长，但真机行为刚验到「进得去世界」，先把结构拆开再上设备是本末倒置——等触屏那条线收口再谈拆分。
- **`Avoid empty code blocks`（6 条）**：`switch` 的 `default -> {}` 与「故意什么都不做」的 `registerGoals()` 覆写， body 里有注释说明为什么空，删掉反而丢信息。

**下面两轮（第一、第二轮）的口径仍然成立**：


- **上一轮的引号转换把 22 处正则 flags 并进了模式体**——`/&g/`、`/"g/`、`/\.lrc$i/`、`/music\.163\.comi/` 这种写法里 `g` / `i` 变成了要匹配的字符，于是 `esc()` 与分享链接归一化整体失效：曲目名、歌单名原样进 `innerHTML` 和 `title`，等于自己开一个 XSS 面，而页面看着一切正常（这就是它没被发现的原因）。22 处全部修回，可见名也一并过 `esc()`。判据不是「看着没报错」，是把网易云歌单链接粘进 `#pl-url` 之后 toast 从「不支持的链接类型」变成 `获取失败：网易云接口 HTTP 404`——本地静态服务没有 `/musicapi`，那个 404 恰好证明「解析 + 拼 URL」这条路真的走通了。
- **分发站两页的脚本按现代写法过了一遍**：`music.html` 230 处 `var`→`let`、96 处函数表达式→箭头、70 处紧贴 `}` 的空分号、50 行无花括号 `if` / `else` 补上括号、44 处拼接→模板；`index.html` 对应 58 / 32 / 15 / 8 / 6。装饰性 `<i>` 全换成 `<span>` 并同步 CSS（`.tr .eq span`、`.bars span`、`#mini-player .mp-head .eq3 span`、`.mp-prog span`），连 `document.createElement('i')` 造的那 24 根频谱条一起改。真浏览器实测：`#mini > span` 24 根、整页 `<i>` 0 个、`mp-bar` 是 `SPAN`、时钟在走、滚动入场动画照常点亮。
- **上一轮「`var` 是有意写 ES5 兼容下限」这条口径作废**：改的时候逐处核对，这两页从来没真按 ES5 写过——模板字面量、箭头函数、`let` 早就混在同一个脚本里，那个下限并没有被守住，留着只会让下一次改动再踩一遍（上面那条被吞掉的 flags 就是同一批改动留下的）。现在的下限写明 ES2015（Chromium 51 / Android 5 WebView 起）。
- **严重级那条「开了不关」补齐**：`jre8-pack.py` 的 `tarfile.open` 进 `with`、`extractfile` 的句柄也关、算完 sha 那次回读改 `with`；`android-natives-pack.sh` 内嵌 Python 的 `open(deb, 'rb').read()` 同改；`mcmod-search-proxy.py` 的 `urlopen` 响应加 `finally: resp.close()`。三个文件过 `py_compile` 与 `bash -n`。
- **伙伴模组 68 处公开成员补 javadoc，另修 5 处注释顺序**（`fd347d9`）：Forge 侧把 `@SubscribeEvent` 写在 `/** */` 与成员之间，文档注释根本没挂上——文档注释必须在注解之前。
- **`export-wiki.py` 内嵌的 mermaid 引导脚本现代化**：改生成器一处，101 页产物的 `var` 一起清零；重导之后 `docs/wiki/` 逐字节不变（导出本来就是幂等的），线上 `wiki/` 与仓内副本同一份。
- **仓库卫生**：`scripts/__pycache__/generate-promo.cpython-313.pyc` 是在 `__pycache__/` 进 `.gitignore` 之前就被提交进来的，从版本库摘出来（磁盘文件不动）。

**明确不改的，逐条给理由**：

- **`src-tauri/gen/android/**/org/libsdl/app/*.java`**：按报告分页逐条抽样（同一个文件会在多页重复出现，所以绝对值偏高、比例可用），报告里 55 个文件有 12 个是这批 SDL 上游源码，条目占抽样的一半（1,471 / 2,847），唯一的 1 条致命（`SDLActivity.java:1635` 拿可被外部锁的类做 `synchronized`）和 2 条严重（`SDLControllerManager.java:611` / `:646` 用 `==` / `equals` 判等）都在里面。那是 libsdl.org 的原样源码，改一处以后就再也 diff 不动、升版时冲突全落在我们身上，而 CodeCheck 没有排除目录这个开关。按「上游原样保留」记，不偷偷改，也不假装修过。
- **`prefer-template` 剩 42 + 19 条**：清一色是拼 HTML 字符串（`'<span class="no">' + …`），塞进模板只是把 `+` 换成 `${}`，读起来更绕，所以不改。
- **`Sonar` 那两条 `Capture group … should be non-capturing`（`music.html` 的 CDN 直链改写）**：`^(https?)://(host)(path)$` 三个组全都取用在返回的路径里，规则看不见 `${m[1]}` 才报的——按误判记。没用到的那两处（`.mp3|flac|…` 那两个扩展名组）已经改成 `(?:…)`。
- **`duration_sec` / `track_name` / `new_format` / `artist_name` 这类下划线名**：`track_name`、`artist_name`、`new_format` 是 LRCLIB 与 QQ 音乐接口的查询参数名，改了就是换接口；`duration_sec` 是 IndexedDB 里已存曲目的键名，改名会让老用户收藏的时长与歌词匹配失效。只有 `audio_files` 那个纯局部变量改成了 `audioFiles`。
- **`print` → `logging`（41 条）、`sys.exit`（脚本退出码）**：这些是一次性 CLI 工具，输出就是给人看的，日志框架反而是负担。
- **`return null`（60 条）与宽 `catch (Exception)`（54 条）**：改成 `Optional` 会动到模组的公开签名；模组侧的宽 catch 是刻意的——伙伴掉线不该把游戏带崩。
- **Python 的 15 条超长行**：绝大多数是 `export-wiki.py` 模板里压成一行的 CSS，为凑列宽把它们拆开只会让那段样式更难读。

`参数设置` 里把 HTML 开关关掉，分发站那两页的条目会一起消失——但那是把体检关掉，不是把代码改好，所以没动。

## 踩到了什么坑

这一节是给人省事用的——每一条都真实咬过一口，且都不是靠读文档能预先知道的。

**装机与环境**

- **`pull-devlibs.sh` 必须带 `/system/lib64 arm64` 两个参数**。不带参数的话它会把 `/system/lib` 的 ELF32 库拉进 `devlibs-arm64/` 缓存，之后两道闸门一起报 `WRONG-ABI libEGL.so 是 ELF32`，看起来像包坏了，其实是缓存被自己刷脏了。
- **`MSYS_NO_PATHCONV` / `MSYS2_ARG_CONV_EXCL` 设着跑不了闸门**：环境变量一设，NDK 的 `llvm-readelf` 拿到的是被 MSYS 改写过的路径。三道闸门要在干净环境里跑。
- **`adb shell setprop X ''` 要整条命令一个引号串**写过去，否则空值被 shell 吃掉，属性根本没清。
- **`INSTALL_FAILED_USER_RESTRICTED`**：MIUI 系 ROM 上装机闸门全绿也装不进去，得先在开发者选项里放开「通过 USB 安装」。这条只能人工点。
- **Windows 的 python 只吃 `C:\…`**，Git-Bash 风格的 `/c/…` 直接 `FileNotFoundError`；控制台默认 GBK，打 CJK 要先 `sys.stdout.reconfigure(encoding="utf-8")`，否则日志里的中文全是问号，看着像代码坏了。

**可观测性（这条线最贵的一课）**

- **一切崩溃通道都被 ROM 掐着**：crash buffer 是空的、没有 dropbox、release 包 `run-as` 不可用、hs_err 默认落在 CWD `/`（写不进去）。唯一走得通的落点是应用内部目录 `/data/user/0/…`——外部 `Android/data` 对应用自己是 `EACCES`。现场文件由**下一次启动**以 `[aurora-crash-prev]` 前缀倒回 logcat。
- **Java 系统属性值有长度上限（这台 91 字节）**：`-XX:CompileCommand=compileonly,…` 超长会被静默截掉，得用短写法 `CompileOnly`。
- **`dumpsys gfxinfo com.aurora.launcher` 量的是应用 UI 层**（对应层名 `VRI-com.aurora.launcher/…MainActivity`），不是游戏帧；F3 那行 `T: 120 (mailbox) @120Hz` 是同步模式与刷新率，也不是帧率。**帧数只认 F3 截图**。
- **后台构建「exit 0」是包壳 shell 的退出码，不是构建的结果**：`cd X && nohup … &` 会把整条链一起丢后台、父目录不变，看着像失败。要等的是产物、PID 或日志里的标记，别等 shell。

**注入层与 SDL**

- **HID 使用表按字母序排**（A=4…Z=29），不是键盘物理位置。所以 Q=20、R=21、T=23；猜成 16/17/19 会静默把「聊天」发到别的键上——编译过、不报错、真机上就是不对。
- **`SDL_AddEvent` 会接管并 `SDL_free` 事件里的文本指针**，所以字符串必须 `SDL_malloc` 分配，交出去之后绝不自己释放；push 失败才由我们归还。
- **三条状态通道少一条都是静默失败**（事件队列 / `SDL_GetKeyboardState` / `SDL_SetModState`），见上面那张表。
- **判「有没有开界面」别问 MC**，问 SDL 的窗口位；而这台设备上真正变化的是 **relative mode（bit 16）**，`SDL_GetWindowMouseGrab`（bit 8）一直是 0。第一版只看后者，所以自动换档整个不生效。
- **F3 调试屏不算「开界面」**——它不放开鼠标抓取，这是核对过的行为，不是漏判。
- **`--add-exports` 这类模块参数在进程内 JVM 上不会报错，只会不生效**：它们是 `libjli` 的选项，本质只是写 system property（`jdk.module.addexports.N=…`），而 `-XX:+IgnoreUnrecognizedVMOptions` 把我们递不过去的东西全吞了。所以「日志里打印了 16 条参数」不等于「JVM 收到了 16 条」——判据只能是 `-Xlog:module` 那种侧信道（在这条链上也不通，见上面可观测性那组）或者自己翻成属性再打回执。
- **原生线程 attach 出来的 TCCL 是空的**，而 JDK 里「TCCL 为空」与「TCCL 就是 bootstrap」在模块层的父链上会走向同一个结果：看不见平台模块。桌面永远不会踩，因为主线程天然有 `AppClassLoader`；`SDL_main` 会。
- **`Class.forName` 用的是调用方的加载器，不是你的加载器**：securejarhandler 静态块里那句 `Class.forName("jdk.nio.zipfs.ZipPath")` 抛 CNFE 时栈顶是 `jdk.internal.loader.Loader.loadClass`，而同轮普查里 `我们的 ✓`——同一个 JVM、同一个类，看得见看不见的差别只在**谁去取**。所以可见性必须按加载器逐个量，量一次不算数。

**构建与发布**

- **`v*` tag 会连带重刷桌面包**：桌面 CI 的触发条件是 `v*`，一推就重跑那 10 个桌面包（约 18 分钟）并**覆盖 `SHA256SUMS.txt`**。所以安卓只发 `android-*`。
- **Windows 的 `cargo check` 默认根本不编译 `cfg(target_os = "android")`**——`--target aarch64-linux-android` / `--target armv7-linux-androideabi` 那两遍才是编译门，32 位那遍尤其不能省。
- **EGL / GL 常量填错不报错**，只在真机上回 `EGL_BAD_ATTRIBUTE`，和「这台硬件不支持」长得一模一样；数值口径一律以 NDK 头为准，不靠记忆。
- **手写 `#[link]` 引一个目标上不存在的库**，后果是 `System.loadLibrary` 直接失败——启动器打不开，且没有任何 Java 层报错。所以包内 `.so` 的未解析符号要对着真机的导出表核一遍。
- **整文件重写毁过分发站首页**：一次用 `open(p, "w")` 写卡片草稿，把 1,264 行的页面写成 15 行。改文档一律做定点替换，提交前看 `git diff --numstat`，删除行数量级不对就别提。
- **判断许可不能只看文件头**：Amethyst 树里 `org/libsdl/app/SDLSurface.java` 头部写着 zlib，内容却 `import static org.lwjgl.glfw.CallbackBridge.windowWidth`——已经被改成耦合自己的 GPL 窗口层了。所以本仓库那份 SDL 胶水取自 SDL 上游原始 tag，而不是任何启动器的副本。

## 安装与装机闸门

- 产物命名 `Aurora-Launcher-<版本>-<arm64|armv7|universal>-release.apk`，最低 Android 7.0（API 24）。
- APK 用仓库外的 keystore 签名（keystore 与口令不入库），并 `zipalign`；校验以 `SHA256SUMS.txt` 为准。包内 `versionName` 仍是三段 semver（Tauri 移动工具链的限制），分辨具体版本请看 SHA256。
- Java 运行层不在 APK 里：由启动器按分发站的 `aurora-android-jre-index.json` 下载（append 新条目、不重排旧条目），仓内副本与 `android-*` tag 只是兜底。
- **装机前三道只在真机上才暴露的保险**，一道都不能省：`cargo check --target armv7-linux-androideabi`；按 NDK 头核对 EGL / GL 常量数值；把包内 `.so` 的未解析符号对着真机的导出表核一遍。装机后按真机日志逐条对，对不上就当没通过。

## 从源码构建

需要 NDK 与 JDK。ABI flavor 由 `src-tauri/gen/android/buildSrc` 里的 rust 插件按 `-P abiList / archList / targetList` 现建：

```powershell
$env:NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\30.0.14904198"
$env:CARGO_TARGET_DIR = "C:\aurora-android\target"   # 与桌面的 target 分开，交叉产物互不干扰
$env:RUSTFLAGS = "-landroid -llog -lOpenSLES"
npm run build                                        # 必须先于 cargo：build.rs 的 generate_context! 编译期读 dist/
cargo build --release --target aarch64-linux-android # armv7 用 armv7-linux-androideabi
cd src-tauri\gen\android
./gradlew.bat -P abiList=arm64-v8a -P archList=arm64 -P targetList=aarch64 assembleArm64Release
```

原生层组件（自编的 `liblwjgl.so` / `libSDL3.so` / `liblwjgl_opengl.so` / `liblwjgl_stb.so` / `liblwjgl_vma.so` / flite 桩 / Vulkan 垫片）由 `scripts/` 下各自的打包脚本现编，脚本名见[来源与许可](#来源与许可)表；产出放进 `src-tauri/gen/android/app/src/main/jniLibs/<abi>/`，**这个目录整体是 gitignore 的**——本仓库不提交任何第三方二进制，新克隆必须先跑一遍这些脚本再 gradle。每颗产物出来后都过自检（导出符号集、`DT_NEEDED` 里不许出现 glibc soname、依赖闭合、入口符号齐备）。改了 `src-tauri/gen/android` 下面的东西会让 `build.rs` 失效，那一趟是完整的 cargo release 重建（约 15 分钟），只跑 gradle 的话约 40–50 秒。

## 来源与许可

界线按**产物来源**判，不按「许可证名字」判。一句话：**别人改过或重打包的东西一律不进本仓库**；上游原始源码可以为 bionic 自己重编，官方发布物可以原样按校验取用，GPL / LGPL / AGPL 系启动器只吸收事实。

| 类别 | 内容 | 来源与版本 | 许可 | 取用方式 |
| --- | --- | --- | --- | --- |
| **① 自己写的** | 安卓启动链、触屏注入层、Vulkan 垫片、崩溃目击者、渲染档位表、构建脚本、Wiki | 本仓库 | MIT | 无上游，逐条见[自研内容](#自研内容) |
| **② 上游源码重编** | `libSDL3.so` | [SDL3](https://github.com/libsdl-org/SDL) 上游 tag `4efb4a0` | zlib | SDL 官方 CMake 直接交叉配置（构建脚本在仓库外，与 keystore 同侧），**配置里没有任何补丁步骤**；arm64 2,259,712 B / armv7 1,685,328 B，两档各 1,269 个 `SDL_*@@SDL3` + 67 个 `Java_org_libsdl_app_*` |
| | `liblwjgl.so`（LWJGL core）与 opengl / stb 绑定 | [LWJGL](https://github.com/lwjgl/lwjgl3) tag `3.4.3` 的 `modules/lwjgl/*/src/` | BSD-3-Clause | `scripts/lwjgl-core-pack.sh`：NDK clang 为 bionic 交叉编译，剔除 `liburing` 与 `UIO.c`；两档 Java 导出都是 1,980 个 |
| | libffi | 官方 tarball `3.8.3`（SHA-256 `ec4eced4…`） | MIT | `scripts/libffi-pack.sh`：编 8 个目标后静态链进 `liblwjgl.so`，不单独出 `.so`——上游 LWJGL 只 vendored libffi 的**头**，而 `org.lwjgl.system.libffi.LibFFI` 的 `<clinit>` 无条件调 native 的 `FFI_TYPE_DOUBLE()` |
| | `liblwjgl_vma.so` | LWJGL 3.4.3 自己 vendored 的 `vk_mem_alloc.h`（[VMA](https://github.com/GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator)） | MIT | `scripts/vma-pack.sh`：宏一个都不覆盖（`VMA_STATIC/DYNAMIC_VULKAN_FUNCTIONS = 0`），所以这颗不依赖 `libvulkan.so`；arm64 379,440 B |
| | `libflite.so` / `libflite_cmu_us_kal16.so` | **不是真 flite**，本仓库自写的桩（[CMU Flite](https://www.speech.cs.cmu.edu/flite/) 仅作背景说明） | MIT | `scripts/flite-stub-pack.sh`：只按 `javap -p` 读到的符号名对齐；flite 放音走 OSS/ALSA，bionic 上两条都不存在 |
| | `libaurora_vk_surface.so` | 本仓库自写的 Vulkan Surface 垫片 | MIT | `scripts/vk-surface-pack.sh`：内嵌 C 交叉编译两档，只 `dlopen` 真 loader 后转发，链接期不依赖 `libvulkan`；arm64 产物 11,152 B、9 个 `vk*` 导出，自检里含「不许链 libvulkan」 |
| | `libGL.so.1`（gl4es 桌面 GL→GLES 翻译层） | [gl4es](https://github.com/ptitSeb/gl4es) 上游提交 `afa2a3466a91b6e84c284e95e7586107c4cbd869`（tarball SHA-256 `9d8d32f7…a14226`） | MIT | `scripts/gl4es-pack.sh`：NDK clang 为 bionic 交叉编，对上游源码**唯一**一处改动是把 `build_info.c` 的 `__DATE__` / `__TIME__` 换成提交时刻（换完连编两次逐字节相同）；产物只有 `libGL.so.1` 一颗（SONAME 同名，arm64 1,388,416 B / armv7 983,788 B），导出 1,223 个 `gl*`、一个 `glX*` 都没有，`DT_NEEDED` 只有 `libm` / `libdl` / `libc`；连上游 LICENSE 原文一起打成 `aurora-gl4es-<abi>.zip` 作为**运行时组件包**按需下载，落运行层 `renderer/lib/`，**不进 APK** |
| | `libglfw.so`（GLFW 那一代的窗口层） | [GLFW](https://github.com/glfw/glfw) 上游 tag `3.5.1`（tarball SHA-256 `5234f4f2…f0c20`） | zlib | `scripts/glfw-pack.sh`：NDK clang 为 bionic 交叉编，后端是我们自己写的那一条——对上游只动三处（`platform.c` 注册一条 NULL-ID 的 aurora 后端、版本串追加 ` aurora-sdl` 指纹、CMake 源列表加那两颗 .c），另外两颗 .c 在 `scripts/glfw-shim/`：`aurora_glfw_sdl.c` 走 `_GLFWplatform` 那张 71 槽的表把窗口/上下文全交 SDL（所以不需要 libEGL 候选表也不碰 X11），`aurora_glfw_stubs.c` 补 29 颗上游放在平台门里、我们这一版门全关所以没有的（原生句柄获取器 21 + IME/preedit 7 + `glfwFreeCallbacks` 1）。导出面按六份 `lwjgl-glfw` jar 的并集 **160 个**逐名核对，不是手写 48 个入口点；arm64 111,784 B / armv7 75,760 B（进 APK 时 `release-apk-abi.sh` 再 strip 一道，落 jniLibs 是 111,216 B），**随 APK 装**（这颗才一百多 KiB，缺它等于那一整代进不去，不值得按需下载） |
| | `aurora-lwjglcore-<tag>-<abi>.zip`（3.2.2 / 3.3.1 / 3.3.2 / 3.3.3 / 3.4.1 各一份 core + opengl + stb） | 同一批 LWJGL 上游 tag 的 `modules/lwjgl/*/src/` + [dyncall](https://dyncall.org)（3.2.2 那份，ISC 风） | BSD-3-Clause | `scripts/lwjgl-core-zip-pack.sh`：`liblwjgl.so` 这个名字在实例的 natives 目录里只能有一份，而 1.13.2 – 26.2 横跨四代 core 布局，所以按版本 JSON 里 `org.lwjgl:lwjgl` 那一段现取一份（对得上 APK 的 3.4.3 就一条请求都不发）。判据是逐名量的：jar 的 native 方法按 JNI 命名规则拼成函数名去导出表点名，看比 APK 那份 3.4.3 对照**多缺**几颗——3.4.1 多缺 4、3.3.x 多缺 40–46 core + 6 stb、3.2.2 多缺 93、3.1.6 的 opengl 多缺 1,162。3.2.2 这一代另外要 `scripts/dyncall-pack.sh` 现编三颗静态库接进 core（头是 vendored 的、实现没有），取的是 LWJGL 自家 fork 的 master 而不是它按 ABI 开的那两条分支——分支源码停在上游 rev 241，dynload 里还没有 3.2.2 声明要用的 `dlGetLibraryPath`。取包顺序与 gl4es 一致（Gitee raw 在前、自家分发站兜底） |
| **③ 官方发布物** | `libjnidispatch.so`（JNA） | [JNA](https://github.com/java-native-access/jna) `net.java.dev:jna:5.19.1` 的 **aar**（SHA-256 `b57125cb…`） | Apache-2.0（双许可里取 Apache） | 运行期从 Maven Central / 镜像取 aar，只抽这一颗 `.so` 并用 `-Djna.boot.library.path` 指过去；**不是我们编的**，也不改 Mojang 的 jar |
| | 14 颗 bionic 组件库 | [Termux](https://github.com/termux/termux-packages) main 分支：OpenAL-soft 1.25.2-3（LGPL-2.1）、FreeType 2.15.0（FTL）、shaderc 2026.5-1、SPIRV-Cross 1.4.370.0、glslang 16.7.0、SPIRV-Tools 1.4.370.0（均 Apache-2.0）、libc++ 30、libpng / zlib / bzip2 / brotli | 各自许可 | `scripts/android-natives-pack.sh` 按**文件名 + SHA-256** 逐个钉死，只做「解包 + 改名 + 校验」，不改一个字节；打成 `aurora-natives-<abi>.zip` 作为**运行时组件包**按需下载，不进仓库、不进 APK |
| | Java 运行层 | Mojang 官方 `javaRuntime` 清单（`all.json` → `manifest.json` → 逐文件 SHA-1） | Mojang 条款 | `scripts/jre-pack.py` 生成索引，启动器按清单校验下载，缓存在数据目录，可随时删 |
| **④ 整包 vendored** | `org.libsdl.app` Java 胶水 | SDL 官方 `android-project` 的**原始**版本，12 个 `.java` / 6,152 行 | zlib | 原样放在 `src-tauri/gen/android/app/src/main/java/org/libsdl/app/`，署名见同目录 `NOTICE.txt`；只在外面加自己的 `SdlMinecraftActivity`，**一个上游字节都没改** |
| **⑤ 只吸收事实** | FoldCraftLauncher、ZalithLauncher2 | [FCL](https://github.com/FCL-Team/FoldCraftLauncher) / [Zalith2](https://github.com/ZalithLauncher/ZalithLauncher2) | GPL-3.0 | 渲染档位表的做法参考（换后端 = 换一组 `-Dorg.lwjgl.*.libname` + 环境变量 + 一颗能被 dlopen 的 `.so`，本体不改），**不含任何源码** |
| | Amethyst-Android、PojavLauncher | [Amethyst](https://github.com/AngelAuraMC/Amethyst-Android) / [Pojav](https://github.com/PojavLauncherTeam/PojavLauncher) | LGPL-3.0 | 运行层目录布局、glvnd / Mesa / ANGLE 的组合方式与「哪一步会失败」的事实来源，**不含任何源码**；核实过的上游许可见[致谢](#致谢) |
| | FlameLauncher-SDL3 | [FlameLauncher-SDL3](https://github.com/FlameLaunchers/FlameLauncher-SDL3) | AGPL-3.0 | 只作为「26.4+ 确实能在安卓真机上跑」的外部证据记录；**连它的补丁内容都没有读**，产物、脚本、补丁、Java 桩一件都没用（AGPL 比 GPL 更严，clean-room 优先） |

两条界线：

1. **注入层用到的两份外部资料，都只读不搬。** `android_input.rs` 里的事件结构布局照抄自 SDL3 公开头文件（zlib，来源与 tag 见上表），字段偏移与 `static assert` 一起进测试；MC 的分派表来自对 `SDLEventHandler.pollEvents()` 的 `javap -c` 只读分析。两者都不构成对 Mojang 二进制或任何启动器源码的衍生分发——本仓库不分发游戏本体，也不改它的字节码。
2. **`gl4es` 是 MIT，不是 GPL。** 这里先前写的是「gl4es 是 GPL，所以那一格永远只能显示需要外部提供」——那句是错的：上游 `ptitSeb/gl4es` 仓库根就是 MIT，与本仓库同许可，所以这一档走的是**从上游源码自己为 bionic 编一份**（见上表 ②），不是搬别家启动器编译好的那颗 `NG-GL4ES-release.aar`。真正卡这一档的是能力不是许可：它有 1,223 个 `gl*` 却没有 UBO（`glBindBufferBase`），顶得住 1.13.2–1.21.5，顶不住 1.21.6 起 RenderPearl 直接用 UBO 的那一批。

唯一需要按 LGPL 额外口径处理的是 OpenAL-soft（`libopenal.so`）：它属于「可动态替换的库」，落地要保持独立 `.so` 可替换并随包给出上游来源与许可证声明——这也是它作为运行时组件包、而不是直接内置进 APK 的原因之一。

## 自研内容

下面这些**没有可抄的上游**，是本项目一行行写出来的（全部 MIT；行数按 2027-01-02 实点）：

- **触屏 → SDL 注入层** `src-tauri/src/android_input.rs` **2,263 行 / 21 个单元测试**：`SDL_Event` 的 128 字节联合体与七类事件的字段偏移、三条状态通道的同时喂入、绝对 + 相对双写、27 条动作目录与分组、**一张 108 键的键盘表（逐颗带物理分区名，颗数与唯一性都是断言）**、34 个常用候选绑定、覆盖表 JSON 往返（只存与默认不同的条目）、**`cu-` 前缀的自定义按钮 id 校验与往返**、坏条目丢弃而不是整份失效、摇杆向量到方向的死区折算、按住集合差分、拖动步长钳制与余数累积、`SDL_malloc` 文本所有权交接、窗口抓取状态按位打包给浮层，以及 18 个 JNI 入口。
- **屏上按键层** `src-tauri/gen/android/app/src/main/java/com/aurora/launcher/AuroraInputOverlay.kt` **1,826 行**：单个自绘 `View` 盖在 `SDLSurface` 之上（不引第三方控件库），两种模式的按钮几何与缩放、多点触控分流（摇杆 / 转视角 / 拖光标 / 双指滚轮各认一个 pointerId）、`nativeWindowSize()` 实测值换算 View → 窗口像素、操作面板与**按分区成排的 108 键选择器**、**游戏内的布局编辑（拖动 / 缩放 / 删除 / 新增自定义按钮，几何按安全区比例落 SharedPreferences）**、聊天 / 指令输入框与常用指令预设、常驻诊断行，以及开界面自动换档 + 焦点守卫。
- **安卓启动链**（桌面端不存在对应物）：
  | 文件 | 行数 | 自研点 |
  | --- | --- | --- |
  | `src-tauri/src/android_runtime.rs` | 1,934 | 设备能力探针（SELinux / W^X / ABI / API level / dlopen 真实行为）、JRE 组件包下载与校验、dlopen 预检的不动点迭代、把 `--add-modules` 那类通道写成 `ModuleBootstrap` 真正读的 `-Djdk.module.*` 属性 |
  | `src-tauri/src/android_boot.rs` | 2,341 | `dlopen libjvm.so` + `JNI_CreateJavaVM`（含 `sys_props` 全量下发、LWJGL 属性层、Vulkan 垫片的装载与回退、内置 `launchMechanism=FORK`、低负载 `options.txt` 预设、JIT 档位、**加载器模块参数 → system property 的翻译器**、`main` 之前挂 TCCL、③.5 JPMS 普查与逐帧栈打印） |
  | `src-tauri/src/android_crash_witness.rs` | 1,302 | 原生侧崩溃目击者：寄存器读取按架构分（aarch64 `mcontext_t` vs armv7 `sigcontext`），把崩溃点还原成「哪颗 `.so` + 文件偏移」并原样串接上一个 handler，另含 `aurora-sigwatch` 处置看守线程 |
  | `src-tauri/src/handoff.rs` | 786 | `.mrpack` 导出、`content://` 转发、`ACTION_VIEW` 交接给外部运行层 |
  | `src-tauri/src/android_renderer.rs` | 1,314 | 六个渲染档位的数据表与回退顺序（自编 gl4es 排第一档 / Mesa Zink / Turnip / llvmpipe / ANGLE / system-gles）、按窗口层世代分档（LWJGL 2 / GLFW / SDL）、glfw 与 LWJGL 2 两道「先探再拒」的闸门，以及按 LWJGL 代过滤 `-D` 属性 |
  | `src-tauri/src/android_gl.rs` | 693 | 「渲染自测」：Rust 自己握 EGL 上下文把颜色真正上屏几帧，用来把「这台机器有没有可用的 GL」和「游戏起不起得来」分成两件事量 |
  | `src-tauri/src/android_sdl.rs` | 158 | `SDL_main` 的落点，游戏 boot 跑在 SDL 的 SDLThread 上 |
  | `SdlMinecraftActivity.kt` | 197 | 只填 SDL 的四个钩子（库顺序、入口函数名、Surface 由父类建、方向钉死）+ 16 个 JNI 声明与注入层挂载 |
- **加载器安装跑在进程内 JVM 里**：`loaders.rs` 的 `install_with_inproc_java`——把 Forge / NeoForge 安装器的 processor 主类加载进已经起来的 JVM、逐步骤反射调用，跑完按 profile `outputs` 声明的 sha1 校验产物，全程不 exec Java。上游没有可抄的等价物：官方安装器要外部 `java -jar`，安卓那几家（FCL / Zalith / Amethyst）走的是内嵌外部运行层，本仓库既不搬它们的代码也不内嵌它们的产物（界线见[来源与许可](#来源与许可)）。配套的 **③.5 JPMS 普查** 与 **异常栈逐帧另起行打印** 也是为这一步现写的（在 `android_boot.rs`）。
- **前端与后端**：`src-tauri/src/` 30 个文件 / **43,104 行**，桌面 `cargo test` 全绿才出包（295 passed / 5 ignored，其中包含安卓线的映射与启动链测试）。界面是 React 19 自写，无 UI 框架。
- **构建脚本**：`scripts/` 下的原生层打包与运行层索引脚本（`lwjgl-core-pack.sh` / `lwjgl-core-zip-pack.sh` / `dyncall-pack.sh` / `libffi-pack.sh` / `vma-pack.sh` / `flite-stub-pack.sh` / `vk-surface-pack.sh` / `glfw-pack.sh` / `android-natives-pack.sh` / `gl4es-pack.sh` / `jre-pack.py` / `jre8-pack.py`），每颗产出后自带符号与依赖自检。
- **文档**：`docs/wiki/` 101 篇实现文档，其中安卓那条链单独一页（见[文档与 Wiki](#文档与-wiki)）。

## 文档与 Wiki

- **[实例与启动管线 / 安卓启动链与进程内 JVM](<docs/wiki/实例与启动管线/安卓启动链与进程内 JVM.md>)** 是本仓库的主文档：`dlopen libjvm.so` 的六阶段记账、六个渲染档位的依据与来源、SDL 窗口层（S1/S2/S3）的取舍与符号实测口径、LWJGL 属性层四堵墙（默认分配器 / `user.dir` / OpenGL 上下文 API / libffi）的根因与修法、横屏那条链的三头对账、posix_spawn 那笔根因账，以及从 selftest 到最新一轮每一版真机包跑到的位置和对应的 logcat 原文。本 README 的每一句「真机上量出来」都出自那页。
- 在线版：<https://aurora.qlm.org.cn/wiki/>（分发站是从本仓库的 `docs/wiki/` 部署的，这一份始终最新）。GitHub Wiki 镜像目前仍在桌面仓：<https://github.com/xcqm12/aurora-launcher/wiki>。
- 文档源在 `.qoder/repowiki/`（RepoWiki 生成 + 人工修订），`scripts/export-wiki.py` 导出成 `docs/wiki/`（**注意它会先清空 `docs/wiki`**），`scripts/publish-github-wiki.py` 发布到 GitHub Wiki；`server/distribution-site/wiki/` 是分发站产物（gitignore，不进仓库）。
- 拆仓之后要注意：`publish-github-wiki.py` 里的 `REPO` 常量决定源码锚点指向哪个仓，默认仍是桌面仓；要发布安卓线自己的 wiki 镜像，用 `AURORA_WIKI_REPO=xcqm12/aurora-launcher-android` 覆盖，否则安卓那几个文件的 `blob/main` 链接会指向桌面仓里不存在的路径。
- 其他：[RELEASE_NOTES.md](RELEASE_NOTES.md)（全部版本更新记录）、[server/distribution-site/](server/distribution-site/)（分发站源码，含安卓运行层索引）。

## 已知限制

- **整条安卓线是实验状态**。arm64 已经真机进到第一人称世界、能挖能开物品栏、默认档就是分层编译；armv7 仍按实验对待、不当可用版本发布（32 位那条线的产物尚未按同一套闸门重跑一遍；另一台对照机 M2006C3LC 是纯 32 位用户态，连这个 arm64 包都装不进去，所以 armv7 的真机验证目前根本没有第二台设备可做）。
- 一个进程只能有一个 JVM：换 Java 大版本（26.4.1 要 25、老版本要 21）要把启动器从最近任务里划掉重开。手机灭屏后系统随时回收后台进程，进程内 JVM 被判死同样只能划掉重开。
- 重打包的安卓 JRE 里**没有 `cacerts`**（Termux 把信任库放在 `ca-certificates` 包里），HTTPS 会在握手前抛 `trustAnchors` 异常，修法与 JNA aar 同一路子。
- 横屏是「钉死」而不是「跟随」：手机倒过来拿时画面不会跟过去——这与 swapchain 真的能重建之前能做到的上限一致。
- Vulkan Surface 垫片里除了 transform 那部分之外还有 extent 重写，**已经用一轮三档 A/B 钉死必需的是哪一半**：同一个包（对照包 `111676b2…1fb4`，`.text` 与导出符号与出厂那份逐字节相同）用设备属性 `debug.aurora.vksurf` 现场切 `off` / `xform` / `full`。`off` 一个字段都不动 → 画面整层转 90° 再压扁，游戏层带着 `toDisplayTransform={ scale x=2.1733 y=0.4601 }`；`xform` 只钉 transform → 主菜单正了且这一行不再出现；`full` 再加 extent 交换 → 与 `xform` 首帧 RGB 均值差 0.1 以内。所以**必需的是 transform 那半，extent 交换不必要**，出厂默认就是 `MODE_XFORM`。没算干净的两笔也写在主文档里：`geom()` 的 grep 窗口太窄没截到 `geomBufferSize`，`vkCreateSwapchainKHR` 仍然没包。
- **26.2 及以前那一代还进不去，缺的两样现在都有产物、但都只过了编译门**：那几版 JSON 的窗口层是 `org.lwjgl:lwjgl-glfw`，Java 侧一定要 dlopen 到一颗 bionic 的 `libglfw.so`——这颗现在由 `scripts/glfw-pack.sh` 从上游 GLFW 3.5.1 为 bionic 现编（131 颗上游直接给 + 29 颗自写桩 + 1 个走 `_GLFWplatform` 表的后端 = 160 个导出；五道闸门：ELF 类与 `e_machine`、`DT_NEEDED` 白名单且必须链 `libSDL3.so`、导出面 ⊇ 那 160 个名字、未定义符号逐个在链的那颗 SDL3 + sysroot 里找得到定义、`.rodata` 里有 `aurora-sdl` 而没有 Win32/Cocoa/Wayland 那些平台入口；arm64 111,784 B / armv7 75,760 B，随 APK 装而不是走组件包），**真机一次画面都没有**。这一代从此第一次具备「窗口层那道门会通过」的条件——门的判据是候选逐个 `dlopen` 成功（APK 随装那颗走裸 soname 就命中）加上所选档位真有桌面 GL 入口点，两样都在包里的下一轮就能验，缺的只是一帧画面。它的导出面不能照 1.19.2 引用的那 48 个入口点编：六份版本 JSON 里 `lwjgl-glfw` 的 `glfw*` 并集是 **160 个**，MC 1.16.5–1.21.11 还引用了 `GLFWNativeCocoa` 那两颗桩，而 `org.lwjgl.glfw.GLFW` 一个类就要一次性解析 **117 个**函数指针字段（3.3.1；3.4.1 是 125 个），缺一个就是 `<clinit>` 抛。桌面 GL 那一样已经落地：`scripts/gl4es-pack.sh` 自编的 `libGL.so.1` 进了档位表**第一档**（`pick("auto")` 取表里第一个可用档，Mesa 那三档往后排，说明里逐档写明还要一个 X11/Wayland 显示服务），产物按运行时组件包取到运行层 `renderer/lib/`——**但这一档只过了编译门与包体闸门，真机一次画面都没有**。另外两条界线按实测六份 JSON 改了口：窗口层换家发生在 **26.2 → 26.3**（`lwjgl-glfw` → `lwjgl-sdl`），不是「26.3 及以前」；而 26.1 / 26.2 虽然仍是 GLFW 窗口层，却能走 Vulkan 后端，那两代缺的只有 `libglfw.so` 一样（这轮也编出来了，同样未真机验），要桌面 GL 的是 GL 后端那些世代（1.13.2–1.21.5；1.21.6 起 RenderPearl 直接用 UBO，gl4es 顶不住）。卡的**不是** Java：索引里 `21.0.13.1` 双 ABI 早就在，`installed_java_home` 按 `major >= required` 挑最小那份。启动链仍然先探再报：探到 glfw 才下发 `org.lwjgl.glfw.libname`（值是真正 dlopen 成功那一个，不是候选表里第一个），缺哪样就把「查过哪几个位置 / 这一档只发 GLES」原样写进拒绝理由，不再让游戏抛一份看不懂的 `UnsatisfiedLinkError`。测试机（25102RKBEC）上装了 Termux:X11，所以 Mesa 那三档在这台机上不算够不着——但那条路要把游戏窗口交给 X server（要 `DISPLAY`、要 X 服务真的在跑），与我们自己那块 SDL/GLFW 的 Android Surface 是两个屏幕，这条路一次都没验过；所以第一档仍是自编 gl4es：它直接画在窗口面上，不需要任何显示服务。
- **1.15–1.18.2 那一段（LWJGL 3.2.1/3.2.2）的 core 组件包已经编出来了，同样只过了编译门**：两档 zip arm64 339,233 B / armv7 282,671 B，strip 后三颗 `Java_*` 导出 1,398 / 2,201 / 205；逐名对账对着**同 tag 的官方 jar** 三颗都做了一遍（`lwjgl-3.2.2-natives-linux.jar` 的 `liblwjgl.so` 550,936 B、导出 1,406 颗，opengl 与 stb 那两颗分别 2,201 / 211 颗）：core 差的 8 颗全是 `org.lwjgl.system.jawt.JAWTFunctions` —— 把窗口嵌进 AWT 的桌面专有面，这条线上没有 AWT；opengl 与 stb 逐名 0 差。这一代的三处坎都记在 `scripts/lwjgl-core-zip-pack.sh` 的文件头，最要紧的一条是**别拿 fork 按 ABI 开的那两条分支**：那只是当年 CI 的配方，源码停在上游 rev 241，dynload 里连 3.2.2 自己声明要用的 `dlGetLibraryPath` 都没有，照它编会在链接期缺符号；用 fork 的 master（rev 281）。**3.1.6（1.13.2–1.14.4）换了个卡点，不是同一道门**：这一代 release 源码树里没有 `src/generated/`，整个 core 只有 5 颗 .c，而官方 jar 里那颗 `liblwjgl.so` 导出 1,220 颗 `Java_*`、其中 1,037 颗是 `org.lwjgl.system.JNI_*` —— 那批入口是上游 build 时按 `src/main/kotlin/core/**/templates/*.kt` 现生成的，包里没有，所以这一段要么跑当年那套生成器、要么照官方导出表自己生成；另外 `common_tools.c` 要 `<jvmti.h>`，NDK 30 的 sysroot 里没有这颗头（宿主 JDK 里有，补 `-I` 能编），运行期它还要 `GetEnv(JVMTI_VERSION_1_2)` 拿到接口指针，进程内 JVM 那条同样没验过。**这两档产物都还没进仓、也没上分发站**：`android-0.7.5.8` 那轮按「先真机验再发」停着，等 GLFW 那一代在真机上出过一帧画面再一起走。
- **加载器实例（Fabric / Forge / NeoForge / OptiFine）在安卓上各差不同的东西，别混着说**。这轮补的是共同的那一块：`AndroidPlan.jvm_args` 把版本 JSON `arguments.jvm` 折成进程内 JVM 的 `JavaVMOption`（`-cp` 换成 `URLClassLoader` + `-Djava.class.path`——`fabric-loader-0.20.1.jar` 的 `Knot.class` 常量池里确实读这个属性；`-Xmx`/`-Xms` 挡掉不让版本 JSON 抬高堆上限；`-p`/`--add-opens` 这类带值旗标折成 `=` 一条；值里带空格的 `-DFabricMcEmu= net.minecraft...` 整串留着）。按实测：**Fabric 是唯一现在就有版本可装的**——`meta.fabricmc.net` 对 26.4.1 回 200，loader 0.20.1 stable，7 个纯 Java 库 0 个 natives，3 条 JVM 参数无 JPMS，而 `install_fabric_profile` 本来就不需要 Java；**Forge / NeoForge 那两道已经过了第一道**：安装器不再需要 exec Java——processor 直接跑在进程内 JVM 里，26.4.1 / 68.0.4 的产物 sha1 与宿主逐字节相同（`f665d229…`，见[修复了哪些问题](#修复了哪些问题)），版本清单和 `launch_version_id` 都写进去了，启动计划那行也真的换成 `net.minecraftforge.bootstrap.ForgeBootstrap`。**第二道也过了，在 JPMS 不在安装器**：securejarhandler 的 `UnionFileSystem` 静态块那句 `Class.forName("jdk.nio.zipfs.ZipPath")` 之前抛 CNFE，原因是 Forge 的模块层拿 TCCL 当父加载器而我们那条原生线程的 TCCL 是空的；`module_property_opts()` + `⑤.5 TCCL` 之后，26.4.1 / 68.0.4 在真机从主菜单一路进到世界里（见上面那节回执与[安卓适配](#安卓适配)口径），所以 Forge 今天的诚实话是**装得上、起得来、屏幕上有画面、进过世界**。**NeoForge 仍按未验记**——同一条通道，没在真机上跑过它的安装器和启动。另：本机那两份 Forge / NeoForge JSON 是 1.16.5 / 1.20.1，属 GLFW 那一代，卡的是原生层不是安装器；**OptiFine 最新只到 26.3**（BMCLAPI `optifine/versionList` 511 条实测），同样卡在 glfw 闸门。`-javaagent` 在 `JNI_CreateJavaVM` 下挂不挂得上还没验过，遇到就在计划里明说。
- **test23 真机回执：Fabric 0.20.1 在这台手机上装成了、加载器的 16 条 JVM 参数也确实进了进程内 JVM，但没有画面**。装是走真 UI 装上的（`已安装 fabric 0.20.1，版本 fabric-loader-0.20.1-26.4.1`，全程不 exec Java）；起则在十库预检就判死——`包不完整：缺 libjnidispatch.so`，往回倒有两根因都在启动器这边：① 进程内启动整条链绕开了 `launch::prepare()`，而安卓装加载器只落清单 + profile 自己的 7 个库，原版的 67 个库（gson / oshi / azure-json…）一个都没下，真机回执是 `jar 8 条（缺 67）`；② 组件包那颗 4.5 MB 的 zip 只有一个活源，却被共用的 45 s 整体超时掐断（同一台手机 `curl` 拉它用 120 s / 37,951 B/s），而 `fetch_first` 只报最后一条错，真机看到的是拆仓后早已 404 的 Gitee 仓库副本。t24 补的就是这两条（`prefetch_missing_libraries` + 慢源专用 600 s 客户端 + 每个候选都报 + 只留活源）。顺带一条被真机否掉的注释：原版 26.4.1 自己就带 12 条 `arguments.jvm`，「原版实例是空的」不成立。另：同实例 5404 个资源对象共 485 MB 用 6 分 28 秒下完——慢的只有我们自己那台分发站，实例目录隔离导致每个实例重来一遍才是更大的那笔。
- **t24 真机回执：Fabric 26.4.1 的主菜单第一次上屏，进世界仍未验**。同一台机、同一个实例，test23 那两根因补完之后：`Created window using SDL video driver: android`、`Using graphics backend Vulkan, using drivers: 1.4.295 Qualcomm Technologies Inc. Adreno …`、`运行时回执：java.vm.info=mixed mode`（JIT 是开着的），一轮里 20 发 signal 11 全被崩溃目击者记了账而游戏活着，最后那次退出是脚本 `force-stop`、不是崩。补库那两条回执原样：`补库：需要检查/下载 1 个文件` → `补库：补齐 1 个文件（下载源 official）`——67 颗是在「安装触发的系统自动重启那一遍」里下掉的（那一遍从 50/67 被打断），脚本重启的那一遍只补了剩下 1 颗；这恰好证明 prefetch 对半截状态是幂等自愈的。
- **1.12.2 及更早缺的那道门挪了位置：运行层已经补上，卡点改到 LWJGL 2 自带的原生层**。安卓运行层索引 `aurora-android-jre-index.json` 现在是 **8 / 17 / 21 / 25 四档双 ABI**（Java 17 一条 2027-01-02 才补上：`17/aarch64` 53,469,265 B、`17/arm` 50,927,371 B，各 140 个文件，Termux openjdk `17.0.21.1` 走既有 `AURORA_JDK=openjdk-17` 重打包流程）。**Java 8 这一档不是同一条来源**：Termux 仓库里根本没有 `openjdk-8`，早先按 Pojav 那个`jre8-arm64-20220811-release.tar.xz` 下载拆开核过，`lib/` 里全是 `libnet.dylib` / `libnio.dylib` 这种 Mach-O、一颗 `.so` 都没有（同名包的另一批产物），所以当时写成「没有可靠来源」。现在吃的是 Amethyst 那条线（`AngelAuraMC/angelauramc-openjdk-build` 的 `download_jre8` 资产），`JAVA_VERSION=1.8.0_482`、双 ABI 各 34 颗 `.so`，用 `scripts/jre8-pack.py` 打成 `8/aarch64` 40,130,248 B（sha256 `4729c06d…f011c92`）与 `8/arm` 38,760,336 B（sha256 `75ffccbc…41807c5`），各 124 个文件、已经挂在分发站并支持 Range。打包闸门是纯字节的三道：ELF 类与 `e_machine`、**从 PT_DYNAMIC 真解析出来的 DT_NEEDED 名单**（不是全文扫串——第一版按子串扫，被 `libjvm.so` 里那句条件 `dlopen` 的 `librt.so.1` 误判成 glibc 版）、`bin/java` 的 PT_INTERP 必须是 `/system/bin/linker[64]`；实测两档的依赖并集只有 13 个裸 soname（`libc.so libdl.so libm.so libjvm.so libjava.so libjli.so libverify.so libnet.so libnio.so libawt.so libawt_headless.so libfreetype.so libtinyiconv.so`），一个 `GLIBC_*` 符号版本节点都没有。JDK 8 的布局也**没有拍平**成 Termux 那种 `java/lib/server/libjvm.so`：HotSpot 8 用 `os::get_library_location()` 从 libjvm.so 自己的路径反推 `java.home`，再按 `<java.home>/lib/<OS_ARCH>/` 找 `libjava.so`、`libverify.so`，所以包保持 `java/lib/aarch64/{server,client}/libjvm.so` 原样，改由启动器去找（`JVM_LIB_CANDIDATES` + `NATIVE_DIRS/NATIVE_SUBDIRS`，两代布局共用一条 dlopen 路径；32 位那档 JDK 写的是 `OS_ARCH=aarch32`，架构核对里它和我们的 `arm` 是同一档）。**但这不等于 1.12.2 能玩了**：那一代的窗口与输入层是 LWJGL 2 自带的，而它们是 glibc 编的——把 MC 自己的版本 JSON 里那些 `natives-linux` 拉下来真解析了一遍（`libraries.minecraft.net`，578,680 / 10,362 / 7,833 B 三个 jar）：`liblwjgl64.so` 的 DT_NEEDED 是 `libc.so.6 libm.so.6 libpthread.so.0 libX11.so.6 libXext.so.6 libXcursor.so.1 libXrandr.so.2 libXxf86vm.so.1 libjawt.so`，`libopenal64.so` 再加 `librt.so.1 libdl.so.2`，`libjinput-linux64.so` 要 `libc.so.6`。这套名字在 bionic 上一颗都没有，更别提它还要连 X11（`libfliteWrapper.so` 那边连的是 `libasound.so.2`）；而且这几颗的 ELF 头实测 `e_machine=62/3`，**只有 x86 与 x86_64**，arm64 上连架构都对不上。它们也不读 GLFW，所以走不到我们那套 LWJGL 3 的渲染档位表上。所以 1.7.10–1.12.2 今天仍按**未支持**记，真机也一次都没跑过——补上 Java 8 只是把「JVM 都起不来」这一层拆掉，原生层那一层还在。
- 键帽右上角那颗角标的**显示效果**在真机游戏里还没单独复核过（自动切指针那条已经复核，见上面）——按本仓库的口径，没上屏验证过的东西一律写成「已实现」，不写成「已可用」。
- 要真玩整合包，当前推荐路线仍是「`.mrpack` → 手机上的 FCL / Zalith / Amethyst」，启动器负责导出与交接。

## 致谢

Aurora 依赖并受益于以下开源项目与公共服务（排名不分先后）：

- [SDL3](https://github.com/libsdl-org/SDL)（zlib）与 `org.libsdl.app` 官方 Java 胶水 — MC 26.4 起窗口后端从 `lwjgl-glfw` 换成 `lwjgl-sdl`，窗口层的地基就是这一份；触屏注入层的 ABI 事实（事件尺寸、字段偏移、键码与掩码规则、导出符号表）全部取自它的公开头文件与 tag `4efb4a0` 源码树。
- [LWJGL](https://github.com/lwjgl/lwjgl3)（BSD-3-Clause）— 属性层与绑定面的形状是照着它读的；`liblwjgl.so` 由 `scripts/lwjgl-core-pack.sh` 从 tag `3.4.3` 交叉编译。
- [libffi](https://github.com/libffi/libffi)（MIT）、[VulkanMemoryAllocator](https://github.com/GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator)（MIT，AMD）、[FreeType](https://git.savannah.gnu.org/cgit/freetype.git)（FTL）、[shaderc](https://github.com/google/shaderc) / [glslang](https://github.com/KhronosGroup/glslang) / [SPIRV-Cross](https://github.com/KhronosGroup/SPIRV-Cross) / [SPIRV-Tools](https://github.com/KhronosGroup/SPIRV-Tools)（Apache-2.0）、[OpenAL-soft](https://kcat.strangesoft.net/openal.html)（LGPL-2.1）、[zlib](https://zlib.net/) / [bzip2](https://sourceware.org/bzip2/) / [brotli](https://github.com/google/brotli) / [libpng](https://libpng.sourceforge.io/)。
- [Termux](https://github.com/termux/termux-packages) — 14 颗 bionic 组件库的来源；「安卓 Java 运行层怎么组织目录」这一整套口径也出自它。
- [Java Native Access (JNA)](https://github.com/java-native-access/jna)（Apache-2.0 / LGPL-2.1 双许可，取 Apache-2.0）— 安卓上用的是 JNA **自己发布**的 aar 产物，不是我们编的。讽刺的是它同时也是那发「JIT 段错误」的引信（`Looking for library 'flite'` 的引导里 `Runtime.exec`），见[修复了哪些问题](#修复了哪些问题)。
- [Rust](https://www.rust-lang.org/) 与 [`jni` crate](https://github.com/jni-rs/jni-rs)（MIT / Apache-2.0）、[cargo](https://doc.rust-lang.org/cargo/) 及整个开源工具链；[Tauri](https://tauri.app/) 移动工具链提供 APK 工程骨架与生成胶水。
- [Android NDK](https://developer.android.com/ndk)（BSD-style）与 [Khronos Vulkan](https://www.khronos.org/vulkan/) / [OpenGL](https://www.khronos.org/opengl/) / [EGL](https://www.khronos.org/egl/) 规范 — 常量的数值口径以 NDK 头为准，不靠记忆。
- [Mojang Studios](https://www.minecraft.net/) — 官方版本清单、`javaRuntime` 清单与 asset 索引让这一切有可校验的地基；输入契约与原生库清单是对其发布的 client jar 做**只读**字节码分析得到的，本项目不分发也不修改游戏本体。
- **安卓路线上的同行**：[FoldCraftLauncher](https://github.com/FCL-Team/FoldCraftLauncher)、[ZalithLauncher2](https://github.com/ZalithLauncher/ZalithLauncher2)、[Amethyst-Android](https://github.com/AngelAuraMC/Amethyst-Android)、[PojavLauncher](https://github.com/PojavLauncherTeam/PojavLauncher)、[MojoLauncher](https://github.com/MojoLauncher/MojoLauncher)、[FlameLauncher-SDL3](https://github.com/FlameLaunchers/FlameLauncher-SDL3) — 这几家踩过的坑是本项目最有价值的事实来源；按[来源与许可](#来源与许可)那条界线，**只吸收事实、不搬代码**（AGPL 那家连补丁内容都没读）。已核实：FCL / Zalith 为 GPL-3.0，Amethyst / Pojav 为 LGPL-3.0——这也正是「不能内嵌别人的运行层」这条结论的依据。
- 国内可达的构建镜像：[Maven Central via Aliyun](https://maven.aliyun.com/repository/central/)、[Huawei Cloud](https://repo.huaweicloud.com/repository/maven/)、[Gradle wrapper 镜像](https://mirrors.huaweicloud.com/gradle/)，按可达性依次尝试。
- 分发与验证用的自建基础设施：aurora.qlm.org.cn（静态站、运行层索引、moddb 签名链）与边缘代理，运维记录在 `server/`。
- 还有那位一直把手机借出来跑真机轮次、并且要求「屏幕上没画面就不许说它能用」的测试者——这条线的每一句结论都是这么被逼出来的。

## 免责声明

1. Aurora Launcher 是独立的第三方 Minecraft 启动器，与 Mojang Studios / Microsoft 无关，不受其认可或支持；*Minecraft* 及相关名称是 Mojang Synergies AB 的商标。
2. 本启动器**不提供、不分发、不修改 Minecraft 游戏本体**：所有游戏文件均从 Mojang 官方源或公开镜像按官方版本清单校验下载；对 client jar 的分析限于运行所需的只读字节码查看。游玩 Minecraft 需自行持有合法访问权限。
3. 屏上虚拟按键用于让触屏设备完成游戏本来就支持的操作（点击、破坏、放置、攻击、跑步、游泳、输入命令、开关作弊）。作弊与指令是原版游戏自带的能力，请遵守你所游玩服务器的规则；在多人服务器上滥用指令存在封号风险，后果由使用者自行承担。
4. 第三方服务与上游项目的可用性与内容由其运营方负责；本项目不收集、不上传任何用户数据，联网行为仅限启动器声明的公开接口与用户自行配置的服务。
5. 本软件按 [MIT License](LICENSE) 提供，不附带任何明示或默示的担保；安卓线仍在实验阶段，实例数据与存档请在改动前自行备份。

## 许可

本仓库自己写的代码与文档按 [MIT License](LICENSE) 提供（Copyright (c) 2026 Aurora Launcher contributors）。随构建出现的第三方部分按其各自许可分发，来源、版本与取用方式逐条见[来源与许可](#来源与许可)；vendored 的 `org.libsdl.app` 保留上游文件头与 `NOTICE.txt` 署名，一个字节都没改。本仓库不提交任何第三方二进制产物——原生层要么在构建期由脚本按钉死的版本与哈希重编出来，要么在运行期作为可替换的组件包按官方发布物校验下载。
