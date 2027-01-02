# Aurora Launcher android-0.7.5.8（安卓线 · 开发中，尚未发布）

**发布口径变了**：Forge 26.4.1 在真机上第一次从「装得上」走到「屏幕上有画面、人真的进了世界」（`0.7.5.13-modprops` / 25102RKBEC，逐条回执与截图见下），所以「没画面就不发」这条不再拦 Forge。**NeoForge 仍未验**——同一个 `module_property_opts` 通道，但我们没在真机上跑过它的安装器与启动，按未验记，不写成顺带搞定。Fabric 与原版照旧。下面每条都注明是真机量过的还是只过了编译门。

- **Fabric 26.4.1 主菜单第一次上屏**（真机 25102RKBEC，`t24/round.log` 原文）：`Created window using SDL video driver: android` + `Using graphics backend Vulkan, using drivers: 1.4.295 Qualcomm Technologies Inc. Adreno …` + `运行时回执：java.vm.info=mixed mode`。一轮 20 发 signal 11 全被目击者记账、游戏活着，收尾是脚本 `force-stop`。**进世界仍未验。**
- **原版版本库补齐改成幂等自愈**（`60ab282`）：进程内启动整条链原来绕开了 `launch::prepare()`，装加载器的实例只落 profile 自己的 7 颗库，原版那 67 颗一个都没下，真机回执 `jar 8 条（缺 67）`。现在装完加载器会先 `prefetch_missing_libraries` 再启动；`补库：需要检查/下载 1 个文件 → 补库：补齐 1 个文件（下载源 official）` 是半截状态下重跑一遍的回执，证明它对中断是幂等的。
- **慢源不再被 45 s 整体超时掐断，并加了快源兜底**（`4a0f9d9` / `9dc78da`）：那颗 4.5 MB 的安卓原生组件 zip 提进仓库，下载顺序改成快源优先、分发站退为兜底。真机对照：Gitee raw `1,356,013 B/s` vs 自家分发站 `33,309 B/s`，而 45 回环是 38 MB/s——慢在跨境链路，不是 nginx（没有 `limit_rate`）。JRE 用 900 s、补库 / JNA / 组件包用 600 s 的专用客户端，且**每个候选源失败都报**，不再只报最后一条。
- **桌面 GL 那一档不再是「需要外部提供」：自编的 gl4es 产物已经落地并接进下载链**（`scripts/gl4es-pack.sh`，**只过编译门与包体闸门，真机一次画面都没有**）：上游 `ptitSeb/gl4es` 提交 `afa2a3466a91b6e84c284e95e7586107c4cbd869`（tarball SHA-256 `9d8d32f7…a14226`）是 **MIT**——本仓库先前写「gl4es 是 GPL」是错的，README、Wiki、这一节都改了口。产物只有 `libGL.so.1` 一颗（SONAME 同名）：arm64 1,388,416 B sha256 `c5678b38…f4e3cb3`、armv7 983,788 B sha256 `e6f67446…1224c0`；包里带上游 LICENSE 原文，整包分别是 513,641 B sha256 `21477937…603fbfe0` 与 477,166 B sha256 `5a82d07b…869d91`。三道闸门（ELF 类 + `e_machine`、`DT_NEEDED` 只许 `libm` / `libdl` / `libc`、入口符号齐备）之外还钉了可复现性：`build_info.c` 里的 `__DATE__` / `__TIME__` 换成提交时刻（这是对上游源码唯一一处改动），换完两档都连编两次逐字节相同，zip 条目时间也钉到同一时刻。能力上限写进档位说明：导出 1,223 个 `gl*`，VAO / instancing / FBO blit / texStorage / mapBufferRange 都在，**没有 UBO**（`glBindBufferBase`），所以顶得住 1.13.2–1.21.5，顶不住 1.21.6 起 RenderPearl 直接用 UBO 的那一批。
- **预检名单、APK 复制清单、`org.lwjgl.*.libname` 键表都改成按版本 JSON 推**（`launch::android_native_face`，**只过编译门**）：原先三张表是照 26.4.1 写死的，1.13.2 的实例会因此被拦在几颗它根本不需要的库上。`WindowBackend` 多出一档 `Lwjgl2`（1.7.10 – 1.12.2），回归用例把「推出来的结果」钉成「真机 test24 验过的那份」——26.4.1 那十颗致命库连顺序一字不差、六条 libname 键、`contextAPI=EGL` 照发；1.13.2 只剩四颗且不含 `libjnidispatch.so`，清单里没有 `lwjgl-egl` 就不下发 EGL 属性；1.7.10 三张表全空。全空有依据：把 `lwjgl-2.9.1.jar` 与 `lwjgl2.jar` 整个扫过键名，LWJGL 2 里根本没有 `org.lwjgl.*.libname`（`LWJGLUtil` 那个 `libname` 是 `getLibraryName(String)` 的参数名），库名是各模块自己写死的候选表（`AL.library_names = {libopenal.so, libopenal64.so}`），覆盖不了。所以 `props_for` 改成按代滤掉 `*.libname` 与 `contextAPI` 两条、其余原样下发，而不是给那一代发一屏没人读的 `-D`。
- **gl4es 吃的是 natives 那套已经验过的组件包通道**（`prefetch_android_renderer` → `prefetch_component` / `install_component_zip`）：落运行层 `renderer/lib/`（跨实例共用，也不和 LWJGL 3 那颗 `liblwjgl.so` 抢实例的 natives 目录），manifest 逐颗 sha256 + 尺寸 + ELF 魔数、stamp 最后写、任一颗不过就整包作废，取包顺序快源优先。顺带补一条清单条目名护栏：只接受平的文件名，带 `/`、`\` 或绝对路径的一律拒绝——逐颗哈希只保证内容对得上，管不了条目想写到目录外面去。新用例 `renderer_component_pack_lands_where_the_tier_looks` 钉住「装包的目录」与「档位表 `needs` 探的目录」指向同一个文件（脚本注释先前写的是 `renderer/gl4es/lib`，照那份放文件这一档永远探不到，日志只会说「缺桌面 GL」）。
- **GLFW 那一代的窗口层补上了：`libglfw.so` 由 `scripts/glfw-pack.sh` 从上游 GLFW 3.5.1 为 bionic 现编，后端是我们自己写的 SDL3 那一条**（**只过编译门与五道产物闸门，真机一次画面都没有**）。不照 1.19.2 引用的那 48 个入口点手写垫片：六份 `lwjgl-glfw` jar（3.1.6 / 3.2.2 / 3.3.1 / 3.3.2 / 3.3.3 / 3.4.1）的 `glfw*` 并集是 **160 个**，`org.lwjgl.glfw.GLFW` 一个类在 `<clinit>` 里就要一次性解析 117 个（3.3.1）/ 125 个（3.4.1）函数指针字段，缺一个就是类初始化抛、连栈都看不到。分工是实测的：131 个导出由上游直接给、29 个由 `scripts/glfw-shim/aurora_glfw_stubs.c` 补（原生句柄获取器 21 + IME/preedit 7 + `glfwFreeCallbacks` 1）、1 个平台后端走 `_GLFWplatform` 那张 71 槽的表（`aurora_glfw_sdl.c`，上下文全交 SDL，所以这颗不需要 libEGL 候选表也不碰 X11）。对上游源码只动三处（`platform.c` 注册一条 NULL-ID 的 aurora 后端、版本串追加 ` aurora-sdl` 指纹、CMake 源列表加那两颗 .c），五道闸门任一不过就不产出：ELF/`e_machine`/SONAME、`DT_NEEDED` 白名单且必须链 `libSDL3.so`、导出面 ⊇ 那 160 个名字、未定义符号逐个能在链的那颗 SDL3 + sysroot 里找到定义、`.rodata` 里有 `aurora-sdl` 且没有 `glfwInitWin32` 那类平台入口。产物 arm64 111,784 B sha256 `f40b2aeb…`、armv7 75,760 B sha256 `05b575fc…`，随 APK 装（不像 gl4es 那样走组件包：这颗才一百多 KiB，缺它等于那一整代进不去）。
- **LWJGL core 改成按版本 JSON 现取组件包，四档已经编出来**（`launch::prefetch_android_lwjgl_core` + `scripts/lwjgl-core-zip-pack.sh`，**只过编译门与包体闸门，真机未验**）：`liblwjgl.so` 这个名字在实例的 natives 目录里只能有一份，而 1.13.2 – 26.2 横跨 3.1.6 / 3.2.x / 3.3.x / 3.4.1 四代 core 布局。判据是逐名量出来的——把每份 jar 的 native 方法按 JNI 命名规则（`.`→`_`、`_`→`_1`、`$`→`_00024`，单遍）拼成函数名去导出表点名，看**比 APK 里那份 3.4.3 对照多出来的缺口**：3.4.1 多缺 4 颗、3.3.x 多缺 40–46 颗 core + 6 颗 stb、3.2.2 多缺 93 颗、3.1.6 的 opengl 多缺 1,162 颗。所以 `AndroidPlan.lwjgl_core_version` 从 libraries 里认 `org.lwjgl:lwjgl` 的那一段，版本对得上 APK（3.4.3）就一条请求都不发，对不上就按 `aurora-lwjglcore-<tag>-<abi>.zip` 现取一份落 natives 目录，`boot_android` 见到匹配 stamp 就不再让 APK 那三颗压它一头（顺序错了就是白下一遍）。已产出四档 × 两 ABI：3.4.1（363,980 / 319,381 B）、3.3.1（326,960 / 273,688 B）、3.3.2（334,063 / 281,393 B）、3.3.3（334,656 / 281,937 B），逐名复核后三档的多缺只剩 Windows 专有那几颗（`WGL_nwglGetCurrentDC`、`WinBase_getLastError`、`UIO_npreadv2/npwritev2` 要 bionic 没有的 `process_vm_readv`）——都是本来就不可能在这条线上出现的东西。版本号两种写法都归一：26.2 的 JSON 里 `org.lwjgl:lwjgl` 只有 `3.4.1:natives-linux` / `3.4.1:unsafe`（裸主坐标那条不存在），`3.4.3-mojang` 与从 jar 名切出来的 `3.4.3-natives-linux` 也算同一档，不归一就会出现「下载写的 stamp」和「启动前查的 stamp」互不相认。取包顺序与 gl4es 一致（Gitee raw 在前、自家分发站兜底，两条都已实测 200 与逐颗 sha256 相符）。**3.2.2（1.15–1.18.2）已编出来**（两档 zip 339,233 / 282,671 B，导出 1,398 / 2,201 / 205，对着同 tag 的官方 jar 逐名对账只差 8 颗 jawt——把窗口嵌进 AWT 的桌面专有面，这条线上没有 AWT）：那一代的回调机制是 dyncall 而不是 libffi，**头是 vendored 的**（`modules/lwjgl/core/src/main/c/dyncall/`），缺的只有实现，所以新增 `scripts/dyncall-pack.sh` 从 LWJGL 自家 fork 编三颗 .a 静态接进 core（61 颗入口逐名核过；取 fork 的 master 而不是 `master-android-arm64-v8a` 分支——那条分支只是给当年的 CI 加了层配方，源码停在上游 rev 241，dynload 里还没有 `dlGetLibraryPath`，而 3.2.2 vendored 的 `dynload.h` 第 49 行就声明了它）。另外三处：`LinuxLWJGL.h` 引的 `X11/X.h` 用两颗空壳头顶掉（唯一引它的生成码零个 Xlib 符号）；上游那颗 `wrap_memcpy.c` 是 `.symver memcpy@GLIBC_2.2.5` 的 glibc 专有招，bionic 没有符号版本表所以不收；生成码用 `fprintf` / `stderr` 却不引 `stdio.h`（glibc 的 `jni.h` 顺手带，bionic 的干净），于是加 `-include stdio.h` 而不是改上游源码。**3.1.6（1.13.2–1.14.4）换了个卡点**：这一代 core 的源码树里根本没有 `src/generated/`，整个模块只有 5 颗 .c，而官方 jar 里那颗 `liblwjgl.so` 导出 1,220 颗 `Java_*`、其中 1,037 颗是 `org.lwjgl.system.JNI` —— 那批是上游 build 时按 `src/main/kotlin/core/**/templates/*.kt` 现生成的，release 包里没有；再一条是 `common_tools.c` 引 `<jvmti.h>`，NDK 30 的 sysroot 里没有这颗头（补 `-I` 能编，但运行期要 `GetEnv(JVMTI_VERSION_1_2)` 拿到接口指针，进程内 JVM 还没验过）。`lwjgl-core-pack.sh` 会数目标文件，所以这类情况是当场失败而不是链出一颗缺几百个符号的库。3.3 那一代一开始也断在同一处——`org_lwjgl_system_libffi_LibFFI.c` 要 `FFI_REGISTER` / `FFI_VFP` 等一批**本架构没有的 ffi_abi 名字**（LWJGL 的合并头把它们写成 `NAME = -1`，上游按架构拆的头里根本没有），`libffi-pack.sh` 改成拿两风头的枚举名现判现补 `-D…=(-1)`，本架构真有的一个都不补。
- **档位表按实测改了三处**（**只过编译门**）：自编 gl4es 升到**第一档**（`pick("auto")` 取表里第一个可用档，Mesa 那三档往后排并在说明里写明还要一个 X11/Wayland 显示服务才建得出窗口表面）；zink 那条 `glfwstub.initEgl` 删掉——那是上游自研 glfw 垫片自己认的键，LWJGL 官方 Java 层没有这个键，发出去只是一条没人认领的 `-D`；窗口层换家的界线按六份版本 JSON 修正为 **26.2 → 26.3**，文档里先前写「26.3 及以前」「3.3.1 的 `GLFW` 填 37 个函数指针」的地方都换成实测量（`glfw*` 并集 160 个导出、单次 `<clinit>` 一次性解析 117 / 125 个）。测试机装了 Termux:X11，所以 Mesa 那三档在那台机上不是够不着——但走它们等于把游戏窗口交给 X server，和我们自己那块 Surface 是两个屏幕，一次都没验过；gl4es 排第一正是因为它直接画在窗口面上，不需要任何显示服务。
- **加载器版本留空时真的装最新稳定版**（`51de159` / `be19752`）：留空取到哪个稳定版要当场落 logcat，不再只在界面上一闪而过。
- **Forge 系安装器搬进进程内 JVM**（`4d363a9`）：processor 不再要求 exec Java，逐步骤跑、逐条按 profile `outputs` 声明的 sha1 校验产物，装完写版本清单并把 `launch_version_id` 指过去。
- **修掉一笔让「装对了」显示成「装失败了」的校验门**（`16b437b`，真机回执）：期望哈希取的是 `sha_token.to_string()`，serde_json 那里出来的是**序列化结果**，`"{PATCHED_SHA}"` 替换完首尾各留一个字面 `"`，于是 `f665d229…` 与 `"f665d229…"` 永远不等——产物其实已经 85,473,380 B 且与宿主逐字节相同。真机原文：`产物校验 ✓ forge-26.4.1-68.0.4-client.jar sha1 f665d229b83c07c8dea0ea784d7de6c609c7ce2d` → `写入版本清单：…/versions/26.4.1-forge-68.0.4/26.4.1-forge-68.0.4.json` → 下一次启动 `计划：mainClass net.minecraftforge.bootstrap.ForgeBootstrap · 要求 Java 25 · jar 107 条（缺 0）· … natives 目录 …/natives/26.4.1-forge-68.0.4`。顺带删掉「个位数秒就是没跑完」那条推断：1351 条补丁在真机 4.4 s 跑完，判据只有哈希。**遗留**：校验失败后不写清单 → 启动链会退回 `minecraft_version` 那份原版 JSON。「退回成原版还不吭一声」这一半已经被入口类一致性判定挡下（见下面那条），但「校验失败就干脆不写清单、用户只能重装一遍加载器」那半仍未改。
- **Forge 起不来的地方查到了具体一行，并配了两件取证工具**：死在 ⑥调用，链是 `InvocationTargetException ← ExceptionInInitializerError ← RuntimeException: ClassNotFoundException: jdk.nio.zipfs.ZipPath`（securejarhandler `UnionFileSystem` 静态块）。三种解释都做过实验排掉——模块不在镜像（`--add-modules=<不存在>` 启动期 fatal，注入 `jdk.zipfs` 不 fatal）、注入通道没生效（同轮 `JVM 档位：[-Xlog:module=info] 来源=属性` 且 `java.vm.info` 跟着变）、`-D` 没下发；现在怀疑第四种：`--add-modules` 是 `libjli` 的启动器选项，`JNI_CreateJavaVM` 只吃 JVM 级选项，而这里 `ignore_unrecognized = 1`，那两轮注入可能被静默丢掉——**这一条已经证实**，机理见下一条。为此加了 **③.5 JPMS 普查**（boot 层模块总数 + 含 `zip` 的模块名 + `jdk.nio.zipfs.ZipPath` 在 boot / platform / system / 我们的 `URLClassLoader` 四种加载器下的可见性），并把**异常栈帧改成逐帧另起行打印**（原来 5 帧 + logcat 单行约 4 KB 截断，正好吃掉 `Caused by` 之后该改代码的那几帧）。普查与深栈这一轮真机跑过了（不再是「只过编译门」），原样引用 25102RKBEC 的 `f1-forge/slice9.log`：`[aurora-boot] 模块注入：-Djdk.module.addmods.0=jdk.zipfs` + `JPMS 普查：boot 层模块 61 个，含 zip 的 [jdk.zipfs] / boot ✗（java.lang.ClassNotFoundException: jdk/nio/zipfs/ZipPath） / platform ✓ / system ✓ / 我们的 ✓`。三种可见性把话说死了：**模块在镜像里、也已经进了 boot 层，缺的是 Forge 自己那条加载器父链**——`堆栈 1/22 java.base/jdk.internal.loader.Loader.loadClass(Loader.java:510)`、`堆栈 6/22 cpw.mods.securejarhandler/cpw.mods.util.ZipUtils.<clinit>(ZipUtils.java:35)`、`堆栈 13/22 net.minecraftforge.bootstrap@2.1.7/net.minecraftforge.bootstrap.Bootstrap.secureJar(Bootstrap.java:242)`。`-Xlog:module=info` 想零重编拿名单这条路仍然作废：HotSpot 的统一日志写 fd 2，而应用进程的 stderr 不进 logcat（那一轮 `RustStdoutStderr` 里没有任何 `[info][module]` 行）。

- **查清了「每一条加载器 JVM 参数都是空转」的机理**：`--add-modules` / `--add-exports` / `--add-opens` / `--add-reads` / `--patch-module` / `--enable-native-access` / `--limit-modules` 全是**启动器（`libjli`）**的选项，而 `libjli` 做的事只是把它们记成 system property 交给 `ModuleBootstrap` 读（JDK 25 源码里的位置：`decode("jdk.module.addmods.")` 645、`jdk.module.addreads.` 688、`jdk.module.addexports.` 726、`jdk.module.addopens.` 734、`jdk.module.enable.native.access.` 862、`jdk.module.patch.` 635、`jdk.module.limitmods` 669，索引从 `.0` 起、右值按逗号分）。我们直接 dlopen `libjvm.so` 调 `JNI_CreateJavaVM`，中间没有 `libjli`，再加上 `-XX:+IgnoreUnrecognizedVMOptions`，这些写法**连报错都不报就被丢掉**——真机那 16 条里的 `--enable-native-access=ALL-UNNAMED` 和 `--add-exports=java.base/jdk.internal.misc=ALL-UNNAMED` 从来没生效过。现在由 `module_property_opts()`（`src-tauri/src/android_boot.rs`）自己翻，按通道各自递增索引，`--flag=值` 与 `--flag 值` 两种写法都吃，回执 `[aurora-boot] 模块参数改写 N 条：…`；`--module-path` / `--upgrade-module-path` / `--module` 是我们这条启动机器明确不走的路（`-cp` → `URLClassLoader` → 反射 main），遇到就只报警 + 原样下发，不假装翻过。3 条新用例锁住前缀名、索引递增和「开关后紧跟开关时不许吞下一条」。
- **TCCL 是那个 CNFE 的下半身**（这一条已经在真机量过，是本轮唯一的功能变量）：Forge 26.4 把模块层的父加载器取自 `Thread.currentThread().getContextClassLoader()`（`Bootstrap.java:112` 取值 → `:121` `ModuleLayer.boot().defineModulesWithOneLoader(cfg, cl)`；同文件 `:163` 的注释写着「Use the current classloader as the parent, if set, so that we don't get things from the bootstrap loader」，`:88` 更是直接 `var platform = ClassLoader.getPlatformClassLoader(); // Use Platform so any modules that arn't explicitly asked for can be found/hot loaded`）。桌面线的主线程 TCCL 天生是 `AppClassLoader`，父链平台层齐全；我们这条 `SDL_main` 是 `AttachCurrentThread` 出来的原生线程，TCCL 是空的 → 层的 `Loader.parent == null` → 只看得到 boot 层，而 `jdk.zipfs` 是**平台**模块，正好差这一格。于是 `⑤.5 TCCL` 一步挂上我们的 `URLClassLoader`（`debug.aurora.tccl=0` 是对照哨兵，和 addmods / sigwatch 一个套路）。

- **TCCL 这一轮的真机回执（`0.7.5.13-modprops`，25102RKBEC / Android 17，`f1-forge/tccl1.log`（12 MB，当时是 adb 边导边写的抓取，设备侧没留副本，2027-01-02 本地清理时删掉了，补不回原文件）——下面这几行是当场逐字抄进本文的片段；四张截图仍在，本轮补上文件指纹：`tccl1.png` 1,746,783 B `c280adc996b984e7fe38737783cab589`、`tccl1-b.png` 1,334,815 B `0f90619e093a010fbb364403cbbe4de6`、`tccl1-in.png` 1,288,953 B `adf36eb8439116858b739be292f0cc0f`、`tccl1-gen.png` 1,211,563 B `687161b1c194a4c9be68a6d148a2f80e`、`tccl1-sp.png` 1,134,397 B `76a46107aae3f51c3d98c2f097c75957`（md5 取的是这五个文件此刻的字节，不是当轮 logcat 的指纹））**：装机过三道闸门且机上 APK 与本地逐字节 md5 相同；五个 `debug.aurora.*` 属性先逐个 `getprop` 回读确认全为空，所以跑的是出厂档。
  - 模块参数翻译真的生效：`[aurora-boot] 模块参数改写 2 条：-Djdk.module.enable.native.access.0=ALL-UNNAMED | -Djdk.module.addexports.0=java.base/jdk.internal.misc=ALL-UNNAMED`，同轮 `[aurora-boot] 模块注入：-Djdk.module.addmods.0=jdk.zipfs`。
  - 普查口径变了，这一步是判据本身：上一轮是 `boot ✗ / platform ✓ / system ✓`，这一轮 `[aurora-boot] JPMS 普查：boot 层模块 61 个，含 zip 的 [jdk.zipfs] / boot ✗（java.lang.ClassNotFoundException: jdk/nio/zipfs/ZipPath） / platform ✓ / system ✓ / 我们的 ✓` 之后不再出 `ExceptionInInitializerError`——因为 Forge 的层现在有了父链。栈帧里能直接看到层名：`SECURE-BOOTSTRAP/authlib@13.0.85/...` 与 `net.minecraftforge.bootstrap@2.1.7/net.minecraftforge.bootstrap.Bootstrap.moduleMain(Bootstrap.java:188)`，这是 Forge 自己的模块层真的建起来了的证据，不是启动器替它模拟的。
  - `[aurora-boot] TCCL：✓ 空 → 我们的加载器`（“空”是入口实测值，“✓”是挂上之后的）。
  - 启动计划：`classpath 107 条（缺 0 个库）、游戏参数 22 个、mainClass net.minecraftforge.bootstrap.ForgeBootstrap；运行时满足版本要求的 Java 25`。
  - 游戏侧活着跑完了整条链：`ModLauncher 10.2.6 starting: java version 25.0.5.1 by Termux; OS Linux arch aarch64` → `SpongePowered MIXIN Subsystem Version=0.8.7` → `Found 1 dependencies adding them to mods collection`（jar-in-jar）→ `Backend library: LWJGL version 3.4.3+4` → `Using graphics backend Vulkan … Adreno (TM) 840 (QUALCOMM)` → `Created window using SDL video driver: android` → `Reloading ResourceManager: vanilla, vanilla, mod:forge` → `Sound engine started` → `Preparing spawn area: 16% → 29% → 57%` → `Player[local:E:5ccc5397] logged in with entity id 37` + `Player joined the game`。
  - 截图四张对得上四句话：主菜单「Forge Beta 68.0.4 (2 mods loaded) / Minecraft 26.4.1」（`tccl1.png`）；连续两张 md5 不同=在出活帧（`tccl1-b.png`）；新建世界界面（`tccl1-sp.png` / `tccl1-gen.png`）；`Loading terrain…` 之后世界真的渲染出来了（`tccl1-in.png`）。
  - 残留两件事，都不是启动器的锅，也不含糊过去：① 69 发 signal 11 全被目击者记账、`reverting to SIG_DFL` 计数 **0**，游戏活着，所以这批是可恢复缺页；② `Services are unavailable` 来自 MinecraftServices 发现，属账号/网络侧，不影响进入单人世界。

- **两条线的 UA 分得开了**（`a70a29e`）：`launcher_user_agent()` 改成取 `build_version()`（CI 注入的 tag 全量版本，本地构建回落），安卓构建在斜杠后追加 `(Android; +https://github.com/xcqm12/aurora-launcher-android)`。斜杠前的名字仍是登记过的 `AuroraLauncher`，镜像侧按名字放行不受影响；已在 [mcim-rust-api issue #12](https://github.com/mcmod-info-mirror/mcim-rust-api/issues/12) 补一条取代 2026-12-02 那笔的登记，内容照代码写：接镜像的只有 `/modrinth/v2/search`、`/curseforge/v1/mods/search`、`POST /translate/curseforge` 三个接口，项目详情与文件本体都不经镜像（自家只读代理 + 官方 CDN，落地校验大小与 SHA-1）。
- **Java 17 / Java 8 两档运行层都真的挂上分发站了**（`download/runtimes/android/aurora-android-jre-index.json`，`generated=2027-01-02`，只 append 不重排，现在 8 条记录）：
  - **17**：`17/aarch64` 53,469,265 B `sha256 1d3a2931588625c6c68eeab52b9e850c03ff81a529b89ad9d519242862b08196`、`17/arm` 50,927,371 B `sha256 bf1735f96b2d33fa178415254f624979d73acf2b84eae6a224aef0deba5cd644`，各 140 个文件，来源 Termux openjdk `17.0.21.1`，走既有 `scripts/jre-pack.py`（`AURORA_JDK=openjdk-17`），目录布局与 21/25 逐字段一致（`java/lib/server/libjvm.so` + RUNPATH 改 `$ORIGIN`）。这台 Windows 和 45 各打了一份做交叉核对：**280 个成员的 `file_size`、`CRC32`、`compress_size` 全部相等**，所以两份内容相同；zip 的 sha256 不同只因为 45 只有 CPython 3.6.8。  - **8**：Termux 里没有 `openjdk-8`，所以这条不是 `jre-pack.py` 那条链。吃的是 Amethyst 一线已经做好的 bionic 移植（`AngelAuraMC/angelauramc-openjdk-build` 的 `download_jre8` 资产，按 `NewJREUtil.java` 的 URL 模板取），`JAVA_VERSION=1.8.0_482`、两档各 34 颗 `.so`。新脚本 `scripts/jre8-pack.py` 打成 `8/aarch64` 40,130,248 B `sha256 4729c06deb7ed0de5030209c0ded12fb517e67927a18183f1906cc322f011c92` 与 `8/arm` 38,760,336 B `sha512 65aeca43…e49fa39e`（sha256 `75ffccbca9d90ef91febd8256ce7d86b9bb27a9c40ee306e0c3b9bc8841807c5`），各 124 个文件，已经 `chown www:www` 放进站点目录，`curl -r 0-1023` 两档都回 **206**（Range 可用，断点续传有戏）。
  - **闸门是纯字节的三道，而且第一版误判过一次**：ELF 类 + `e_machine`（183 / 40）、`bin/java` 的 PT_INTERP 必须是 `/system/bin/linker[64]`、以及**从 PT_DYNAMIC 真解析出来的 DT_NEEDED 名单**里不许有 glibc 那一套带 ABI 号的 soname。最初按整块字节扫子串，结果 `lib/aarch64/server/libjvm.so` 被报成「有 glibc 痕迹 librt.so.1」——那颗库根本没依赖它，那句只是 `dlopen` 的字符串常量（`readelf -d` 实测 `jvm needed: [libm.so, libdl.so, libc.so]`、`libjava needed: [libjvm.so, libverify.so, libdl.so, libc.so]`）。改成走 ELF 头 → PT_LOAD 地址换算 → PT_DYNAMIC，并且**解析不出依赖表就失败退出**（宁可不发也不放行看不清的包）。两档的依赖并集回执都是同 13 个裸 soname：`libc.so libdl.so libm.so libjvm.so libjava.so libjli.so libverify.so libnet.so libnio.so libawt.so libawt_headless.so libfreetype.so libtinyiconv.so`，零个 `GLIBC_*` 符号版本节点。这批产物是对着 AOSP bionic 编的、不是 NDK，所以**包里没有 `.note.android.ident`**，那条不能当判据。
  - **JDK 8 的目录形状被刻意保留，改的是启动器**：HotSpot 8 用 `os::get_library_location()` 从 libjvm.so 自己的路径反推 `java.home`，再按 `<java.home>/lib/<OS_ARCH>/` 找 `libjava.so` / `libverify.so`，所以包仍是 `java/lib/aarch64/{server,client}/libjvm.so` + `java/lib/aarch64/jli/libjli.so` + `java/lib/rt.jar`，没有拍平成 Termux 那种 `java/lib/server/`。`android_runtime.rs` 因此改成两种布局都认：`JVM_LIB_CANDIDATES` 按 `lib/server` → `lib/<arch>/{server,client}` 的顺序找（两者都在时仍吃扁平那份，保证 17/21/25 的老路径一字不变），`NATIVE_DIRS × NATIVE_SUBDIRS` 找 `libjava.so` / `libjli.so`，`lib/server/libjvm.so` 不在时才要求 `lib/rt.jar`（缺了它 JVM 起得来但一个类都加载不了），`libs/{libz,libc++_shared,libandroid-spawn}.so` 只在真有兄弟 `libs/` 目录时才检查；`LD_LIBRARY_PATH` 改成 `<java.home>/lib` 打头再拼 JDK 自己的 arch 目录，`<java.home>/lib` 不再是唯一入口。32 位那档 JDK 写的是 `OS_ARCH=aarch32`、我们的索引按安卓 ABI 写 `arm`，所以架构核对加了别名，否则 armv7 的 Java 8 包会被判成「架构不符」。
  - **`install()` 以前永远下最新那一档**，这是个真 bug：按钮拿的是 `pick_entry(..., required = 0)`，也就是「有最新的就下最新的」，所以 1.12.2 的实例点「安装运行层」会白下 60 MiB 的 Java 25。现在命令多一个可选 `instance_id`，Rust 侧读该实例版本 JSON 的 `javaVersion.majorVersion`（沿 `inheritsFrom` 往上找，加载器那条常常不重复写），拿它去 `pick_entry_for`，读不出来退回 0 = 老行为。为什么不建 `LaunchContext`：这个按钮的意义就是「在启动之前把对的运行层装上」，而上下文会顺带做账号、资源、natives 那一整套准备，装个 JRE 不该依赖它们。两档 zip 都不进仓（40 MB × 2），所以 `zip_urls` 里那两条 GitHub release 兜底现在仍是空的，要让它们有意义得先把资产挂到 `android-*` tag 上——这条按已知缺口记，不当已完成。
  - **Java 8 到位 ≠ 1.12.2 能玩**：那一代的窗口与输入层是 LWJGL 2 自带的，把 MC 自己的版本 JSON 里那几个 `natives-linux` 拉下来真解析了一遍（`libraries.minecraft.net`）：`liblwjgl64.so` 的 DT_NEEDED 是 `libc.so.6 libm.so.6 libpthread.so.0 libX11.so.6 libXext.so.6 libXcursor.so.1 libXrandr.so.2 libXxf86vm.so.1 libjawt.so`，`libopenal64.so` 再加 `librt.so.1 libdl.so.2`，`libjinput-linux64.so` 要 `libc.so.6`，`libfliteWrapper.so` 连的是 `libasound.so.2`；而且这几颗的 ELF 头实测 `e_machine=62/3`——**只有 x86 与 x86_64**，arm64 连架构都对不上。所以 1.7.10–1.12.2 仍按**未支持**记，且**这台手机一次都没跑过 Java 8**：这一档今天只有静态闸门和分发回执，没有真机画面。

- **卡片写着 Forge、起来的却是原版，这条现在会当场拒绝**：`launch_version_id` 为空时启动取的是 `minecraft_version` 那份 JSON（`lib.rs:6889-6892` 的回落），而导入 .mrpack 会把 `launch_version_id` 显式置空（`packs.rs:436`）——于是实例记着 `loader=forge`、启动的却是原版入口，出的那屏原版画面很容易被当成「Forge 装好了」的回执（真机 2027-01-02 那次就是这么误判的）。安卓线现在读完那份 JSON 再决定：入口类还是 `net.minecraft.client.main.Main`，而加载器属于 fabric / legacyfabric / forge / neoforge / optifine / cleanroom 这六种，就不启动，报错里写明「查过哪个文件、里面 mainClass 是什么、该去哪一步装」。LiteLoader 与 LabyMed 不改入口、只挂 tweak，所以 JSON 里有 `tweakers` 或 `tweakClass` 时放行，不误封这两条线。这条只挡「标签与文件不一致」这一种误读：Forge 26.4.1 与 Fabric 26.4.1 各自那几轮的画面回执见上面几条，不因这里改动而变；被挡下的是「记录写着加载器、版本文件其实还是原版入口」那种实例。
- **屏上按键从「27 条固定动作」变成「能改能加」**（本轮新增，**已在真机上屏**：`0.7.5.8-t27` 第一轮按出四个缺陷，修完的 `0.7.5.8-t27b` 逐条重验，回执见下面「真机第一轮」那条）：
  - **108 键的键位表**：`android_input.rs` 新增 `KEYBOARD`（16+61+6+4+17+4=108，逐颗带物理分区名；颗数、唯一性、分区齐全、与 34 条常用候选同名都进了断言）。面板里点一行不再是 34 项下拉，而是一把按物理分区成排摆开的键盘；小键盘的 1 与主键盘的 1 分成两排（`sc::ONE=30` vs `sc::KP_1=89`，《Minecraft》也是 `INPUT_K_1` / `INPUT_K_KP_1` 分开认）。媒体键 127 / 128 / 129 / 271 超出 255，走 `keycode_of` 的 `SDLK_SCANCODE_MASK` 那一支，所以现在也绑得出去。
  - **布局编辑**：键帽可拖中心挪位置、拖右下角改大小、点右上角 × 删除，摇杆同样可挪可缩可删；几何按**占安全区宽高的比例**存两份 SharedPreferences（操作 / 指针各一份），`layout()` 只在有比例表时才走这条路——**没编辑过的设备仍走写死的出厂几何**，老机器的画面逐像素不变。
  - **真机第一轮按出的四个缺陷**（`0.7.5.8-t27` 上屏发现，`0.7.5.8-t27b` 修完重验；四处都在 `AuroraInputOverlay.kt`，编译门一句都没报）：① 拖拽不跟手——`editDrag` 把「手指当前位置」直接当中心写，按下点偏出中心多远键帽就凭空跳多远，往左上拖立刻被夹到 (0, 0)，现在起手同时记中心与落点、每帧按「中心 + 位移」折算；② 第二下无条件弹键表——原来在 `editDown` 里就 `pickKeyboard()`，按住选中那颗往外拖会被抢成换键，现在改成松手时按位移判（阈值 `DRAG_SLOPE = 12 px`），原地松手才换键；③ 按过「恢复布局」之后编辑器整体失灵——恢复把内存比例表清成 `null`，此后找不到 `Spec` 直接 `return`，新增 `editableSpecs()` 就地按当前画面折算一份再改；④ 同样在恢复之后删除是空操作却照打「已删除按钮 …」——`removeSpec` 现在也走 `editableSpecs()`，另一模式仍只在真有存档时摘，不凭空造布局。真机原文（25102RKBEC / `ff56b154`，包 sha256 `1d095426…384c16`，三道装机闸门全过、五颗 `debug.aurora.*` 回读为空）：`已挪位 pick_block → 中心 (0.753, 0.524) · 尺寸 (0.11, 0.111)，这一指走了 (-455, -182) px`、`已新增自定义按钮 cu-911819（自定义）→ 键 F5`、`布局已存盘：操作模式 0 个元素，指针模式 11 个元素（0 = 这一模式按出厂几何摆）`；起手势中心反算 = (2458, 880)，正是指针档右列第三行那颗。存盘后 `install -r` 与整进程重启都不丢。
  - **玩家自定义按钮**：`cu-` 前缀（`CUSTOM_PREFIX` / `is_custom_id` 校验前缀、长度与字符集），走内置动作同一张覆盖表、同一个 `nativeAction`，所以「先起名、挑中键才落地」这条链路的语义仍在 Rust 侧被测；「内置键位全部恢复默认」现在保留 `cu-*`，不再把玩家加的按钮清成死键。
  - **新增第 18 个 JNI 入口 `nativeForgetBinding(id)`**：删按钮要先按**当前**绑定补发一次抬起、再摘掉覆盖项。反过来（先删 id 再松键）就永远松不掉——按住类动作会一直卡在下行状态，人物一直往前跑。
  - 配套 4 条新用例（`keyboard_table_is_a_complete_108_key_board` / `every_keyboard_key_names_itself_instead_of_falling_back_to_a_number` / `custom_button_ids_round_trip_through_the_archive` / `catalog_json_carries_the_keyboard_zones_and_custom_rows`），`android_input` 从 17 → 21 项；`cargo check --offline --target aarch64-linux-android --lib` 与 `--target armv7-linux-androideabi` 都 0 退出，`:app:compileArm64ReleaseKotlin` BUILD SUCCESSFUL。
  - **顺带更正 v0.7.5.4 那条结论**：「游戏内按键走 TouchController 模组」只在**把 `.mrpack` 交给 FCL / Zalith / Amethyst** 时成立；Aurora 自己这条进程内路线的按键层就挂在 SDL 的 Surface 之上，不需要那个模组。前端两处文案（`src/App.tsx`）与 Wiki 同步改掉。
- **门禁**：桌面 `cargo test --offline --lib` **292 个用例 / 287 passed / 0 failed / 5 ignored**（2027-01-02 实跑；比上一版多的 4 条是键位表与自定义按钮那批（见上一条），另有 5 条分别是模块参数翻译那批、Java 8 的两种布局与 `aarch32` 别名、`required_java_from_versions` 走继承链、「索引里必须有 Java 8 且要 17 时不许升档」，另有 1 条是连写两遍的 `#[test]` 去重，最后 1 条是加载器标签与版本 JSON 入口类的一致性判定），`cargo check --offline --target {aarch64-linux-android,armv7-linux-androideabi} --lib` 都 0 退出、只剩那 3 条既有 `never_used` 警告（Windows 上桌面 check 根本不编 `cfg(target_os = "android")`，安卓那两条才是这道改动的门），`npx tsc --noEmit` 也是 0。

- **代码体检第三轮：1741 → 1631**。报告头部（2027-01-02 14:30）：致命 1 / 严重 2 / 一般 382 / 提示 1246，圈复杂度 3.8、重复率 25.92、有效代码 32,427 行；这一轮只动我们自己的代码——28 个我们自己的 Java 文件（27 个 `mod/**/*.java` + `src-tauri/resources/AuroraOptiFineDriver.java`）里 67 处单行 `/** */` 拆成三行、7 处注释前补空行、20 处类级文档补 `@since 1.0.3`、6 处 `x.equals("字面量")` 翻成常量在前、382 行 import 按桶序重排；`scripts/jre-pack.py` 四处切片空格与 `mcmod-search-proxy.py` 一处 E305。闸门是 `javac` 语法 + 「剥掉注释后代码流逐行相同」的自证脚本，除那 6 行判等方向外一字未改。顺手更正一处记错的归属：「javadoc 描述与标签之间要空行」那几条按分组解析后全在 `SDLActivity.java`（293 / 317 / 892 / 1579）与 `SDLControllerManager.java`，我们自己的代码里 0 处，之前是被平铺抓取的错位骗了。按拒绝记的：规则要求写死「Copyright (c) Huawei Technologies Co., Ltd.」版权头，我们的文件头是自己的 MIT 声明。

，并把上一轮自己埋的雷翻了出来**。报告头部（2027-01-02 13:21）：致命 1 / 严重 3 / 一般 448 / 提示 1289，圈复杂度 3.8、重复率 25.89、有效代码 32,467 行；`参数设置` 弹窗只有 Java 编译工具、Maven 命令、Python 与 HTML 开关，**没有路径排除也没有规则集入口**，所以只能逐条判定。逐条口径与理由写在 README 的「代码体检」一节，这里只记结论：
  - **上轮引号转换吞掉了 22 处正则 flags**（`/&g/`、`/\.lrc$i/`、`/music\.163\.comi/`），`esc()` 与分享链接归一化因此整体失效而页面看着一切正常——曲目名原样进 `innerHTML`，等于自己开 XSS 面。全部修回，可见名也走 `esc()`。判据是把网易云歌单链接粘进 `#pl-url` 后 toast 从「不支持的链接类型」变成 `获取失败：网易云接口 HTTP 404`（本地没有 `/musicapi`，404 才是解析走通的证据）。
  - **两页脚本现代化**：`music.html` 230 `var`→`let` / 96 函数表达式→箭头 / 70 紧贴 `}` 的空分号 / 50 行 `if`、`else` 补花括号 / 44 拼接→模板，`index.html` 58 / 32 / 15 / 8 / 6；装饰性 `<i>` 全改 `<span>` 并同步四条 CSS 选择器与 `createElement('i')` 那 24 根频谱条。浏览器实测 `#mini > span` 24 根、整页 `<i>` 0 个、`mp-bar` 是 `SPAN`、时钟在走。**「`var` 是有意写 ES5」这条上轮口径作废**——那两页从没真按 ES5 写过，下限现在写明 ES2015。
  - **严重级那条「开了不关」**：`jre8-pack.py` 的 `tarfile.open` 与 `extractfile`、算 sha 的回读都进 `with`；`android-natives-pack.sh` 内嵌 Python 的 `open(deb).read()` 同改；`mcmod-search-proxy.py` 的 `urlopen` 响应加 `finally: resp.close()`。过 `py_compile` / `bash -n`。
  - **伙伴模组 68 处公开成员补 javadoc + 5 处顺序**（`fd347d9`）：`@SubscribeEvent` 夹在 `/** */` 与成员之间时文档注释根本没挂上，文档注释要在注解之前。
  - **`export-wiki.py` 的 mermaid 引导脚本现代化**：改生成器一处，101 页产物的 `var` 清零；重导后 `docs/wiki/` 逐字节不变。顺手把 `scripts/__pycache__/generate-promo.cpython-313.pyc`（在 ignore 规则之前提交的）从版本库摘出来。
  - **顺手把分发站的音乐代理真的挂上了**：`aurora-musicapi.conf` 一直只在仓库里，线上 vhost 没有 include，宝塔 `extension` 目录是空的，所以站内 `/musicapi/*` 全程 nginx 404，在线导入/歌词/试听流都不可能出数据。现在改成在 443 server 块显式 include（注释掉那行即回滚），每条 location 补 `aurora_api` 限流；`lrclib.net` 与 `c6.y.qq.com` 有真 AAAA 而 45 无 v6 出口，字面 `proxy_pass` 一律 502，按变量式 `resolver ipv6=off` + `rewrite` 剥前缀钉回 A 记录。终局判据是真浏览器：粘 `https://music.163.com/#/playlist?id=3778678` 之后 toast `已获取「热歌榜」共 200 首`、渲染出 200 个曲目名。`/musicapi/qlm/` 仍 502，那是 154 上 `api.qlm.org.cn` 后端没在提供（从 45 与从本机两条路都是 502，回执带 WAF 的 `sl-session`），不在本站这一侧。
  - **仍按「上游原样」记的**：抽样里占一半条目的 `src-tauri/gen/android/**/org/libsdl/app/*.java`（12 个文件，含唯一那条致命和两条严重）是 libsdl.org 原样源码；`prefer-template` 剩 42+19 条全是拼 HTML 字符串；`music.html` 那两条「捕获组该改成非捕获」是误判（三个组都在用）；`duration_sec` / `track_name` / `new_format` 是接口参数名与 IndexedDB 已存键名，改了就是换接口或让老用户的收藏失效。

# Aurora Launcher android-0.7.5.7（安卓线）
- **0.7.5.7 是第一个把整条真机链打进正式版的包**（数字都取自真正打出来的 zip 清单）：`0.7.5.6` 那三个已发布的包每个 ABI 只有 `libaurora_launcher_lib.so` 一颗（arm64 9,834,208 B / armv7 6,700,408 B），这一版每个 ABI 各 **9 颗**——`libaurora_launcher_lib.so` + 自研 `liblwjgl.so` / `liblwjgl_opengl.so` / `liblwjgl_stb.so` / `liblwjgl_vma.so` + 按上游 SDL3 源码重编的 `libSDL3.so` + 自写 Vulkan 垫片 `libaurora_vk_surface.so` + `libflite.so` 与 `libflite_cmu_us_kal16.so`。三包：arm64 20,081,668 B `bb41421f59485c0ae687885aa859a0364de1d0e367e288775753d47d81af7983`、armv7 16,079,894 B `16e3c75ccb9b3245b56876a86eaf72ddc95b0fd33fc9ab30b68f32d0cb102207`、universal 30,039,754 B `9dec09abe2dcafda23cfc91450729b50b7c544df6bd8fecfd0ece88fed6c4e0c`；`apksigner verify` 三只都 `Verifies`（v2 true / v3 true，`CN=SevenZeroMeowTeam`），badging `versionCode='7005' versionName='0.7.5'`、`sdkVersion:'24' targetSdkVersion:'37'`。
- **arm64 包与真机那一轮逐字节相同**：`cmp` 对照 15:35 那份出过 79 fps / 指针切换 / 焦点守卫回执的 `Aurora-Launcher-0.7.5.4-quiet-pointer-arm64-release.apk`，回 `BYTE-IDENTICAL`。**universal 不是**——9 颗里 8 颗与单架构包逐字节相同，唯独 `lib/arm64-v8a/libaurora_launcher_lib.so` 大 4,096 B，`readelf -S` 定在 `.rodata`（`0x13d684 → 0x13e684`，后面的段整体后移），而 `.dynsym` 名单与 25 个图形符号集合逐名一致，所以差的是数据不是接口。这句话只到「接口一致」为止，别读成「universal 也在真机上跑过同一份字节」。
- **32 位这条腿今天补上了真机表**：`devlibs/` 里那份「32 位基线」早被 `pull-devlibs.sh` 落盘路径写死的老 bug 刷成了 ELF64（`check-native-deps.sh` 的类别断言当场拒绝，包本身没问题）。从纯 32 位机 M2006C3LC（`abilist32=armeabi-v7a,armeabi`、`abilist64` 为空）重拉 `/system/lib`，8 只全是 ELF32；`0.7.5.7-armv7` 与 `universal/armeabi-v7a` 两腿都是 `libSDL3.so` 的 63 个、`libaurora_launcher_lib.so` 的 25 个图形符号**全在真机导出表里**，64 位两腿同样对 `devlibs-arm64`（25102RKBEC）过。
- **闸门里那些 `0 个图形符号` 是量出来的 0，不是脚本没跑**：`liblwjgl_opengl.so` 整只只有 3 个 UND（`__cxa_finalize` / `__cxa_atexit` / `__register_atfork`），`libaurora_vk_surface.so` 9 个里带 `dlopen` / `dlsym` / `dlerror`——GL/VK 入口是运行时 dlopen 解析的，链接期压根没有可拼错的名字。这几行的 0 由 `gate-0757.sh`（空集一律判失败）与 `readelf --dyn-syms` 全量清单一起背书，arm64/universal 25 个符号集合仍是齐的。
- **踩到的新坑（`MSYS_NO_PATHCONV` 的作用域）**：这个变量要**只贴给 adb**，别 export 给整个脚本。它一开，`llvm-readelf.exe -h /c/...` 就读不到文件，ELF 类别断言拿到空字符串，于是把一次已经成功的 pull 报成 `ABI-MISMATCH libEGL.so：/system/lib 里是 ，但这次要的是 arm32（ELF32）`。判据：同一份缓存单独跑 readelf 出 `ELF32`，把变量收回到 adb 那一行就一次过。
- **「一开 JIT 就死」这条命是量出来的，不是推的**（25102RKBEC / Android 17，日志原样引自真机）：JNA 找 `flite` 那次 `Runtime.exec` 经 `libandroid-spawn.so`（bionic `posix_spawn` 是 vfork 语义，exec 之前父子共用同一张信号表）把**父进程**的 `SIGSEGV` 处置打回 `SIG_DFL`，之后本来 HotSpot 会自己改 pc 修掉的轮询缺页没人接，libsigchain 打出 `reverting to SIG_DFL handler for signal 11` 就死；只有 `-Xint` 不发这类缺页，所以之前一直"能跑"。修法两道都验过：① 内置 `-Djdk.lang.Process.launchMechanism=FORK`（进程内 JVM 收不到 argv 里的 `-D`，一切走 `sys_props`）；② `aurora-sigwatch` 线程只在处置真的变成 DFL/IGN 时按装机那一份装回去、封顶 16 次、可用 `debug.aurora.sigwatch=0` 关掉。判定轮四个计数跑出 `0/0/0/0`，整份 logcat 里 `libandroid-spawn` **0 次**。
- **出厂档因此换回分层编译**：`ANDROID_JIT_DEFAULT` 从 `-Xint` 改回空串（`none` 留作对照哨兵，不是开关）。同一台机的 F3 截图：**79 fps / Server 5.1 ms**；`-Xint` 那轮是 **7 fps / Server 100.9 ms**。测速口径写死在文档里：一律以 F3 为准——`dumpsys gfxinfo` 那个 69 fps 量的是应用 UI 层不是游戏层，`T: 120 (mailbox) @120Hz` 是同步模式与刷新率而不是帧数。
- **开合成台 / 背包自动切鼠标指针已出厂**：判据是 SDL 的 **bit16 relative mode**，不是「放开鼠标」，而且 **F3 不算界面**；浮层每 500 ms 复查一次 `followGui()`，开机先按 POINTER 校准到第一次真的观测到 grab。真机两对开合照：背包开 → 角标「指针」，ESC 关 → 角标「操作」。
- **再加一道焦点守卫**：通知栏、下拉状态栏都会让 MC 暂时放开相对模式，那不是玩家开了界面。上一版在真机栽过一发——`15:21:37.701 FocusPlugin onNotificationPosted` 之后 **1 ms** 就打出 `界面开（抓鼠标位=0x7）`，摇杆白闪一秒；判据补 `if (!hasWindowFocus()) return` 之后，同一台机重跑一轮 210 条通知事件，`界面开` 距最近两条通知 **0.894 s / 0.423 s**，没有再贴脸误开。
- **崩溃现场现在拿得到**：正式版 APK 不可 debuggable、`run-as` 用不了，日志面板又要翻页，所以现场文件只能落应用自己的内部目录（外部 `Android/data` 对应用自身是 EACCES），由**下一次启动**以 `[aurora-crash-prev]` 前缀倒回 logcat；装机回执是 fd=190 的横幅 + `rc=126`，下次启动真倒回来了。自写目击者 `android_crash_witness.rs` 的寄存器读取按架构分道：aarch64 走 `mcontext_t`、armv7 走 `sigcontext`。**armv7 这一路只过了编译门**——手边这台对照机是纯 32 位用户态、连 64 位包都装不进，所以不能说它在 armv7 上能打日志。
- **自己的日志不再淹没现场**：Vulkan surface 垫片改成只在头六次调用打日志，一轮真机 logcat 里我们自己的占比从 **18% 降到 0.8%**。垫片本身是否必需仍未做 A/B（`test22` 计划：收窄成只改 transform + `debug.aurora.vksurf` 开关），这句话不要当成结论。
- **三道装机闸门缺一不可**：`pull-devlibs.sh`（必须显式带 `/system/lib64 arm64` 两个参数，否则把 arm64 的缓存刷成 ELF32——这个 bug 之前真的把 32 位基线覆盖过）+ `check-native-deps.sh` + `gate-0757.sh`（符号集合为空集一律判失败，路径写错时两边都是 0 个符号、`diff` 会假装通过）。
- **安卓线从桌面仓的分支拆成独立仓库**：GitHub `xcqm12/aurora-launcher-android` 与 Gitee `xcqmtd/aurora-launcher-android`，桌面两个仓的分支列表里已经没有 `aurora-launcher-android`；`android-<版本>` tag 的约定不变（拆仓没有把 `build-windows.yml` 摘掉，所以在新仓里发 `v*` 一样会重刷桌面包）。
- **README 按独立仓重写**：新增「修复了哪些问题」（11 项）与「踩到了什么坑」（装机与环境 / 可观测性 / 注入层与 SDL / 构建与发布四组）两节，「来源与许可」按五类分层把自研 / 上游源码重编 / 协议事实 / 许可兼容部件 / 运行时组件包界线写清，另有「自研内容」「文档与 Wiki」「致谢」「免责声明」。

- **安卓线与桌面线彻底分开**：安卓发 `android-<版本>` tag，桌面继续 `main` + `v*`；这一条线在 2027-01-01 已经从桌面仓的分支拆成独立仓库（GitHub `xcqm12/aurora-launcher-android` · Gitee `xcqmtd/aurora-launcher-android`）。原因是 `build-windows.yml` 只认 `push.tags: v*`——`v0.7.5.6` 那次 CI 把 10 个桌面包重刷进同一条 Release 并盖掉了手传的 `SHA256SUMS.txt`。运行层索引 `download/runtimes/android/aurora-android-jre-index.json` 只 append 不重排（`pick_entry_for` 按 abi + 需要的 Java 主版本挑，与顺序无关，但重排会让线上文件和历史对不上），下载兜底顺序：分发站 → GitHub/Gitee 分支副本 → `android-*` tag → `v*` tag → `releases/latest`。
- **把 FCL / Zalith / Amethyst 的渲染档位做法汇编成数据表**（新模块 `src-tauri/src/android_renderer.rs`，8 项单测）：六个档位 zink / turnip / llvmpipe / angle / system-gles / gl4es，每条写清要哪些 `.so`、哪些 `share/vulkan/icd.d/*.json`、下发什么 env 与 `-D` 属性。可用性只看文件在不在、缺哪个报哪个，不看机型名单；`{prefix}` 展开到根目录、`{abi}` 同时用于 `needs` 与模板（ICD 清单名带 abi，写死 aarch64 在 32 位机上会指错）。吸收的是包名 / soname / 路径 / 约定这类协议层事实——上游 FCL、Zalith 是 GPL-3.0，Amethyst、Pojav 是 LGPL-3.0，本仓库 MIT，**没有一行代码来自它们**。
- **启动链接上档位**：`android_boot` 先从 classpath 的 jar 推窗口后端（`lwjgl-glfw` → GLFW，`lwjgl-sdl` → SDL），按 abi 选档位，env 走 `setenv`（Mesa/ANGLE 是运行时 `getenv`，JVM 起来再设就晚了；`LD_LIBRARY_PATH` 改了没用，linker 早缓存过），属性走 `-Dorg.lwjgl.librarypath` / `-Dorg.lwjgl.<模块>.libname`（接受绝对路径）/ `java.library.path`——**追加不是替换**，Termux 的 `$PREFIX/lib` 与系统目录都要在里面，Mesa 的兄弟依赖才找得到。选不出档位时 `renderer_note` 原样写进启动消息，不静默。
- **运行层索引补 Java 25**：四条 `abi × java`（aarch64/arm 各 21、25），Termux openjdk `25.0.5.1` 重打包（aarch64 64,311,846 B / 154 文件，arm 59,863,382 B / 153 文件）。一个进程只能一个 JVM，换 Java 主版本要把启动器从最近任务划掉重开。
- **修了 `system_dirs` 的 32 位真 bug**（`31eae9f`）：以前 `abi != "aarch64"` 只返回 `/system/lib/egl`，少了 `/system/lib` 与 `/vendor/lib`——32 位机器的系统库就在 `/system/lib`，写 `lib64` 等于没加。顺手删掉注释里那句没核对过的「Android 15（SDK 36）起 linker 不再隐式加 `/system/lib64`」，改成说清 `System.loadLibrary` 只读 `java.library.path`、Mesa/ANGLE 的 `DT_NEEDED` 会回落系统 `libEGL`/`libGLESv2`。wiki 的两处说明同步改掉。
- **找回被误删的 wiki 源页**：`97c024b` 连带删了 `.qoder/repowiki/zh/content/实例与启动管线/存档自动备份与崩档回退.md`（RepoWiki 自动刷新会把手写页折进别的页），线上一度只剩导出物；这次把源页恢复，并把 `docs/wiki/` 副本重出对齐——之前只提交了源页与站点，仓库里的副本还是旧的。
- **门禁结果**：`cargo test --offline --lib` **259 个用例 / 254 passed / 5 ignored**（含 `android_renderer` 8 项、`android_input` 17 项与 `vanilla_library_items` 用例，2027-01-01 在安卓线 HEAD 实跑），`cargo check --target aarch64-linux-android` 与 `--target armv7-linux-androideabi` 都 0 退出（Windows 上 `cargo check` 不编译 `cfg(target_os="android")`，armv7 那条才是真闸门）；`check-egl-tokens.sh` 21/21 与 NDK 头一致，`check-jni-signatures.sh` 27/27 与 `android.jar` 一致且源码在用；符号门禁 arm64/universal 的 25 个 `egl*`/`gl*`/`ANativeWindow*` 未定义符号全部在 64 位真机导出表里，同一架构在单架构包与 universal 里逐名一致。
- **门禁当场抓到的两件事**：其一，`pull-devlibs.sh` 读 `AURORA_DEVLIBS` 只做最后计数、落盘路径却写死，导致给 64 位机拉库把 32 位基线缓存覆盖成了 ELF64（两份 `libEGL.so` md5 相同）——现在按目标目录落盘、可指定期望 ELF 类别、类别不符就退出；其二，armv7 包比已真机核对过的 `0.7.5.6-armv7` 多引入 `eglGetProcAddress`、`glGetError`、`glGetIntegerv` 三个名字（来自 `768a3ae` 的 GLES3 索引枚举修复），32 位真机表已经不在了，改按 NDK 的 LP32 stub 逐个认：三个名字分别在包里真的链了的 `libEGL.so` / `libGLESv2.so`（`DT_NEEDED` 实测）里导出，14 个 API 档全有。
- **补上了原版安装入口**（这一步是真机测出来的缺口，不是猜的）：「安装包 → Minecraft」档此前只有「创建原版实例」一个按钮，页面说明原样写着「游戏本体下载与启动链路仍在开发中」，而 Fabric / Forge 那侧才有 `下载安装器` / `安装到实例`——这就是进程内启动必然停在版本 JSON 预检的直接原因。现在 `loaders::install` 认 `loader == "vanilla"`：先由 `ensure_vanilla` 落版本 JSON 与本体 jar，再按 `launch::vanilla_library_items` 下**启动计划真正会去读的那批库**（同一套 `rules_allow` + `library_artifact`，所以不会装进一堆计划根本不看的 jar）；只下 artifact、不下 natives——安卓拿得到的只有 glibc 版 `.so`，bionic 在 ELF 类别那一步就拒，下下来纯属占手机存储，缺它们由 `missing_natives` 那条说明兜着。前端 Minecraft 档换成可选版本 / 选实例 / 带进度的一键下载。
- **修了新建实例弹窗在横屏矮视口里点不到按钮**：`.modal` 的 `max-height: calc(100vh - 70px)` 把动作行顶出可视区（真机 dump 到 `创建实例` 落在 1113–1200，超出弹窗可见底边），第一次点击落到 backdrop 上直接把弹窗关了。`.modal-actions` 改成 sticky 贴底并加分隔线，`.modal` 追加 `100dvh` 覆盖——先写 `vh` 再写 `dvh`，Chromium 97 不认 `dvh` 时是整条丢弃而不是回退。
- **安卓线改按「MIT 壳 + 运行时组件包」推进，自研垫片暂停**（同一天稍后被推翻，见上面「一开 JIT 就死」那几条——窗口层继续自己做，本节其余结论仍有效）：结构定成——启动器界面继续走 Tauri/React 的 WebView，进游戏切全屏 SurfaceView + 进程内 JVM（JNI 挂 `libjvm`），Rust 只做编排（下载 / 安装 / 认证 / 属性下发），画面绝不走 WebView。进程内是硬约束：GLFW/SDL 垫片要通过 JNI 拿本进程的 `Surface`，`Command::spawn` 出来的子进程拿不到。运行层基线取**维护中的** `AngelAuraMC/Amethyst-Android@b0c24f8b7646aeda6dba23bdbb1c71d778ef904f`（LGPL-3.0，默认分支 `v3_openjdk`，未归档，最近推送 2026-12-30）；原始 `PojavLauncherTeam/PojavLauncher` 已 `archived=true`、最后推送停在 2025-09-23，**不作基线**。Amethyst 已经把这条路走通给我们看了：`jre_lwjgl3glfw/` 是独立 Gradle 模块，打过补丁的 `lwjgl-glfw.jar` 与 `angle-release.aar` / `kopper-zink-release.aar` 都以可替换组件分发——LGPL 的边界就按「独立组件、动态取用、可替换」执行，不链进 `libaurora_launcher_lib.so`。
- **许可分层量清楚了**：FCL 的 `FCL/src/main/jni/androidnsbypass/` 带的是 **MIT（alexytomi, 2026）+ BSD-2-Clause（Billy Laws, 2021）**，linker-namespace 绕过与 ELF soname patcher 这块在自研 MIT 线上按署名吸收即可；而窗口层那批——`FCL/src/main/java/org/lwjgl/glfw/CallbackBridge.java`（22,652 B）、`FCL/libs/SDL-release.aar` / `NG-GL4ES-release.aar` / `kopper-zink-release.aar`、`FCL/src/main/jni/native_hooks/sdl_hook.c`——出自 GPL-3.0 的 FCL，只能进独立的衍生分支 `aurora-launcher-android-gpl3`（同一份代码基整仓改按 GPL-3.0 发布，钉住上游锚点 `SevenZeroMeowTeam/FoldCraftLauncher@abc34f20bee747b02a29a301f642217a74418698`，清单见该分支的 `THIRD-PARTY-NOTICES.md`）。衍生分支此刻**只有许可与清单结构，没有搬进一行上游 GPL 代码**——它是派生工作的落点，不是完成度声明。 / `e_machine=62`（x86-64），真机 `dlopen` 报 `is 64-bit instead of 32-bit`；`DT_NEEDED` 是 `libc.so.6`/`libdl.so.2`/`libpthread.so.0`，bionic 上三个都没有；MC 26.4.1 的 natives classifier 里 android 条目为 0；测试机只有 PowerVR Rogue GE8320 / OpenGL ES 3.2，没有桌面 GL 3.3；六个档位的 `sdl_ready` 全为 false（MC 26.4 用 `lwjgl-sdl` 顶掉 `lwjgl-glfw`，Termux main 两个都没有，上游 Java 重写的 `org.lwjgl.glfw` 是 GPL 不能吸收）。**arm64 包这轮第一次真正跑上了 64 位真机**：25102RKBEC / Android 17 / `abilist32` 为空，`adb install -r -t` 成功——但要点掉 HyperOS `AdbInstallActivity` 那个倒计时的「USB安装提示」才过得去，否则原样回 `INSTALL_FAILED_USER_RESTRICTED: Install canceled by user`（改动前原值 `adb_install=null` 已备份）。装完先按 `md5sum` 核对设备上的 `base.apk` 与本地出货包逐字节相同（`93e524ca678c7ba73732ca6c62637b0b`），再点「渲染自测」，报告原样：`EGL 1.5 · OpenGL ES 3.2 V@0842.44.1 (GIT@c68cddd35e, I5623c5269d, 1785403797) (Date:07/30/26) · Adreno (TM) 840 · 输出 2608x1200 · 扩展 128 个 · 已上屏 3/3 帧`——Rust 侧自持 EGL 那条路在 arm64 上也通了，不再只有 32 位 PowerVR 一份证据。

# Aurora Launcher v0.7.5.6

- **安卓图标接上自己的品牌图**——`src-tauri/gen/android` 里那套 mipmap 一直是 Android Studio 模板留下的绿色机器人，清单又只引用 `@mipmap/ic_launcher`、工程里没有 `mipmap-anydpi-v26`，API 26+ 只能拿位图硬套系统遮罩。现在五档密度按标准尺寸重画（`mdpi48 / hdpi72 / xhdpi96 / xxhdpi144 / xxxhdpi192`，前景层 `108/162/216/324/432`），自适应图标拆两层：矢量底板沿用桌面版同一组渐变端点（`#090E1A → #141E34` + 右上角辉光），前景层只画星芒与极光带并带 alpha，按 1.15 缩进 `66/108` 安全区；补 `android:roundIcon`，删掉无人引用的 `drawable-v24/ic_launcher_foreground.xml`。顺手修掉一个老 bug：`hdpi` 之前实际只有 49px。
- **`generate-icons.mjs` 的 renderer 拆成 `plate` / 透明前景两层**，默认路径的算术保持逐位一致，所以 `src-tauri/icons/` 的全部桌面产物改前改后 `sha256sum` 完全相同（`DESKTOP-ICONS-BYTE-IDENTICAL`）。
- **包内对照**（0.7.5.5 armv7 包 vs 0.7.5.6 armv7 包，逐 zip 条目比 sha256）：935 → 937 个条目，`lib/` 下所有 `.so` 逐字节相同——后端确实没动；差异集中在 `res/`、`AndroidManifest.xml`（多了 `roundIcon`）以及随之重新生成的 `classes.dex`（7,822,036 → 7,822,020 字节）和签名块。APK 内部 `versionName` 仍是 `0.7.5`、`versionCode` 仍是 `7005`（Tauri 只接受三段 semver），系统「应用信息」里分辨不出这一版，只能靠 SHA256 或图标。
- **「安卓进不了游戏」这次是量出来的，不再是我推的**（Redmi 9A / armeabi-v7a / 自带 Java 21）：Mojang 的 `liblwjgl.so`（`linux/x64/org/lwjgl/liblwjgl.so`，539,424 字节）读 ELF 头是 **ELF64 / `e_machine=62`（x86-64）**，真机 `dlopen` 原样报 `dlopen failed: "...liblwjgl.so" is 64-bit instead of 32-bit`——链接器在 ELF 类别这一步就拒了，还没轮到符号；同一只探针 `dlopen` `/system/lib/libEGL.so` 与 `libc.so` 都是 `DLOPEN-OK`，所以不是探针坏了。第二道墙：它的 `DT_NEEDED` 是 `libc.so.6`、`libdl.so.2`、`libpthread.so.0`，这三个 soname 在 bionic 上一个都不存在。版本元数据也没有别的路：MC 26.4.1 的 natives classifier 只有 `linux 11 / macos 12 / windows 11`，android 条目为 0；`java-runtime-epsilon` 要求 Java 25；测试机驱动只有 PowerVR Rogue GE8320 / OpenGL ES 3.2。结论是引擎级的原生库与 GL 转译缺口，真要玩整合包仍然走 `.mrpack` 交给 FCL / Zalith / Amethyst。
- **tag 推上去后桌面包由 CI 一并重出**：`v0.7.5.6` 的 GitHub release 有 10 个桌面包 + 3 个 APK，桌面包与 v0.7.5.5 是同一份源码的第二次构建，哈希必然不同。本地把 `SHA256SUMS.txt` 补成覆盖全部 13 个二进制（流水线自己那张只含桌面），45 镜像与 `index.html` 同步到 0.7.5.6。

# Aurora Launcher v0.7.5.5

- **安卓进程内启动机器**——实例卡片新增「进程内启动」：复用运行层自检起过的那个 JVM（一个进程只能有一个，所以 `-cp` 这条路已经用不了），在已经 `eglMakeCurrent` 的 Surface 线程上依次走 ①附加线程 → ②`System.setProperty`（`org.lwjgl.librarypath` / `java.library.path` / `org.lwjgl.util.Debug`）→ ③`URLClassLoader`（真 jar，逐个 `File.toURI().toURL()`，不拼 `file://` 字符串）→ ④`Class.forName(mainClass, false, loader)` 并用 `getClassLoader` 比对确认类确实来自我们的 jar → ⑤`getMethod("main", String[].class)` → ⑥`invoke`。每个阶段单独记账，失败也保留已经走过的路；异常顺着 cause 链剥最多 4 层（`InvocationTargetException.toString()` 只有类名，真错在 cause 上），再取最深那一环的前 5 帧。
- **启动计划先算缺口再动手**——新增 `launch::plan_android`：只读实例的版本 JSON，给出真 classpath（客户端 jar 优先、`:` 分隔）、mainClass、要求的 Java 大版本、natives 解压任务，以及「缺 67 个库」「资源索引没下载」「版本 JSON 没给任何库留 android 原生包」这类结论，不联网也不 exec（APK 里不允许）。规则判定也不再硬编码 Windows：`os.name` 与 `arch` 按宿主平台算（安卓按 `linux` + 指针宽度），桌面行为与既有用例不变。
- **真机跑进了 Minecraft 自己的代码**（Redmi 9A / armeabi-v7a / 自带 Java 21，2026-12-30）：①—⑤ 全绿，⑥ 真实调用进了 Fabric Loader —— `java.lang.reflect.InvocationTargetException ← java.lang.RuntimeException: No game providers present on the class path!`，堆栈 `Knot.createGameProvider(Knot.java:208) · Knot.init(Knot.java:128) · Knot.launch(Knot.java:66) · KnotClient.main(KnotClient.java:23)`。这条错来自那个实例本身没装完整（盘上只有 8 个 jar、还缺 67 个，原版客户端与资源索引 36 都没下），不是反射链的问题——分阶段结论会同时写进该实例的日志面板和 logcat（前缀 `[aurora-boot]`；正式版 APK 不可 debuggable，`run-as` 用不了，日志面板又要翻页）。
- **仍然进不了游戏，原因写明白**：Mojang 的 LWJGL 只发 glibc 的 `natives-linux` `.so`，bionic 加载不了；这台机器也没有桌面 GL 3.3；MC 26.4.1 还要求 Java 25 而自带运行层是 21。所以现在真要玩整合包，仍然是「.mrpack → 手机上的 FCL / Zalith / Amethyst」；本版不假装能进游戏，只把「走到哪一步、还差什么」如实写进日志，并把 ANDROID RUNTIME 的说明改成这个结论。
- **两个只在交叉编译期暴露的坑**：`JObject` 出现在返回类型里必须写显式生命周期（Windows 上的 `cargo check` 根本不编译 `cfg(target_os="android")`，只有 armv7 构建能抓到）；`URLClassLoader.newInstance` 是协变返回，描述符得写 `([Ljava/net/URL;)Ljava/net/URLClassLoader;`，写成 `ClassLoader` 就是一条 `NoSuchMethodError`，和「这台 ROM 阉了这个 API」完全同形。第三道保险 `check-jni-signatures.sh` 现在按真机的 `android.jar`（API 30）核对 27 条描述符并要求源码确实在用，出包前必过。

# Aurora Launcher v0.7.5.4

- **后端整体过 Android 交叉编译**——`src-tauri` 的 crate-type 扩到 `["staticlib","cdylib","rlib"]`，`mobile_entry_point` 归位到 `run()`，26 700 行 / 111 个命令端点里只有三处真正挡住了 `aarch64-linux-android`：`rfd` 没有安卓后端（挪到 `cfg(not(target_os = "android"))`，8 个调用点统一走新增的 `picker.rs`，安卓侧返回空）、`update.rs` 里一个让尾部不可达的 `return`（拆成两个 cfg 分支）。桌面端行为不变，`cargo test` 182 项全绿。本版附带 `Aurora-Launcher-0.7.5.4-arm64-release.apk`：arm64 正式版签名，**已完成构建与包内校验，还没有真机跑过**，手机上遇到崩溃或功能缺口请回帖，别当成可用版本分发。
- **模组兼容性转换器（实例管理 → 手机兼容）**——把「这个模组能不能在手机加载器里跑」变成一次扫描一个结论：`analyze_jar` 只吃字节，按 ELF / PE / Mach-O 头判定 jar 内 `.so`/`.dll`/`.dylib` 的真实架构（不是看文件名），命中 AWT/Swing 类引用与键盘鼠标等桌面输入 API 单独计数，再顺着 `refmap` 看 Mixin 目标落在哪些客户端类，配合 `fabric.mod.json`/`mods.toml` 里声明的 MC 版本给出 `ready / rewritable / risky` 与人类可读的原因清单。
- **一键转换就地落盘**——可改写的包剔除桌面专用原生库、去掉签名块（`META-INF/*.SF|*.RSA|*.EC`，剔除后原签名必然校验失败）并写入 `aurora/compat.json` 记录改了什么；先写 `.jar.aurora-part` 再 rename，原包备份到 `mods/.aurora-compat/<name>.jar.bak`，重复执行幂等，转换失败只记该文件的错误、不动其它模组。建议清单按实例加载器与 MC 版本推导，并会给出补性能/兼容模组（含触屏虚拟按键用的 TouchController）。
- **虚拟按键的边界说清楚**——触屏注入必须发生在渲染 Surface 所属的那一层，Aurora 的 WebView 画不出能操作游戏的悬浮按键，所以手机端路线是「Aurora 负责实例与模组转换 + 把可运行的 `.mrpack` 交给外部运行层」，游戏内按键走 TouchController 模组；这一版先把转换器和适配过的触屏布局（≤1079px 单列、40px 触控目标、实例管理全屏化）落地。

# Aurora Launcher v0.7.5.3

- **AI 伙伴「小七」改为指令块行动空间**——对话不再靠关键词猜意图。模型在回复末尾输出一个标了 `command` 的代码块（`{"name": "...", "params": {...}}`），只有这个代码块会真的执行，所以小七可以在正文里谈论「我先去砍树」而不凭空动起来。18 条指令各自带参数类型与取值范围校验（跟随 / 待命 / 过来 / 看 / 探索 / 采集 / 拾取 / 合成 / 熔炼 / 放置 / 走过去 / 箱子存入 / 取出 / 查看 / 给东西 / 丢掉 / 战斗 / 说话）；代码块解析失败或参数不合法时，把完整错误句当成 system 轮次回灌给模型重想，最多三次，三次都不成就只说话、不乱执行。
- **补上「到底做成没有」这条回路**——小七把执行结果压进队列，客户端每 3 秒回灌一批（上限 8 条，超了丢最旧的）到启动器新增的 `/result` 端点，落成对话里的「（自动播报）」系统消息；提示词同时要求播报到达之前不把成功挂在嘴边。以前它会一直以为自己「我这就去」，现在知道自己砍到几个木头、箱子里到底有没有东西。
- **每轮都带现场上下文**——对话保留 30 轮，超出时按确定性规则折叠成摘要（不是按长度硬截断，同样输入得到同样结果）；小七自身现状（当前模式 + 随身 27 格物品栏）随每次提问一起上传，玩家位置 / 血量 / 受伤 / 死亡 / 维度切换继续按事件上报，模型看到的是现场而不是猜测。
- **配套模组升级到 1.0.3（三端）**——Fabric 1.21.1 / Fabric 1.21.4 / Forge 1.20.1 都新增真正能跑起来的动作：走过去（含卡住检测与到达判定）、箱子存入 / 取出 / 查看、放置、熔炼、指定战斗目标；`handleAction` 增加 `params` 透传，Forge 侧 `ActionMessage` 追加 `paramsJson` 字段并对旧包做兼容解码。Fabric 1.21.4 的「合成」仍是有意的提示桩——1.21.4 重做了配方 API，硬搬过去编译不过，宁可诚实报错也不假装做完了。
- **修升级后同一个模组装两份**——包文件名从 1.0.2 换成 1.0.3 后覆盖写不到一起，`mods/` 里留两份同名 mod id 会让 Fabric/Forge 直接拒绝启动。现在「安装 AI 伙伴」会先移除同前缀且后缀确实是个版本号的旧 jar，其它模组、`aurora-companion-forge-…` 这种同门异名包、`.disabled` 文件一概不碰，安装完成的提示里会写明移除了哪些旧包。
- **旧包用户不会被新协议绊倒**——启动器仍按实例加载器与 MC 版本选包；还没升级的 1.0.2 模组会忽略它不认识的 action 与 `params`，新指令在旧包上不执行也不报错，重新点一次「安装 AI 伙伴」即可拿到 1.0.3。

# Aurora Launcher v0.7.5.2

- **内置 Java 运行时**——按 Mojang 官方 `javaRuntime` 清单（原版启动器同一条 `all.json` → 每平台 `manifest.json` → 逐文件 SHA-1）下载并缓存官方精简 runtime 到 `<数据目录>/runtime/<平台>/<组件>-<版本>/`，机器上没装 Java、或装的版本不匹配也能启动；1.21.1 取 `java-runtime-delta`（Java 21，401 个文件 / 86 MiB，跳过只有 javac 才需要的 `lib/ct.sym`），不引入任何第三方 JDK。设置 → 启动与性能 三档策略：**自动**（系统 Java 不满足要求时才下载，默认）/ **内置优先**（始终用自带 runtime）/ **关闭**（只用系统 Java）；实例里手动指定过 Java 时不抢方向盘，内置下载或自检失败就退回原来的「请安装 Java 17/21」提示，不会把启动卡死。缓存目录不在「清除游戏缓存」的清理目标里，下载一次长期复用；设置页列出版本、文件数、占用与 `java -version` 自检结果，可按组件单个删除。Linux 下按清单的 `executable` 补可执行位，macOS / windows-arm64 同样在平台表内。实测：完整下载 86 MiB → 逐文件校验 → `openjdk 21.0.13.1 LTS` 可运行 → 二次调用直接走缓存不再联网。
- **修并行下载临时文件撞名**——`.aurora.part` 之前用 `with_extension` 生成，`bin/java.exe` 与 `bin/java.dll` 这种同主名文件会写进同一个临时文件：先完成的一方 rename 走，另一方报 `os error 2`，更糟的是两路字节流交织会让 DLL 落盘损坏（`Unable to load native library`）。临时名改为保留原后缀（`java.exe.aurora.part`）。

# Aurora Launcher v0.7.5.1

- **存档自动备份**——每个实例的存档快照写入 `<实例>/world-backups/<世界>/<时间>.zip`（放在 `saves/` 之外，游戏和世界列表都看不到，也不会被误当成存档）。启动 Java 进程之前先跑一遍保护：修坏档、再为每个世界补一份快照；按「文件数 + 总大小 + 最新修改时间」算指纹，没变化就不重复压缩。默认每个世界保留 8 份、快照总量超过 4 GB 时从最旧的开始清理，单个世界大于设定阈值（默认 1024 MB）跳过自动快照，这些都能在 设置 → 启动与性能 里改。
- **崩档自动回退**——游戏退出后只按硬证据判断损坏：`level.dat` 和 `level.dat_old` 都解析不出来，且它们的修改时间晚于本次启动。能读到 `level.dat_old` 就原地回填（一点进度都不丢）；读不出来才回退到该世界本次启动之前最近一份「解压后 level.dat 确实能打开」的快照。被替换下来的目录改名移进 `world-backups/_corrupt/` 保留，不删除，随时能手动取回。日志里出现读档失败标记但存档仍打得开时只提示、不自动覆盖，避免把刚打进去的进度回滚掉；同一世界 3 小时内只自动回退一次，防止反复回滚。
- **存档面板新增「回退点」**——实例管理 → 存档 每行提供「存回退点 / 回退点 N / 修复 / 导出 / 打开 / 删除」，展开可看每份快照的时间、来源（启动前 / 手动）、文件数与体积，支持逐份回退或删除；备份清单与校验在 Rust 侧完成，实例运行中一律拦截并提示先退出游戏。启动日志与界面通知会写明「修了哪个世界、回到哪一份、损坏副本留在哪里」。

# Aurora Launcher v0.7.5

- **中文名库改为签名校验**——MC百科中文名库（`moddb.json.gz`）现在随库发布 ECDSA P-256 签名，启动器内置公钥逐个候选源取 `<url>.sig` 验签：签名不符的源直接跳过（内容被改过就不采信），验签通过的源优先于无签名的快照源；jsDelivr / GitHub 快照没有签名时仍作为兜底，不会因此失去精准匹配。发布侧（mc.qlm.org.cn、aurora.qlm.org.cn）已同步提供签名文件。
- **中文名库源全部 HTTPS**——删除明文 HTTP 回退源（中间人改一份库就能把用户导向同名恶意模组），并对下载载荷与解压结果加大小上限，防 gzip 炸弹灌进内存。
- **服务端配套加固**——分发站与中文名库统一安全响应头、按 IP 限流并联动 fail2ban 封禁；CurseForge 反代接入限流，避免公开刷爆 API 配额。均为服务端变更，旧版启动器照常可用。

# Aurora Launcher v0.7.4.9

- **模组升级回退**——每次升级在 `mods/backup/mod-upgrade-<时间>/` 写入 `mod-upgrade-manifest.json`（记录旧文件、替换后的新文件、自动补齐的前置与回退状态）；「实例管理 → 模组」新增「升级备份（可回退）」面板，支持单条回退、勾选回退与「全部回退」，恢复旧版本文件并移除对应新版本文件，保留 `.disabled` 状态；兼容此前无清单的旧备份（按 jar 内 modId / 文件名前缀自动配对当前文件）。实例运行中会拦截回退。
- **启动崩溃自动回退并重启**——记录每个实例最近一次成功启动时间（同时监听游戏输出与 `logs/latest.log`，出现主菜单 / 音效引擎 / 进入世界标记，或进程存活超过观察期）；若启动阶段异常退出，或日志出现 Mixin / ModLoading / 注册失败等致命错误（包括进程停在 Forge“Error loading mods”错误界面），启动器自动结束异常进程、回退最近一次成功启动之后尚未回退的模组升级备份，在控制台与通知中显示回退结果，并自动重新启动游戏一次；若重启后仍崩溃则停止自动重试并提示手动处理。
- **修复启动日志读取中断**——子进程输出改为按字节读取 + UTF-8 有损解码，不再因日志中的系统编码字符提前结束读取导致日志面板停更；退出回调前会等待输出线程读完最后一批日志，避免崩溃检测遗漏末尾的 FATAL 行。

# Aurora Launcher v0.7.4.8

- **模组更新自动检查**——打开「实例管理」或「模组」页时自动向 Modrinth / CurseForge 双源检查已安装模组的更新（10 分钟缓存、并发去重），「模组」页签显示「更新 N」徽标，面板内显示「正在自动检查更新… / 发现 N 个可更新 / 已是最新」；自动检查失败只在面板内提示，不弹全局通知；工具栏「检查更新」按钮可强制刷新。检查为只读操作，实例运行中也可用。
- **选择性更新**——更新列表逐项带复选框（默认全选可下载项，支持全选 / 全不选 / 行内单独升级），「更新所选 (k)」只升级勾选的模组；升级前旧文件备份到 `mods/backup/`，下载校验后原子替换并保留 `.disabled` 状态，完成后该条从列表与页签徽标中移除。

# Aurora Launcher v0.7.4.7

- **AI 伙伴「小七」改为服务端独立实体**——三端模组（Forge 1.20.1 / Fabric 1.21.1 / Fabric 1.21.4，1.0.2）移除旧的客户端 `CompanionBot`，不再模拟玩家按键、挖掘、攻击或操作背包；小七由服务端生成并由自身状态机完成跟随 / 待命 / 探索 / 收集 / 拾取 / 战斗，自带 27 格随身物品栏，靠近玩家 3.2 格自动交付战利品，下线/换维度时迁移与交还，`come` 指令直接传送到玩家身边。多人服务器未安装本模组时回退为只跟随 / 待命 / 探索的本地幽灵。
- **指令解析扩展**——`#ai` 动作新增「探索」（逛逛 / 转转 / 四处看看）与「拾取」（捡东西 / 捡掉落 / 收集物品），`come` 支持「回来 / 回我 / 回到我 / 回身边」，`collect` 补充矿石（`ore`）目标并调整石头 / 矿石的优先匹配；Forge 与 Fabric 1.21.1 支持服务端随身 2×2 合成（Fabric 1.21.4 暂以提示替代）。
- **配套模组升级 1.0.2**——三端模组重新构建为 1.0.2，「安装 AI 伙伴」包表指向 v0.7.4.7 的 1.0.2 新包并更新 SHA-256；Forge 1.20.1 新包已部署到活跃实例，实机验证跟随、`come` 传送与收集指令。

# Aurora Launcher v0.7.4.6

- **修复 AI 伙伴模组导致游戏启动崩溃**——银铃网格数据 `silver_bell_mesh.json` 原先放在 `geo/` 目录，GeckoLib 会把 `geo/` 下所有 JSON 当作骨骼模型解析而抛 `GeckoLibException`，游戏停在加载界面。现已把网格数据移到 `mesh/` 目录，Forge 1.20.1 / Fabric 1.21.1 / Fabric 1.21.4 三套模组重建为 1.0.1（已实测 Forge 1.20.1 启动到主菜单无异常），「安装 AI 伙伴」的包表同步指向 v0.7.4.6 的 1.0.1 新包与新 SHA-256。
- **新增实例「模组升级」按钮**——每个实例的「实例管理 → 模组」页新增「升级模组」：按 Modrinth（SHA-512 精确匹配）与 CurseForge（文件指纹）双源检查已安装模组的更新，行内显示「可升级 → 新版本」徽标与「升级」按钮，也可一键「全部升级」。升级前会把旧文件备份到 `mods/backup/mod-upgrade-<时间>/`，下载经大小与哈希校验后原子替换，保留模组的禁用（`.disabled`）状态；Modrinth 来源会自动补齐缺失的必需前置（已装的按哈希与文件名双重判断），CurseForge 无官方直链的文件标为「需手动下载」；排序新增「有更新优先」。
- **修复 CurseForge 文件列表接口的自建代理路径**——原路径少拼 `/v1/mods`，未配置 API Key 时拉取文件列表会失败；现已修正为 `/v1/mods/{id}/files`，免 Key 也能正常读取。

# Aurora Launcher v0.7.4.5

- **AI 伙伴「小七」形象升级**——跟随实体换成银铃（GLM 狐娘）GeckoLib 3D 骨骼模型与双贴图网格层，带待机 / 走路 / 跑步 / 挖矿 / 敲打 / 浇水 / 攻击动画；Forge 1.20.1、Fabric 1.21.1、Fabric 1.21.4 三个模组版本同步，并已内嵌 GeckoLib 无需另装。
- **AI 伙伴真实自动执行**——`#ai` 指令现在能指挥小七在游戏里收集材料（砍树 / 挖矿 / 挖石头 / 捡掉落）、打怪（寻敌、近身按攻击冷却挥砍）、合成（2×2 配方，Fabric 1.21.4 走配方书 `RecipeDisplayId`），也可开启自主游玩模式：自动打怪、砍树挖石、用木板合成木棍与工作台。所有动作都通过玩家自己的客户端输入与数据包执行，不改服务端规则。
- **新增智谱 GLM 接入**——AI 设置页新增「智谱 GLM · 狐娘」与「DeepSeek」预设按钮，支持 `https://open.bigmodel.cn/api/paas/v4`（默认模型 `glm-5.4`，未填模型时自动回退）及其他 OpenAI 兼容接口；`/chat` 响应新增 `action / target / count` 动作协议供模组执行。
- **修复 AI 伙伴模组安装目录**——安装按钮此前写入 `<实例>/game/mods`，而启动器实际游戏目录是实例根目录，导致 Forge / Fabric 不加载该模组；现写入 `<实例>/mods`，并按实例加载器与版本自动匹配模组包（Fabric 1.21.4 使用专用包，不再误装 1.21.1 版本）。
- **分发站与文档同步**——README 与分发站首页更新 AI 伙伴、智谱 GLM 与服务商说明；三个模组包随本 Release 一并发布，安装按钮直接下载新版。

# Aurora Launcher v0.7.4.4

- **在线更新适配 Linux 及其他变体**——检查更新时按「平台 + 架构 + 发行变体」筛选 Release 资产，不再只认 Windows exe：Windows 仍列出 setup / portable，Linux 列出 AppImage / deb / rpm，macOS 的 dmg 仅下载并提示手动安装；arm64 等跨架构资产不会误投给 x64 客户端。
- **Linux 一键更新**——AppImage 复用便携版自替换流程（`$APPIMAGE` 定位真实文件，替换后自动重启）；deb / rpm 经 pkexec 弹出系统授权后由 apt/dpkg 或 dnf/rpm 安装并自动拉起新版；旧文件自动清理，实例、账户与设置数据保留。
- **新增 Linux x64 预览构建**——CI 为 standard / cn-restricted 双变体构建 AppImage、deb、rpm 并随 Release 发布，分发站与 `SHA256SUMS.txt` 同步收录。Linux 版为早期预览：界面与在线更新可用，游戏启动与加载器安装链路仍以 Windows 为主。
- **deb / rpm 同版本也能升级**——发布用小版本（`0.7.4.4` 的第四段）进不了包版本（Tauri 要求 semver，包版本停在大版本 `0.7.4`），apt / dnf 会判定「已是最新版本」而跳过安装；更新流程改为直接强制安装下载好的包文件（`dpkg -i` / `rpm -Uvh --replacepkgs`），依赖不满足时再交给包管理器补齐。AppImage 便携自替换仅在 AppImage 运行形态下开放，deb / rpm 安装的程序由包管理器管理，会提示改用对应安装包更新。

# Aurora Launcher v0.7.4.3

- **在线更新下载加速**——下载正式安装包时不再只走 GitHub：先探测自建分发站镜像（aurora.qlm.org.cn/download，与 Release 同名资产），5 秒内可达即优先使用，国内网络通常快数倍；镜像失败或尚未同步时自动回退 GitHub Releases，两源共享断点续传进度，SHA256 校验不变。

# Aurora Launcher v0.7.4.2

- **修复：清除游戏缓存不再删除 libraries**——上一版对原版实例仍会清理 `game/libraries`，其中既有 Minecraft 原版库，也可能混有 Forge / OptiFine 安装器生成的文件。现在「清除游戏缓存」只删除共享目录与各实例的 `assets`（声音、语言等可重新下载的资源），`libraries` 一律保留，避免误删后需要重新下载或无法恢复。

# Aurora Launcher v0.7.4.1

- **新增：便携版在线更新一键完成**——下载并校验 SHA256 通过后，启动器复制新版到程序目录、由自身拉起替换助手：备份旧程序为 `*.old` 后新版顶替原位并自动重启，旧版本文件在下次启动时自动清除；实例、账户、设置完整保留，与安装版一样不再需要手动替换文件。
- **安全边界**：便携版更新同样严格校验——只接受更新目录内、文件名带 `portable` 的 exe；程序目录不可写（如安装版装在 Program Files）时直接提示改用安装版更新包，不会动旧程序。

# Aurora Launcher v0.7.4

- **模组 / 资源下载加速与弱网修复**——下载改用资源专用客户端：不再受 45 秒总超时限制（慢速国际链路下光影包、大模组会被中途掐断），改为连接 15 秒 + 30 秒无数据判超时；流式写盘边下边校验，断流后按 Range 断点续传，不再整块读入内存。
- **Modrinth 双源测速**——下载前并发探测官方 CDN 与自建镜像的首字节耗时，自动使用更快的源（结果缓存 10 分钟，同一网络下只探测一次）；国内网络不再先卡在慢源上重试三轮才切镜像。
- **重复下载跳过**——目标文件已存在且大小、哈希一致时直接复用，多实例安装同一模组秒完成。
- 版本号第三段顺延（0.7.3 → 0.7.4），安装包命名随之为 v0.7.4。

# Aurora Launcher v0.7.3.9

- **修复：清除游戏缓存导致 Forge 实例启动失败**——上一版「清除游戏缓存」会删掉实例的 `game/libraries` 与共享目录的 `libraries`，把 Forge 安装器生成的 patched jar（`client-*-srg.jar`、`forge-*-client.jar` 等）一并删除，这些文件无法通过版本 JSON 重新下载，启动时 Mojang 定位器报 `Invalid paths argument, contained no existing paths`。现在共享目录只清理 `assets`，加载器实例的 `libraries` 完整保留；纯原版实例的 `libraries` 仍会清理。
- **新增：启动前自检**——启动 Forge 实例时先检查安装文件目录，缺失时直接提示「Forge 安装文件缺失，请在 实例管理 → 设置 → 加载器版本 中重新安装 Forge」，不再抛 Java 异常；之前已被清坏的实例在实例管理里点一次「重新安装」即可恢复。

# Aurora Launcher v0.7.3.8

- **新增：实例管理随时更新 / 降级模组加载器**——实例管理 → 设置里的「加载器版本」改为版本下拉列表（Fabric、Legacy Fabric、NeoForge、OptiFine 来自各自官方元数据，Forge 取 Maven 全部适配版本），当前版本与最新版本直接标注；按钮随所选版本自动显示「更新到 x / 降级到 x / 重新安装」。安装完成即切换启动版本，旧版本文件保留可随时切回；版本列表拉取失败时回退为手动输入。LiteLoader / Cleanroom 固定安装官方最新构建；实例运行中会拦截操作，避免安装器写坏版本文件。

# Aurora Launcher v0.7.3.7

- **新增：设置 → 清除游戏缓存**——一键删除共享目录与所有实例下的 `assets`、`libraries`（可按需重新下载的官方文件），完成后显示清理目录数与释放空间；存档、模组、资源包、配置、日志不受影响。共享目录与实例目录重叠时自动去重，被占用的文件会单独列出。
- **修复：检查更新报 GitHub HTTP 401**——本地配置的 `AURORA_GITHUB_TOKEN` 过期/被吊销时，Release 查询、SHA256SUMS 拉取与安装包下载都会 401。现在带令牌请求返回 401 会自动改用匿名请求重试，更新流程不再被失效令牌卡死。
- **新增：源码 Wiki 上线**——RepoWiki 生成的 93 页实现文档（架构、启动管线、账户认证、加载器安装、更新机制、分发服务等，含 Mermaid 架构图）已随仓库同步到 `docs/wiki/`，并发布到 https://aurora.qlm.org.cn/wiki/ ，分发站导航与文档区新增 Wiki 入口。

# Aurora Launcher v0.7.3.6

- **LittleSkin 授权登录白名单已通过**：官方已批准外置 Yggdrasil 设备代码流白名单（OAuth 客户端 ID 800），当前为**测试阶段**，开发完成后申请正式。设置页说明与 `invalid_client` 错误提示同步更新：不再引导用户发工单申请，改为提示确认回调地址并反馈问题；同时移除过时的「复制白名单申请」按钮。

# Aurora Launcher v0.7.3.5

- **新增：安装版在线更新一键完成**——下载并校验 SHA256 通过后自动静默运行安装器：就地覆盖旧版本（原安装位置、快捷方式沿用），实例、账户、设置等**数据完整保留**，装完自动重启启动器，不再需要手动打开更新目录执行安装包。便携版仍保留下载后打开目录手动替换（单文件、不写注册表，不能走安装器）。
- **安全边界**：安装包路径严格校验——只接受更新目录内、文件名带 `setup` 的 exe，其余文件（含便携版）一律拒绝自动执行。

# Aurora Launcher v0.7.3.4

- **修复：CurseForge 搜不到「精妙背包核心」等中文名模组**——CurseForge 官方检索对中文几乎无结果（`searchFilter` 传中文返回空列表），对英文名的排序也很差（实测「Sophisticated Core」前 5 条不含本体）。本版给 CurseForge 搜索补上与 Modrinth 对称的 **中文精准反查**：中文名库/解析服务 → 英文名 → 按 CF 项目 **slug 等值查询**（含首字母缩写回退，JEI 这类缩写 slug 也能命中；仍未命中再用名称检索 + 宽松同名过滤兜底），精准命中置顶；常规中文搜索被相关性校验拒绝时直接用精准结果兜底，不再误报「搜不到」。反查请求并发执行，搜索耗时与单次 CF 请求相当。
- **词库补充**：「精妙背包核心」「精妙背包前置」等口语化别名映射到 Sophisticated Core（解析服务种子库，服务端已生效）。
- 分发站页面顺带修正 SEO 元数据里残留的旧分发域名（mcdles.us.ci → aurora.qlm.org.cn）。

# Aurora Launcher v0.7.3.3

- **联机共享节点换为自建**：内置默认节点从三个失效公共域名（public.easytier.cn/top/kkrainbow.top，已 NXDOMAIN）换为自建常驻节点：`tcp://qlm.bbroot.com:11010`、`tcp://mct.ddns.ge:11010`、`tcp://45.205.23.64:11010`（EasyTier 2.6.4，systemd 常驻、--no-tun 纯中继、防火墙已放行；两域名与 IP 同指一台中继，多节点冗余）；设置 → 联机共享节点可覆盖（逗号分隔多个）。

# Aurora Launcher v0.7.3.2（历史）
# Aurora Launcher v0.7.3.2（历史）

- **服务端角色重划**：mcdles.us.ci 停用分发站，转为 **API 代理**（海外直连上游，服务端注入 CF Key——本版起 CurseForge 搜索与文件列表**无需用户自配 Key 即可用**，有自定义 Key/代理的仍优先走自己的）；分发站全量迁移至 **aurora.qlm.org.cn**（45 服务器，mirror+CDN 同机）。
- CurseForge 候选链：自定义代理 > **自建免 Key 代理（新增）** > 官方（需 Key）；中文查询仍 MCIM（mcimirror.top）优先，MCIM 保留不动。
- 中文名库 MODDB 源新增 `aurora.qlm.org.cn` 镜像（与 mc.qlm.org.cn 同机同源，每日自动同步）。
- README 分发页链接更新为 aurora.qlm.org.cn。

# Aurora Launcher v0.7.3.1（历史）
# Aurora Launcher v0.7.3.1（历史）

- **前置依赖检查对齐 PCL CE**：安装 Modrinth 模组时先索引实例 mods 目录（含 `.jar.disabled`），**必需前置已存在（按 slug/名称与文件名匹配）直接标记「已存在（跳过）」**，不再重复下载——离线或网络受限时依赖检查照样通过（此前「精妙背包」的前置「精妙核心」明明已在实例里，却因重复下载被网络问题卡成失败）。
- **失败原因行内显示**：前置安装失败不再只报「失败」，每行直接显示具体错误（截断 60 字符），配合汇总提示快速定位。

# Aurora Launcher v0.7.3（历史）
# Aurora Launcher v0.7.3（历史）

- **修复：Modrinth 模组文件下载被墙时前置/大文件装不上**——真机复现：安装「精妙背包」时主文件成功、前置「精妙核心」连续失败（cdn.modrinth.com 对同一进程的连续下载被干扰）。现给自建镜像补 **CDN 反代**（`mc.qlm.org.cn/modrinth-cdn`，jar 不可变缓存 24h），文件下载候选改为「官方直链 → 自建反代」逐个尝试，SHA-512/SHA-1 校验通过才算成功——前置依赖自动安装从此不再受单点网络抖动影响。
- 本版为 0.7.2 系列顺延（四段小版本已到 .9 封顶），版本号升为三段 0.7.3。

# Aurora Launcher v0.7.2.9（历史）
# Aurora Launcher v0.7.2.9（历史）

- **新增：下载模组时自动补齐前置依赖**——安装 Modrinth 模组时，安装抽屉显示「前置依赖」列表（来自所选文件版本声明的必需依赖，含图标与简介，可逐个勾选），主文件安装成功后自动为每个前置挑选与实例版本/加载器匹配的最新文件一并安装，并逐个显示「安装中/已安装/失败」状态；某个前置失败不影响其余，汇总提示。
- **新增：自建 Modrinth API 反代镜像**（`mc.qlm.org.cn/modrinth`，部署于自有服务器，nginx 缓存 10 分钟）——覆盖 MCIM 缺失的端点（`/project/{id}/dependencies`、`/projects?ids=` 批量），大响应不截断。文件列表/英文搜索/热门浏览/精准反查全部接入：国内直连稳定（反查请求超时 8s→6s），官方接口仅作兜底。
- **提速：搜索与浏览缓存**——发现页同参数结果 60 秒缓存（切标签/翻回来秒开）；中文精准命中按（查询词, 类型）10 分钟缓存（换版本/加载器筛选、翻页不再重跑反查链）。

# Aurora Launcher v0.7.2.8

- **修复：慢速网络下在线更新必然超时**——更新下载复用全局 45s 超时客户端，弱网/国际链路（实测 GitHub 资产 ~50-90KB/s）下 7MiB 级安装包永远下不完，3 次重试又都从头开始。现改为**专用 600s 超时客户端 + HTTP Range 断点续传**：
  - 下载写入 `updates/*.part` 临时文件，进度实时上报，中断后从已收字节继续（最多 5 次）；
  - 服务器不支持 Range（返回 200）时自动丢弃重下；Range 越界（416）自动重置；
  - SHA-256 流式计算，校验通过才把 `.part` 改名为正式文件，半截文件不会冒充安装包。

# Aurora Launcher v0.7.2.7

- **中文名数据库扩展：模组 + 整合包，服务端每天自动同步 MC百科**——新增 `scripts/sync-mcmod-db.py`，抓取 MC百科模组全库（`modlist`，约 3.3 万条）与整合包列表（约 1500 条），条目带 `kind` 类型；服务器 `aurora-moddb-sync.timer` 每天 04:20 自动重建并原子替换 `https://mc.qlm.org.cn/moddb.json.gz`（启动器首选源，其余静态快照兜底）。
- **中文精准搜索按内容类型过滤**：发现页「整合包 / 数据包 / 资源包 / 光影包」标签页的精准命中只取对应类型；新增材质包/数据包/光影包中文名种子（互补光影、更好的树叶、地形生成、地牢与酒馆等），`/resolve` 支持 `kind` 参数并单独缓存。
- **修正 Modrinth 数据包类型校验**：Modrinth API 对数据包返回 `project_type: mod`（以 datapack loader 发布），此前精准命中会被类型校验丢弃；现按 datapack 语义放行。
- 数据库升级为 schema v2（`moddb-v2.json`）：客户端升级后自动重新下载，不会沿用只能搜模组的旧库。

# Aurora Launcher v0.7.2.6（历史）

- **修复：`背包` 搜不到「旅行者背包」「精妙背包」等主模组**——根因是自建中文名库来自 MC百科分类目录，而这两个模组在目录里只有英文标题（未收录中文名），且 MC百科搜索页每次返回的子集不稳定。现自建**中文名解析服务**（`mc.qlm.org.cn/resolve`）：
  - **种子库**：覆盖 MC百科目录未收录的知名模组（旅行者背包/精妙背包/机械动力/JEI 等约 180 条），子串匹配稳定命中；
  - **实时搜索合并**：种子库之外再用 MC百科搜索补长尾，结果按「以查询词结尾优先」排序；
  - **服务端缓存**：解析结果 JSON 24h 缓存（nginx + 本地双层），二次查询毫秒级。
  实测「背包」一次返回 8 个英文名（含 Traveler's Backpack、Sophisticated Backpacks），精准置顶展示。
- 启动器优先调用 `/resolve`（JSON 直出），失败自动回落搜索页解析与直连；解析服务不可用不影响常规搜索。
- **旧缓存自动失效**：本机中文名缓存键升级（30 天 TTL），从旧版本升级后不会沿用旧的错误英文名顺序（否则「背包」在缓存期内仍会漏掉旅行者/精妙背包）。

# Aurora Launcher v0.7.2.5（历史）

- **中文搜索提速 + 兜底服务化**：精准反查的多个英文名请求由串行改**并发**（4 个请求从 2-4s 降至约 1s），主搜索与精准链路**并行**执行（总耗时取较大值）；MC百科运行时兜底改走自有缓存代理 `mc.qlm.org.cn/search2/`（nginx 反代 + 24h 磁盘缓存 + 上游 WAF 会话自动续期），直连 search.mcmod.cn 仅作备用——国内命中稳定且二次查询毫秒级。
- 分发站版本引用同步至 0.7.2.5。

# Aurora Launcher v0.7.2.3

- **补齐 v0.7.2.2 缺失的核心改动 + 兜底触发条件修正**：v0.7.2.2 提交时漏掉了 `lib.rs` 的集成调用，「运行时 MC百科搜索兜底」实际未生效，本版补上。同时修正触发条件：中文名库里只有「包含/相似」这类弱匹配（如「背包」命中「背包编辑器」却漏掉主模组 旅行者背包/精妙背包）时即触发 MC百科搜索兜底，兜底命中的英文名优先反查——实测「背包」可正常搜到 旅行者背包 / 精妙背包；「旅人」这类精确/前缀命中不触发额外外呼。

# Aurora Launcher v0.7.2.2（历史）

- **修复：知名模组中文名搜不到**——「旅行背包」「精妙背包」这类主模组在自建中文名库里缺收录（MC百科分类目录页这些条目标题只有英文原名），导致精准匹配漏报。现新增**运行时兜底**：中文名库未命中时直连 MC百科公开搜索页解析「中文名 (英文名)」（解析结果本机缓存 30 天，命中过的查询不再外呼），再反查 Modrinth 置顶展示——实测「背包」可搜到 旅行者背包 / 精妙背包 等主模组。
- MC百科搜索失败静默降级，不影响常规搜索；Modrinth 镜像与精准匹配逻辑不变。

# Aurora Launcher v0.7.2.1（历史）

- **修复：精准命中被实例版本过滤挡掉**——中文精准匹配反查 Modrinth 时不再携带当前实例的版本/加载器过滤：1.20.1 实例现在也能搜到 1.21.x 的模组（如「旅人」→ Traveler's Titles），命中后自行切版本安装即可；常规搜索的版本过滤不受影响。
- **moddb 中文名库多源分发**：除分发站外新增 jsDelivr、GitHub Release 直链与自有网关 mc.qlm.org.cn（Let's Encrypt 正式证书，已上线）作为备用下载源，启动器按可用性自动择源下载（14 天缓存刷新）。
- 分发站页面版本引用同步至 0.7.2.1。

# Aurora Launcher v0.7.2（历史）

- **模组中文名精准匹配**：中文搜索「旅人」「旅行标题」等关键词，现在能直接命中 Traveler's Titles 这类以中文名收录的模组，精准结果置顶并带「精准」徽章。原理：MCIM 搜索只索引翻译后的简介文本，中文名命中不可靠；现自建「MC百科中文名 ↔ 平台项目」映射库（约 4700 条主流模组，构建管线 `scripts/build-mcmod-db.py`，发布于分发站），启动器自动下载缓存（14 天刷新），按「完全相等 > 前缀 > 包含 > 相似度」打分，再用英文名反查 Modrinth 官方接口。映射库下载失败只影响精准匹配，常规搜索不受影响。
- **修复精准命中被版本过滤挡掉**：精准反查 Modrinth 时不再携带当前实例的版本/加载器过滤（1.20.1 实例也能搜到 1.21.x 的 Traveler's Titles，命中后自行切版本安装）；常规搜索的版本过滤不受影响。
- 数据地址：`mcdles.us.ci/download/moddb.json.gz`（主）与 `mc.qlm.bbroot.com`（备用，待网关注册生效）；数据为事实性名称映射，版权归 MC百科，已在致谢中标注。

# Aurora Launcher v0.7.1.9（历史）

- **修复：中文搜索 CurseForge 来源仍会混入无关热门模组**——v0.7.1.8 的相关性校验只覆盖了 MCIM 镜像候选；实测发现官方 CurseForge 接口对中文关键词同样返回无关全量列表（`searchFilter=背包` 返回 JEI / GeckoLib / Mouse Tweaks 等，`totalCount=10000+`）。现把相关性校验扩展到**所有** CurseForge 候选（镜像 / 官方 / 自定义代理）：结果里没有任何条目命中查询词即整批拒收——「全部」来源下 Modrinth 的中文结果照常展示，仅 CurseForge 来源的中文搜索会得到明确提示（建议改用 Modrinth 来源或英文关键词），不再展示垃圾列表。
- 实测截图过程中发现并修复；中文搜索推荐用法不变：发现页直接输中文，Modrinth（MCIM 翻译索引）命中率最高。

# Aurora Launcher v0.7.1.8

- **修复：中文搜索 CurseForge 返回一堆无关热门模组**——MCIM 镜像的 `/curseforge/v1/mods/search` 服务端目前忽略 `searchFilter`（任意查询，中英文都复现，一律返回全量列表），这批无关结果按下载量排序后把真实命中完全淹没，看起来就是「中文搜索搜不到相关模组」。现对镜像响应做相关性校验：结果里没有任何条目命中查询词即判定镜像故障，自动回落官方接口（无 Key 时明确提示），不再展示无关列表；MCIM 修复后无需更新启动器即可自动恢复镜像加速（已在 mcim-rust-api issue #12 反馈上游）。Modrinth 的中文搜索镜像不受影响，继续照常工作。
- **CurseForge 中文结果补官方中文名**：中文查询命中的 CurseForge 模组批量调 MCIM 翻译接口，标题显示「中文名（英文名）」，与 Modrinth 中文搜索体验对齐。
- **新增在线更新**：设置 → 关于 → 「检查更新」，直接比对 GitHub Release 最新版本（四段小版本比较，`0.7.1.8 > 0.7.1.7`，界面版本号现在显示 tag 全量版本）；发现新版本时一键下载与本机发行变体一致的安装包（标准/锁区 × 便携/安装），SHA256 与 Release 校验一致才落盘到数据目录 `updates/` 并打开所在文件夹——**不会自动运行安装器**，是否安装由你确认。
- User-Agent 统一为 `AuroraLauncher/<版本号>`（此前各处硬编码 0.3/0.4/0.6 混用），并已按 MCIM 接入规范完成登记。

# Aurora Launcher v0.7.1.7

- **修复：歌单在线播放点了不出声**——网易云 / QQ 音乐的官方匿名音频签发接口 2026-11 起全线下线（网易云 `enhance/player/url` 与 `outer/url` 一律返回 404，QQ vkey 接口返回错误码），v0.7.1.6 引入的在线播放拿不到音频直链。现改由网易云增强 API（api.qlm.org.cn）签发 128k mp3 试听直链，并按「新接口多档音质 → 旧版接口 → 官方接口」逐级兜底；上游节点轮换导致的偶发空回包也能自动换路重试。
- **按名搜索同样兜底**：换源匹配（QQ 无版权曲换网易云同名曲）与旧收藏歌单（无平台 id）的歌名搜索，在官方搜索之外增加增强 API 兜底，搜索失败不再导致整条链路中断。
- 新增联网冒烟测试（`cargo test --lib music_stream_network -- --ignored`），发版前可一键校验签发→下载→音频字节全链路。
- 实测：启动器导入歌单后在线播放持续推进（进度条走动、LRCLIB 歌词命中）；网页版 Sound Deck 同步修复（经本站同源代理签发 + 回源）。

# Aurora Launcher v0.7.1.6（历史）

- **歌单「缺歌」直接在线播放**：其他平台歌单（网易云音乐 / QQ 音乐）导入后不再要求本地有歌——点任意曲目即播：曲库里有同名的放本地文件，其余走平台试听流（后台解析直链并缓存，分块回传拼 Blob 播放，与本地曲目同一管线，CSP 不用放行外域音频）。
- **换源兜底**：QQ 音乐无版权 / 付费曲目自动改播网易云同名同曲（名称精确 / 互相包含匹配 + 时长 ±8s 校验，避免错播翻唱与 Remix）；旧版收藏的歌单（曲目没存平台 id）也自动按歌名搜索匹配，无需重新收藏。
- **在线曲目也有歌词**：无本地文件可读内嵌标签时按歌名 / 歌手查词（LRCLIB → 网易云兜底），带时间戳的歌词照样随播放滚动；拿到真实时长后自动带时长重试一次，提高匹配率。
- 播完自动在歌单内续播（循环），播放中的行高亮「在线」徽章；在线流只读平台公开试听接口，缓存仅存内存（最多 16 首 / 160MB，LRU 淘汰），不落盘、不上传；VIP / 无版权歌曲明确报错不硬播。网页版音乐舱（Sound Deck）同步支持在线播放——音频经本站同源代理回源（CDN 域名白名单），规避跨域与混合内容拦截。

# Aurora Launcher v0.7.1.5

- **修复：网易云移动端分享链接抓不到歌单**——App 分享出的 `music.163.com/#/my/m/music/playlist?id=…` 形态链接，id 藏在 # 片段里，而片段永远不会随 HTTP 请求发出：启动器先请求落地页再看最终地址，整段片段被丢掉，误报「没有找到歌单/单曲 id」。现改为先用原链接本身解析（片段保留在 URL 对象里），只有短链与未知域名才跟随重定向；已实测抓取 69 首歌单成功。
- **曲目右键菜单**：右键任意曲目弹出「播放 / 删除」菜单（含曲名标题，Esc / 点击空白处关闭）——删除不再只依赖悬停垃圾桶按钮。

# Aurora Launcher v0.7.1.4

- **修复：其他平台分享链接无法获取歌单**——网易云 / QQ 音乐的**单曲分享链接**现也支持（此前贴单曲链接会被误判为「不支持的平台」），抓成单曲目歌单；分享文本支持全角冒号等中文输入法字符与零宽字符自动归一化；识别到平台但缺 id 时给出明确提示而非笼统报错。酷狗 / 酷我等平台未开放公开接口（防爬），暂不支持。
- **曲库删除增强**：曲目删除按钮改为常显（此前只悬停出现，不易发现）；新增「清空曲库」一键删除全部音频（两段式确认防误删；歌词缓存与歌单收藏保留）。

# Aurora Launcher v0.7.1.3

- **自动获取歌词**：音乐舱播放时自动匹配歌词，优先级为文件内嵌（ID3v2 USLT / FLAC LYRICS / MP4 ©lyr）→ LRCLIB 开源歌词库 → 网易云搜索兜底（中文歌命中率高）；带时间戳的 LRC 随播放滚动高亮当前行，纯文本歌词整段展示；结果缓存到本机 music/lyrics/，不重复外网请求。
- **其他平台歌单导入**：音乐舱新增「PLAYLIST LINK」面板——粘贴网易云音乐 / QQ 音乐分享链接或整段口令文本（支持 163cn.tv、QQ 短链，自动跟随跳转），抓取歌单名 / 封面 / 曲目清单（歌名 / 歌手 / 时长，上限 1000 首）；每首与本地曲库自动匹配，已导入的点选即播本地文件，缺歌一目了然；歌单可收藏（仅存曲目元数据，上限 50 个），保存在 music/playlists.json。
- 只抓取平台公开接口与曲目元数据，不上传任何本地信息；歌词与歌单数据均存本机。

# Aurora Launcher v0.7.1.2（历史）

- **JVM 优化预设扩充（启动速度与内存）**：G1 预设新增 16M 大区域（减少 Forge 大对象跨区）、引用并行处理（缩短 GC 停顿）、字符串去重（降内存）、Metaspace 预分配 256M（Forge 巨量类加载不再反复扩容——启动提速实测大头）、禁用显式 System.gc()（模组启动期常触发拖慢）；ZGC 预设同步预分配 Metaspace。
- **固定初始堆**：新增 `-Xms = Xmx/2`（夹在 512M..2048M），启动期省去多次堆扩容与伴随 GC，小内存机器不至于开局占满。
- 以上随「JVM 优化预设」开关生效（设置 → 启动与性能），兼容模式行为不变；已在真实 JVM 冒烟验证全部参数有效。

# Aurora Launcher v0.7.1.1（历史）

- **修复：Fabric / Legacy Fabric 实例启动崩溃**——继承型版本 JSON 被误按 Forge 处理，Knot 启动器靠扫描 classpath 定位游戏，缺原版 jar 直接抛 "Minecraft game provider couldn't locate the game"。现按 mainClass 特征识别启动器家族：Fabric/LegacyFabric 必须放原版 jar；Forge/NeoForge/Cleanroom 仍然不放（模块冲突）；老 Forge/LiteLoader（Launchwrapper）与 OptiFine 同样必须放。
- **AI 伙伴支持 Forge 1.20.1**：伙伴模组新增 Forge 版（「小七」功能与 Fabric 版一致——跟随玩家、观察操作、#ai 聊天），安装器按实例加载器与版本自动选择 Fabric / Forge 发行包（SHA-256 校验）。「自我意识」是角色扮演设定，伙伴不会替你操作游戏。

# Aurora Launcher v0.7.1（历史）

- **极光渐变签名**：薄荷 → 天蓝 → 紫的极光渐变贯穿全局——品牌徽标、品牌字、侧边栏激活指示条、主按钮、下载进度条、页眉圆点，暗亮两主题共用同一套品牌色，一眼可辨。
- **新增亮色主题**：设置 → 外观可选 深色（默认）/ 亮色 / 跟随系统（监听 Windows 深浅色自动切换）；顶栏新增日 / 月按钮一键切换。全站样式重构为 token 体系（~185 处硬编码色归一化），彩色分类图标、樱花背景、音乐舱频谱与唱盘均随主题自动适配。
- **中文搜索模组**：Modrinth / CurseForge 搜索支持中文关键词——中文查询自动路由 MCIM 翻译索引（PCL2 / HMCL 同款社区服务），搜不到再回落官方；CurseForge 中文搜索免 API Key，无 Key 也能直接用。英文搜索行为不变。
- 实测：双主题浏览器截图验证（首页 / 设置 / 音乐舱）；「背包」中文搜索返回相关结果。

# Aurora Launcher v0.7.0（历史）

- **Rust 原生启动管线提速**：资源索引先行取回后，client jar、libraries 与数千个资源对象合成一个大批次并行下载（消除旧两阶段串行等待）；并发提升（官方 8→16、BMCLAPI 2→6）；每个下载候选 URL 3 次退避重试（4xx 立即换源）；流式写盘 + 边写边 SHA-1 校验（client jar 不再整块驻留内存，`.part` 原子改名无半成品落盘）；Java 探测并发化并加 5 分钟缓存（多 JDK 机器每次启动省 1–3 秒）；natives 缓存标记记录 client jar SHA-1，修复重装换 jar 后自动重解压；版本清单走镜像候选 + 重试。游戏本体仍由 Java（JVM）运行。
- **JVM 优化预设（设置 → 启动与性能）**：G1GC（HMCL 社区验证参数，含 fml 证书修复 flags，自动加 `-XX:+UnlockExperimentalVMOptions`）/ ZGC（JDK 15+，21+ 自动 ZGenerational，老 JVM 自动回退 G1）/ 不注入；注入前自动移除版本 JSON 自带的冲突收集器 flags，防 JVM 拒绝启动。支持「额外 JVM 参数」「额外游戏参数」自定义。
- **默认窗口尺寸与全屏设置**：新增全局窗口宽/高与全屏开关，替换旧硬编码 854×480。
- **兼容模式**：设置 → 启动管线可切换「兼容」，完全沿用 0.6.9 及之前的下载与参数逻辑（串行两阶段、单次尝试、无 JVM 优化），新管线出问题时可一键回退对比。
- **修复自定义镜像设置失效**：保存设置时 `custom:<base>` 下载源被静默重置为官方，自定义镜像保存后即失效；现按白名单（official/bmclapi/auto/custom:）完整保留。
- 实测：vanilla 1.20.1 双模式真实启动冒烟通过（native 含 G1 预设 JVM 正常创建，compat 行为与旧版一致）。

# Aurora Launcher v0.6.9（历史）

- **修复音乐舱曲名乱码**：导入时曲目文件名被按 mod 包的 ASCII 白名单清洗，中文等非 ASCII 字符全部被碾成下划线（如 `光辉岁月-Beyond.flac` → `______-Beyond.flac`）。现曲目文件名保留 Unicode，仅替换路径/Windows 非法字符与控制字符，并处理结尾点、Windows 保留设备名（CON/NUL/COM1…）与超长截断。
- **修复打包版音乐舱无法播放**：打包版 CSP 只有 `default-src 'self'` 而没有 `media-src`，播放用的 `blob:` 音频 URL 被 CSP 拦截，等待就绪（`canplay`）的播放逻辑永远等不到、也没有错误提示——表现为点了曲目或播放键后无声、界面停在待命（开发模式页面不经这层 CSP，因此此前未暴露）。现 CSP 增加 `media-src 'self' blob: data:`，音频 Blob 按扩展名携带 MIME，解码失败给出明确提示而非无声卡死。
- 注意：已导入曲目的磁盘文件名在旧版导入时就已碾成乱码、无法还原，升级后请在音乐舱删除旧曲目并重新导入一次；新导入的曲目将正确保留中文名。

# Aurora Launcher v0.6.8（历史）

- **音乐舱**：侧边栏新增「音乐舱」，导入自己喜欢的本地音乐（mp3 / flac / ogg / wav / m4a 等，多选或逐首），文件复制到数据目录 `music/` 持久保存（上限 2000 首、单首 200 MB）；Web Audio 实时频谱可视化（56 根渐变柱 + 峰顶）、迷你电平条、转盘随播放旋转；播放/暂停/上下曲/进度/音量齐全，文件仅在本机播放、不上传。
- **修复播放器切曲失效**：换曲后立即 `play()` 会因资源未就绪被浏览器静默挂起（表现为自动播放下一首失效、停在原地）。现等待 `canplay` 后再播放；被自动播放策略拒绝时降级为「已就绪，点播放继续」的真实待命状态，不再假播放。

# Aurora Launcher v0.6.7（历史）
- **修复「虚拟 IP 一直在分配中」**：EasyTier 2.6.4 的 DHCP 模式在未能连接共享节点时不会创建 TUN 网卡（实测 70 秒无任何 dhcp 日志），虚拟 IP 永远停在「分配中…」。改为启动前确定地址：房主固定 10.144.144.1，客人从房间码确定性派生 10.144.144.2–254（FNV 哈希，同一房间码恒得同一 IP，与房主固定地址不冲突）；实测固定 IP 模式 15 秒内 TUN 就绪。
- **联机健壮性**：对端连接计数支持断开递减（不再虚高）；已有会话运行时阻止重复创建/加入；EasyTier 启动失败提示管理员权限要求，进程异常退出按日志给出具体排查方向（权限/端口占用/节点不可达/密钥不匹配）。
- **GitHub API 可选认证**：EasyTier / Cleanroom 版本接口支持 `AURORA_GITHUB_TOKEN`（运行时环境变量优先，其次编译期注入），认证后限流从 60 次/小时提升到 5000 次/小时；未配置时保持匿名请求，行为不变。CI 构建注入 `AURORA_GITHUB_TOKEN` Secret。
- **EasyTier / Cleanroom 版本接口重试**：接入统一重试助手，限流/断流不再一次失败即中止，错误响应的 message 原文透出。

# Aurora Launcher v0.6.6（历史）

- **修复 v0.6.5 的启动修复未生效**：版本继承合并（`load_version` → `merge_child`）时 `inheritsFrom` 标记被丢弃，启动时仍判定为「原版」并把 `1.20.1.jar` 放上 classpath，Forge 继续报 `Modules minecraft and _1._20._1 export package ...` 并退出。现合并结果保留继承来源，并新增走真实合并路径的回归测试（原测试直接构造继承对象，未覆盖合并）。

# Aurora Launcher v0.6.5（历史）

- **修复 Forge/NeoForge/Fabric 启动即退**（`Modules minecraft and _1._20._1 export package ...`）：继承型版本 JSON（安装器生成，带 `inheritsFrom`）不再把原版 client jar 放上 classpath——Forge 的 BootstrapLauncher 依据 `--ignoreList` 与模块层自行装配 SRG 客户端，原版 jar 在场会被当成自动模块 `_1._20._1`，与生成的 `minecraft` 模块导出同样的包。原版启动不受影响； Fabric 场景同样按继承型处理。

# Aurora Launcher v0.6.4（历史）

- **自定义 MC 镜像源**：设置 → 下载源新增「自定义镜像」，填入镜像站地址（BMCLAPI 兼容布局，内置适配 mc.elingfeng.com），版本清单、client jar、assets、libraries、Forge/NeoForge/Fabric 安装器全部走镜像，官方自动兜底；映射规则有单测覆盖。
- 配套自建镜像说明：镜像站用 nginx 磁盘缓存反代 Mojang/Forge 官方源，Forge 老版本（官方 maven 已下架）经 USTC BMCLAPI 节点兜底，每日 cron 从 files.minecraftforge.net 同步版本清单与安装器到本地。
- **修复 Forge/NeoForge 启动即退**：见 0.6.5（0.6.4 期间发布的首个修复版本检测不完整，0.6.5 已改为按 `inheritsFrom` 判定）。
- **修复：安装器卡死不再无限等待**：官方安装器内部网络请求没有超时，弱网下会永远挂在「运行安装器」；现每次尝试限时 15 分钟，超时自动终止并重试，错误信息带回安装器已输出的日志。
- **修复：并发安装互斥**：同一实例同时只允许一个安装任务，重复点击「自动安装」会得到明确提示，不再出现两个安装器同时写同一目录；关闭界面后后台安装器进程也会被终止，不留僵尸 java。
- **改进：安装器库预置**：Forge/NeoForge/Cleanroom 安装前先把 install_profile 声明的全部库经镜像候选（含自定义镜像）下载并做 SHA-1 校验，官方安装器检测到本地文件匹配即跳过自身无重试的下载，弱网安装成功率大幅提升。

# Aurora Launcher v0.6.3（历史）

- **加载器安装全链路重试**：版本 JSON/元数据、安装器下载、整合包文件等 8 处裸请求全部接入统一重试（每地址最多 3 次），修复网络抖动/代理断流导致的安装失败（error decoding response body 不再直接中止）。
- **OptiFine 安装增强（参考 PCL-CE）**：版本列表优先走 BMCLAPI JSON（不再只依赖官网 HTML 反爬解析），失败自动回退官网；官网抓取带 UA/Referer 并重试。
- **二进制反逆向加固**：发布 exe 剥离全部符号（strip=symbols）、fat LTO、单编译单元、panic=abort；源码仓库保持 MIT 开源不变。
- **网络诊断工具**：`python scripts/network_check.py` 一键扫描 GitHub 官方 IP 段可用 IP（本机实测 62/72）与加载器全部下载端点，定位安装失败是网络问题还是程序问题。

# Aurora Launcher v0.6.2（历史）

- 修复：AI 伙伴的 JVM 参数被拆成两个元素（`-Daurora.ai.port` 与端口号分开），JVM 把端口号当主类名导致启动即退（"找不到或无法加载主类 8123"，exit 1）；现已合并为单个 `-Daurora.ai.port=8123`。AI 服务默认开启，这是 v0.6.1 所有实例首次启动失败的原因。
- 修复：所有网络下载（加载器、游戏文件、资源、EasyTier）在传输中途断流（reqwest 报 error decoding response body）时自动重试最多 3 次（4xx 除外），错误信息改为中文说明原因。
- 改进：游戏进程异常退出且全程无输出时，日志给出排查提示（JVM 参数格式、Java 兼容性、内存设置）。
- 樱花主题增强：默认改为内置三源随机轮换（dmoe.cc / paugram / alcy.cc），单源失败自动换下一个；顶栏新增「换一张」按钮，启用背景后无需进设置页即可随机换图。

# Aurora Launcher v0.6.1（历史）

- 实例内容管理：实例管理弹窗改为分页布局，新增 8 个内容页，与原有「设置」页并列，标签显示数量角标。
  - 模组：列出 `mods/` 下的 .jar，可禁用/启用（重命名为 `.jar.disabled`，保留原文件名大小写）与删除。
  - 光影包 / 资源包：列表、删除、从磁盘导入 `.zip`，可直接打开对应目录。
  - 存档：解析 `level.dat` 显示世界名、最后游玩时间与占用空间，可打开或删除。
  - 截图：分批加载缩略图，点击查看大图，支持单张删除。
  - 原理图：列出 `.litematic` / `.schem` / `.schematic` / `.nbt`，支持导入与删除。
  - 服务器：直接读写 `servers.dat`（gzip + NBT），可改名称/地址、设置隐藏、增删条目；保存前自动备份（保留最近 3 份 `servers.dat.aurora-bak-*`）。
  - 配置：编辑 `options.txt` 与 `config/` 下的文本文件（≤1 MB），支持搜索与新建，保存时生成 `*.aurora-bak-*` 备份。
- 安全边界：内容操作按实例根目录做路径规范化校验（拒绝 `..` 与绝对路径）；删除世界/目录需二次确认；配置写入限制在 `options.txt` 与 `config/` 子树。
- 模组元数据：本地读取 jar 内的 `fabric.mod.json` / `quilt.mod.json` / `META-INF/mods.toml` / `mcmod.info`，显示真实名称、版本与加载器标签（不联网，按文件大小与修改时间缓存）。
- 内容搜索与配置编辑：各内容页支持关键字过滤（模组可按名称/ID/版本搜）；配置编辑器切换文件前会提示未保存改动，支持 Ctrl+S 保存。
- 截图预览支持 ←/→ 切换与 Esc 关闭。
- 批量与拖拽：模组支持勾选后批量启用/禁用，可按「启用优先」排序；模组/光影包/资源包/原理图/存档页支持把文件直接拖进面板导入（按扩展名过滤，逐个报告成功与失败）。
- 存档页整合导入/备份：导入世界从设置页移到「存档」页，并改为「导入 / 还原备份」；每个世界可一键备份为 zip（复用整合包的 zip 打包逻辑）。
- 修复：模组启停不再把文件名整体转小写（此前 `JEI-1.20.jar` 会变成 `jei-1.20.jar.disabled`）。

# Aurora Launcher v0.6.0（历史）

- AI 伙伴（实验）：游戏内 Companion 模组（Fabric 1.21.x），自动随玩家进入世界、观察操作过程形成记忆、`#ai` 对话与主动吐槽；单机模式有跟随实体。
- 启动器内置本地回环服务 + OpenAI 兼容 LLM 代理：模组不持有任何密钥，API Key 在启动器内 DPAPI 加密、仅 Rust 侧使用、绝不写日志；实例页一键安装模组，设置页可测试对话。
- 边界声明：「自我意识」为人格设定；伙伴不自动代玩。

# Aurora Launcher v0.5.4（历史）

- 数据目录可自定义（设置页浏览选择）：保存后自动把账户、实例索引、EasyTier/注入器缓存复制到新位置（原件保留），引导配置 settings.json 固定留在默认位置存放指针，下次启动自动定位。
- 与实例存储目录配合：数据目录是根，实例存储目录可进一步指定新实例的位置。

# Aurora Launcher v0.5.3（历史）

- 实例存储目录可选（设置 → 浏览选择），新实例不再固定写入 C 盘 AppData；已有实例路径保持不变。
- 樱花主题安全化：随机图接口可替换为自建/可信来源（https），保留“不受控内容 + IP 暴露”风险提示；背景叠加更深的渐变遮罩；加载失败自动回退默认主题并提示原因，坏缓存同步清理。

# Aurora Launcher v0.5.2（历史）

- 加载器安装全程进度条：安装器下载、MC 本体下载、OptiFine 官网下载、EasyTier 下载流式上报（每 256 KiB），运行安装器与预下载缺失库显示阶段进度；创建实例对话框、实例管理、加载器页三处入口均显示。
- README 精简为只显示当前版本更新内容，历史版本记录移至 RELEASE_NOTES.md。

# Aurora Launcher v0.5.1（历史）

- 加载器安装失败自动恢复：解析 Forge/NeoForge 安装器的失败库清单，从 BMCLAPI / Sponge 仓库 / Maven Central 预下载到实例 libraries，再自动重试安装器（最多 3 次），瞬时坏镜像（如 creeperhost 返回损坏的 trove/mixin）不再导致整个安装中止。
- 坐标解析支持带 classifier 的库；每次尝试日志保留在安装结果里。

# Aurora Launcher v0.5.0（历史）

- 模组/材质/光影/整合包文件下载改为流式并显示实时进度（百分比 + 已下载/总大小），Modrinth 与 CurseForge 均支持。
- 新增联机功能（EasyTier，对齐 PCL-CE 方案）：创建/加入房间、房间码 `网络名#密钥`、虚拟 IP 展示与联机日志；主机固定 10.144.144.1，客人 DHCP 自动取址（已实测分配 10.144.144.2/24）。
- EasyTier 首次使用自动从 GitHub Releases 下载并解包；共享节点可在设置页自定义（官方公共节点 2026-11 已下线，跨网联机需要自建/社区节点）。
- TUN 虚拟网卡需要管理员权限运行启动器。

# Aurora Launcher v0.4.10（历史）

- 自动下载源探测：auto 模式并发探测 Mojang 官方与 BMCLAPI，选响应更快的一边，缓存 10 分钟；启动与所有安装流程共用。
- Forge / NeoForge 安装器、版本元数据与 ensure_vanilla（版本清单/JSON/client jar）接入 BMCLAPI 镜像候选，失败回退官方；NeoForge 镜像去掉 /releases 前缀（实测可下载完整安装器）。
- mirror_url 新增 Forge/NeoForge maven 映射，启动期 library 下载同样受益；Fabric/GitHub/optifine.net/LiteLoader 等未镜像源自动模式直接走官方。
- 设置页“自动”文案更新为“探测最优下载源”。

# Aurora Launcher v0.4.9（历史）

- 创建实例时即可选择加载器，创建完成自动下载官方安装器并执行；失败可重试。
- OptiFine 全自动：解析 optifine.net 官网版本列表，按 `adloadx → downloadx` 官方流程下载，内置反射驱动调用 `optifine.Installer.doInstall` 无头安装到所选实例（已实测生成 1.20.1-OptiFine_HD_U_I6）。
- LiteLoader 按官方元数据直装（≤1.12.2）：versions.json + maven-metadata 解析快照，预下载 launchwrapper/asm/mixin，按官方安装器产物构造 launchwrapper 版本 JSON；官方 md5 已过期，按内容校验放行并记录日志。
- LabyMod 4 为独立启动器且官网反爬：创建后自动打开官方下载页，提示选择实例 game 目录。
- 已知边界：LiteLoader 自动安装未经真实进游戏验证（本机无 Java 8）。

# Aurora Launcher v0.4.8（历史）

- **内置 Aurora 自有 Azure 应用的 Client ID**（ae897ba3-93b3-4998-a4fb-b80bad87b538）。该应用于 2026-10-31 通过 Mojang appID 白名单审核（Mojang Enforcement 邮件确认），微软正版登录开箱即用，不再要求先注册 Azure。
- 设置页 Client ID 留空即用内置 ID；“验证”按钮在留空时检测内置 ID；设置页、环境变量、构建注入三种覆盖方式不变。
- 说明与 README 更新：Client ID 非机密可内置；客户端 Secret 绝不入库（设备码流程不需要）。
- LittleSkin 设备代码流白名单仍未通过（实测仍 invalid_client），密码登录不受影响。

# Aurora Launcher v0.4.7（历史）

- LittleSkin OAuth 授权登录申请 `offline_access`，OAuth 刷新令牌与 Yggdrasil 令牌一起 DPAPI 加密保存。
- Yggdrasil 令牌失效且 `authserver/refresh` 失败时，自动用 OAuth 刷新令牌重新签发 Minecraft 令牌，避免重复扫码；两者都失败才提示重新授权。
- UUID 统一转为无符号形式再请求 `authserver/oauth`，并补充单元测试。
- 设备代码流白名单仍未通过时，授权与刷新接口都会返回 `invalid_client`，界面与 README 保持对应提示。

# Aurora Launcher v0.4.6（历史）

- 设置页 LittleSkin 授权登录新增「LittleSkin 应用管理」与「复制白名单申请」按钮：一键打开 OAuth 应用配置页，或把应用名称、客户端 ID 800、Yggdrasil 权限列表与申请理由复制到剪贴板。
- 说明文字更新为当前状态：回调已配置为 https://open.littleskin.cn/oauth/callback，但设备代码流白名单仍需邮件申请；未通过时接口返回 invalid_client。
- README 记录实测结果，区分“改回调”与“通过白名单”两件事。

# Aurora Launcher v0.4.5（历史）

- 新增 LittleSkin OAuth 授权登录（设备代码流，客户端 ID 800）：浏览器授权并选角色，再用 `authserver/oauth` 换取 Minecraft 令牌，无需密码与客户端 Secret。
- 授权失败会提示可执行原因：未加入设备代码流白名单（回调需设为 https://open.littleskin.cn/oauth/callback 并发送工单）、scope 冲突、授权过期等；初次通过多为测试模式，仅创建者可授权。
- 保留 LittleSkin 账号密码（传统 Yggdrasil）登录作为备选。
- 修复控制台窗口闪现：Java 版本探测、加载器安装器、taskkill 等子进程统一使用 `CREATE_NO_WINDOW`；发布版主程序保持 windows 子系统。
- 不把客户端 Secret 写入仓库或二进制；图中 Secret 已在对话中暴露，建议在 LittleSkin 应用管理页重置。

# Aurora Launcher v0.4.4（历史）

- 新增 LittleSkin 登录（Yggdrasil）：设置页用 LittleSkin 邮箱/密码登录，令牌 DPAPI 保存；启动前先 validate，失效自动 refresh，失败提示重新登录。
- 启动时注入 authlib-injector：从官方接口读取版本与 SHA-256，校验后缓存到应用数据目录，传 `-javaagent` 与 Base64 元数据；接口不可达时使用缓存。
- 多角色账户在设置页选择角色；待选会话 10 分钟过期，令牌不经过前端。
- 账户列表区分“LittleSkin”；启动参数里的启动器版本改为编译期读取，不再硬编码。
- 密码只通过 HTTPS 发送给 littleskin.cn，不保存、不写日志。

# Aurora Launcher v0.4.3（历史）

第三方启动器的微软登录需要**自己注册并通过 Mojang 审核**的 Client ID。本版把这条路径做成可操作的功能，并明确不冒用他人凭据：

- 设置页新增“验证”：检查 Client ID 是否为合法 GUID，并用它请求一次微软设备码，提前发现应用不存在（AADSTS700016）、未启用公共客户端流（7000218/7000215）、权限不足（65001）等问题。
- 设置页新增“Azure 应用注册”“Minecraft 应用审核”按钮；说明文字更新为 Web 平台重定向 `https://www.microsoft.com/link` + 允许公共客户端流 + 审核要求。
- 新增 `docs/mce-review-application.md`：申请前准备、可直接改写的英文申请模板、审核通过后的配置方式、常见拒绝原因。
- 明确产品边界：不内置、不提取、不冒用 PCL2/HMCL 等他人已审核的 Client ID；审核结果只会在完整登录拉取档案时体现，验证按钮不冒充审核结果。

# Aurora Launcher v0.4.2（历史）

参照 lmaml 教程第二章《微软 OAuth 登录》补齐设备码流程的细节：

- 设备码请求带 `?mkt=zh-CN` 与 `Accept-Language: zh-CN`，微软返回中文提示与本地化错误描述。
- 设备码接口失败时按 AADSTS 错误码给出可执行建议：应用不存在（700016）、未启用公共客户端流（7000218/7000215）、权限不足（700005）、未过 Minecraft 应用审核（HTTP 404，附 aka.ms/mce-reviewappid）。
- 轮询结果区分终态（`pending`/`slow_down` 之外全部停止自动轮询）：过期、拒绝、设备码被复用、Client ID 无效都有独立状态与中文提示，不再无限轮询已被消耗的设备码。
- 无游戏所有权/无许可证时返回 `no_license` 状态并在设置页显示“打开 Minecraft 商店”按钮（对齐教程中的商店跳转）。
- 支持微软返回的 `verification_uri_complete`，有则直接打开带代码的登录链接。
- README 补充 Azure 注册要点：账户类型、Web 平台重定向 `https://www.microsoft.com/link`、允许公共客户端流、品牌信息必填与审核表单。

# Aurora Launcher v0.4.1（历史）

- 微软登录修正：MC 令牌过期时间、所有权检查、XErr 映射、uhs 校验、access token DPAPI 加密。
- 设备码自动打开浏览器、复制代码、自动轮询与 slow_down/过期处理。
- 构建时可通过 `AURORA_MS_CLIENT_ID` 注入 Client ID；仍不内置第三方 ID。
- Worker 支持 `/aurora` 路径前缀，预置 `qlmtest.dpdns.org/aurora/*` 路由（未部署）。

# Aurora Launcher v0.4.0（历史）

## 核心更新

- 真正启动 Minecraft：版本继承、client/libraries/assets 下载、natives 解压、classpath/参数、Java 选择、进程启动、实时日志与停止。
- 已用本机 1.20.1、1.21.1 与 Fabric 1.20.1 实测启动；Fabric 自动安装生成 `fabric-loader-0.16.0-1.20.1` 并可启动。
- 镜像下载：官方 / BMCLAPI / 自动；BMCLAPI 主机映射与低并发。
- 共享游戏目录：只复用只读 assets/libraries/vanilla 版本，实例 mods/saves/config 仍隔离。
- 加载器自动安装：Fabric、Legacy Fabric、Forge、NeoForge、Cleanroom；OptiFine、LabyMod、LiteLoader 手动导入。
- 微软设备码登录（需自己的 Azure Client ID）与离线账户；刷新令牌 DPAPI 加密。
- `.mrpack` / CurseForge zip 导入、世界导入、`.mrpack` 导出。
- Windows 签名脚本（PFX 或证书 thumbprint）与 CI 可选签名。
- Cloudflare Worker 锁区网关模板（按 CF-IPCountry 拦截并代理资产）。

## 安全

- CurseForge 密钥与微软刷新令牌均 DPAPI 保存，不写入日志或前端。
- 下载仅 HTTPS 与来源白名单，校验哈希/大小，临时文件原子替换。
- 不内置任何第三方 Azure Client ID；不代管云账号或签名证书。

## 已知限制

- 微软登录未配置 Client ID 时只支持离线账户。
- 服务端锁区未部署；GitHub Release 资产本身仍公开。
- 本机签名为自签名证书，仅本机信任。
- OptiFine/LabyMod/LiteLoader 没有可靠无头安装接口。
- 安装包未配置正式证书时不会签名，可能出现 SmartScreen 提示。
