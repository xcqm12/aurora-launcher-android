# 安卓启动链与进程内 JVM


**本文档引用的文件**

- [android_boot.rs](../../src-tauri/src/android_boot.rs)
- [android_gl.rs](../../src-tauri/src/android_gl.rs)
- [android_renderer.rs](../../src-tauri/src/android_renderer.rs)
- [handoff.rs](../../src-tauri/src/handoff.rs)
- [picker.rs](../../src-tauri/src/picker.rs)
- [device.rs](../../src-tauri/src/device.rs)
- [lib.rs](../../src-tauri/src/lib.rs)
- [android_sdl.rs](../../src-tauri/src/android_sdl.rs)
- [lwjgl-core-pack.sh](../../scripts/lwjgl-core-pack.sh)
- [libffi-pack.sh](../../scripts/libffi-pack.sh)
- [vma-pack.sh](../../scripts/vma-pack.sh)
- [flite-stub-pack.sh](../../scripts/flite-stub-pack.sh)
- [android-natives-pack.sh](../../scripts/android-natives-pack.sh)



## 目录

1. [引言](#引言)
2. [项目结构](#项目结构)
3. [核心组件](#核心组件)
4. [自带运行层：四档 Java 与两种包形状](#自带运行层四档-java-与两种包形状)
5. [渲染档位预设](#渲染档位预设)
6. [架构总览](#架构总览)
7. [详细组件分析](#详细组件分析)
8. [依赖关系分析](#依赖关系分析)
9. [性能与风险](#性能与风险)
10. [故障排查指南](#故障排查指南)
11. [真机证据与路线定调](#真机证据与路线定调)
12. [64 位真机跑到的位置（2026-12-31）](#64-位真机跑到的位置2026-12-31)
13. [JNA 这一关：官方有 bionic 产物，但 JNA 的检测走不到它](#jna-这一关官方有-bionic-产物但-jna-的检测走不到它)
14. [还差几颗：MC 26.4.1 的原生层清单](#还差几颗mc-2641-的原生层清单)
15. [窗口层自研设计（SDL 路线的量与不量）](#窗口层自研设计sdl-路线的量与不量)
16. [JVM 起来之后：LWJGL 属性层的三堵墙](#jvm-起来之后lwjgl-属性层的三堵墙)
17. [S1 窗口层落地：整包 vendor SDL 官方 Java 胶水](#s1-窗口层落地整包-vendor-sdl-官方-java-胶水)
18. [libffi 之墙：回调机制在安卓上没有实现](#libffi-之墙回调机制在安卓上没有实现)
19. [test11 真机：libffi 过了，墙挪到 GL 后端](#test11-真机libffi-过了墙挪到-gl-后端)
20. [test12 真机：Vulkan loader 认到了，最后一颗是 vma](#test12-真机vulkan-loader-认到了最后一颗是-vma)
21. [test13 真机：十颗齐了，窗口开出来，进程死在 flite 上](#test13-真机十颗齐了窗口开出来进程死在-flite-上)
22. [test14 真机：flite 桩命中，narrator 回到 Java 兜底，墙挪到资源重载](#test14-真机flite-桩命中narrator-回到-java-兜底墙挪到资源重载)
23. [test15 真机：崩溃报告落不下来，HotSpot 的 handler 根本没装](#test15-真机崩溃报告落不下来hotspot-的-handler-根本没装)
24. [test16 真机：目击者把现场打全了——死在匿名可执行页里，而 HotSpot 的 handler 认不下它](#test16-真机目击者把现场打全了死在匿名可执行页里而-hotspot-的-handler-认不下它)
25. [test17 真机：一轮一条命令，现场反汇编把这段代码的语义读出来了](#test17-真机一轮一条命令现场反汇编把这段代码的语义读出来了)
26. [test18 真机：解释模式一轮把崩溃整发消掉，墙挪到资源对象](#test18-真机解释模式一轮把崩溃整发消掉墙挪到资源对象)
27. [test19 真机：第一帧上屏了](#test19-真机第一帧上屏了)
28. [原生层组件包与十库预检](#原生层组件包与十库预检)
29. [纯自研线与衍生产品不混用](#纯自研线与衍生产品不混用)
30. [加载器标签与版本 JSON 不一致时当场拒绝](#加载器标签与版本-json-不一致时当场拒绝)
31. [结论](#结论)

## 引言

这一组代码负责 Aurora 启动器在 Android 上的两个关键流程：

- **实例导出并交给外部运行层**。Aurora 不直接捆绑 GPL 的安卓 Minecraft 运行层，而是把实例打包成 `.mrpack`，用 `FileProvider` 生成 `content://` 链接，再交给系统选择 FCL、Zalith 或 Amethyst 来导入。
- **同一进程内拉起游戏 JVM**。桌面端通过子进程管线启动 Java；Android 端则尝试把已有的 `javaHome` 初始化到当前进程，再在 EGL 已经 current 的 Surface 线程上，用 URLClassLoader 加载真 classpath、反射调用主类 `main`，并把每个阶段的结果按顺序记录下来。

前者解决“怎么交出去”，后者回答“如果进程内这条路上还能走哪几步”。两者都共享 Android JNI 工具与异常清理习惯，并且都在缺少 Java 上下文时给出可操作的失败信息。

[本节为概念说明，不涉及具体实现细节引用]

## 项目结构

七个 Rust 源文件分别承担不同职责：

| 文件 | 职责 | 运行平台条件 |
| --- | --- | --- |
| [android_boot.rs](../../src-tauri/src/android_boot.rs) | 构建 `AndroidPlan`、准备 classpath、匹配目标 Java 对应的内置运行层、选择渲染档位、进入 Surface 线程执行六阶段 Java 自检 | Android 侧实际排队；非 Android 只返回计划 |
| [android_renderer.rs](../../src-tauri/src/android_renderer.rs) | 按窗口后端与 ABI 求解 Mesa / ANGLE / GL4ES 等渲染后端档位，产出 env、props、found、missing 与可供 `java.library.path` 追加的目录 | Android |
| [android_gl.rs](../../src-tauri/src/android_gl.rs) | 从 Kotlin `Surface` 取出 `ANativeWindow`，自己创建 EGL Display / Config / Context / Surface，执行探测帧；当前 thread 已 current 后调用 `boot_on_surface` 中的工作函数 | Android |
| [android_sdl.rs](../../src-tauri/src/android_sdl.rs) | S1 窗口层：导出 `SDL_main` 给 `libSDL3.so` 在 SDLThread 上调用，把进程内启动任务排在一条槽上并打开 `SdlMinecraftActivity` | Android |
| [handoff.rs](../../src-tauri/src/handoff.rs) | 把实例导出为 `.mrpack`，构造 FileProvider URI 和 `ACTION_VIEW` Intent，探测可用目标，写 MediaStore 下载目录，组装结果 | Android |
| [picker.rs](../../src-tauri/src/picker.rs) | rfd 对话框封装；Android 上整个模块退化为空结果，由其他路径接管 | 全部平台 |
| [device.rs](../../src-tauri/src/device.rs) | 采集 ABI、API 级别、GPU 线索、内存与线程数，并在应用私有目录里执行可执行探针与 dlopen 探针 | Android 提供完整探针；非 Android 返回最小数据 |
| [lib.rs](../../src-tauri/src/lib.rs) | 声明上述 `mod` 入口，并注册 `android_runtime_status` / `android_runtime_install` / `android_runtime_selftest` / `android_gl_probe` 等 Tauri 命令 | 全部平台 |

```mermaid
graph TB
    subgraph "Android 入口"
        Kotlin["Kotlin Activity<br/>SurfaceHolder.Callback"]
        Native["Rust ndk-context<br/>JavaVM + Application Context"]
    end

    subgraph "图形探测"
        EGL["EGL 初始化解耦候选"]
        GL["GLES 能力与扩展统计"]
        Current["eglMakeCurrent 后的队列"]
    end

    subgraph "进程内 JVM"
        Plan["AndroidPlan 与 classpath"]
        Renderer["WindowBackend → 渲染档位"]
        Loader["URLClassLoader"]
        Main["反射 main(String[])"]
        Stages["①～⑥ 阶段日志"]
    end

    subgraph "交接"
        Pack[".mrpack 导出"]
        Provider["FileProvider content://"]
        Intent["ACTION_VIEW + PackageManager"]
        MediaStore["MediaStore Download/Aurora"]
    end

    subgraph "设备"
        ExecProbe["chmod + exec 探针"]
        DlProbe["dlopen libz 探针"]
        SysProp["bionic 属性读取"]
    end

    Kotlin --> Native
    Native --> EGL
    EGL --> GL
    GL --> Current
    Current --> Plan
    Plan --> Renderer
    Renderer --> Loader
    Loader --> Main
    Main --> Stages

    Pack --> Provider
    Provider --> Intent
    Intent --> MediaStore
    MediaStore --> MediaStore

    ExecProbe --> SysProp
    DlProbe --> SysProp
```

**图表来源**

- [android_gl.rs:300-440](../../src-tauri/src/android_gl.rs#L300-L440)
- [android_boot.rs:1-220](../../src-tauri/src/android_boot.rs#L1-L220)
- [android_renderer.rs:200-430](../../src-tauri/src/android_renderer.rs#L200-L430)
- [handoff.rs:20-190](../../src-tauri/src/handoff.rs#L20-L190)
- [device.rs:1-180](../../src-tauri/src/device.rs#L1-L180)

**章节来源**

- [android_boot.rs:1-60](../../src-tauri/src/android_boot.rs#L1-L60)
- [android_gl.rs:1-30](../../src-tauri/src/android_gl.rs#L1-L30)
- [android_renderer.rs:1-30](../../src-tauri/src/android_renderer.rs#L1-L30)
- [lib.rs:1-25](../../src-tauri/src/lib.rs#L1-L25)
- [handoff.rs:1-40](../../src-tauri/src/handoff.rs#L1-L40)
- [picker.rs:1-15](../../src-tauri/src/picker.rs#L1-L15)
- [device.rs:1-20](../../src-tauri/src/device.rs#L1-L20)

## 核心组件

### AndroidPlan 与进程内启动前提

进程内启动的第一步不是直接起 JVM，而是算出本次启动需要的完整计划。计划包含客户端 jar、classpath、缺失库列表、原生包目录、JVM 临时目录（`tmp_dir`，见「64 位真机跑到的位置」）、主类名、所需最低 Java 版本和真实游戏参数。它同时充当“还没装完”和“能继续走”的分水岭：

1. 计算 plan 失败时，`BootAttempt` 停在“计划”阶段。
2. 把客户端 jar 放在 classpath 最前面，其余 jar 跟随其后。
3. 如果最终 classpath 为空，说明 jar 未安装完成，提示用户回到安装包页面。
4. 桌面端在这里直接退出，明确说明走子进程管线。
5. Android 端才真正进入 `boot_android`。

JVM 实例只能有一个。进程内先 `ensure_jvm`，得到之后才能查询 `java.version`，也才能在后续附加线程时用同一个虚拟机。Java 主版本不满足要求时不能自动换 JVM，因为一个进程中只能存在一个 JVM，只能通过重启启动器来重置。

**章节来源**

- [android_boot.rs:61-160](../../src-tauri/src/android_boot.rs#L61-L160)

### Surface 线程与 EGL current 约束

Minecraft 使用的 LWJGL EGL 后端需要 OpenGL 上下文与调用线程绑定。Android 的 `GLSurfaceView` 会把渲染线程交给框架管理，但这里反而要反其道而行：从 Activity 拿到 `Surface`，转入 native，自己在独立线程里创建 EGL 上下文。

`android_gl` 模块的核心约定是：

- `surfaceCreated` 中只做三件事：从 Surface 取 `ANativeWindow`、建立退出信号、启动名为 `aurora-gl` 的线程。
- 真正的 EGL 初始化、配置选择、上下文创建都在该线程上完成。
- `eglMakeCurrent` 成功之前不能开始真正的游戏逻辑。
- Surface 销毁时会置位停止标志，线程循环检查它并在适当时机释放上下文。
- `report` 和 `pending_job` 由渲染线程独占写入，命令侧通过 Android 命令接口读取。

这种模型的成本是：一旦游戏 `main` 同步跑起来，Surface 线程会一直被占用，直到进程退出。这是当前实现的硬约束，而不是可以忽略的性能问题。

**章节来源**

- [android_gl.rs:300-360](../../src-tauri/src/android_gl.rs#L300-L360)
- [android_gl.rs:380-480](../../src-tauri/src/android_gl.rs#L380-L480)

### 六阶段 Java 自检

真正的反射启动在 Surface 线程上执行，返回值是一串以 “→” 连接的人工可读阶段描述。每一步失败都会立即返回，但之前的阶段仍保留在字符串中。这六个阶段是理解“这次到底卡在哪”的主线：

| 阶段 | 动作 | 典型失败原因 |
| --- | --- | --- |
| ① 附加线程 | 把当前 Surface 线程 attach 到已有 JVM | 已在别的线程附加，或 JVM 处于损坏状态 |
| ② 系统属性 | 逐条 `System.setProperty` | 属性名/值非法，JNI 抛出的 Java 异常 |
| ③ 类加载器 | `URLClassLoader.newInstance(file://... URL[])` | URL 转换失败、jar 不可读或已是无效归档 |
| ④ 主类 | `Class.forName(mainClass, false, loader)` | 主类不在 classpath、重复命中父类加载器 |
| ⑤ main 方法 | 查找 `main(String[])` | 方法签名错写成 `String.class`、类里没有 `main` |
| ⑥ 调用 | 以 `Object[]` 包裹 `String[]` 调用 `invoke` | 静态初始化失败、参数数组格式错误、主类抛出 |

其中几个细节非常关键：

- `forName` 的 initialize 参数传 `false`，以便把“类能否找到”和“静态初始化会不会炸”分开。
- 找到类后还会对比类加载器是否就是自己创建的 `URLClassLoader`，避免命中系统加载器里的同名残留。
- 找 `main` 时必须传 `String[].class` 描述符 `[Ljava/lang/String;`，否则会收到看起来像“游戏没有 main”的错误。
- `invoke` 的第二个参数必须是包含一个 `String[]` 的 `Object[]`，否则变长参数会被摊开并报参数个数错误。
- 反射调用的外层通常是 `InvocationTargetException`，因此必须取 cause 链。

```mermaid
flowchart TD
    Start(["Surface 线程任务"]) --> Attach["① attach_current_thread"]
    Attach --> Prop["② 设置系统属性"]
    Prop --> Loader["③ URLClassLoader.newInstance"]
    Loader --> ForName["④ Class.forName 主类"]
    ForName --> FindMain["⑤ getMethod main(String[])"]
    FindMain --> Invoke["⑥ Object[] 包裹 String[] 调用 invoke"]
    Invoke --> Done(["按顺序拼接阶段描述"])

    Attach -->|失败| FailAttach["返回已走过的阶段加错误"]
    Prop -->|失败| FailProp["返回已走过的阶段加错误"]
    Loader -->|失败| FailLoader["返回已走过的阶段加错误"]
    ForName -->|失败| FailForName["返回已走过的阶段加错误"]
    FindMain -->|失败| FailFindMain["返回已走过的阶段加错误"]
    Invoke -->|失败| FailInvoke["返回已走过的阶段加错误"]
```

**图表来源**

- [android_boot.rs:225-440](../../src-tauri/src/android_boot.rs#L225-L440)

### URLClassLoader 与路径编码

进程内的 JVM 无法再用命令行 `-cp`，只能动态建加载器。实现走的是 `java/io/File → toURI → toURL` 全链路：

1. 为每个 jar 创建 `java.lang.String`。
2. 调用 `new File(path)`。
3. 调用 `File.toURI()`。
4. 调用 `URI.toURL()`。
5. 写入 URL 数组。
6. 使用 `URLClassLoader.newInstance(urls)` 创建加载器。

注释明确指出：如果直接拼接 `file://` 字符串，路径中的百分号会被当作 URL 转义处理，带中文或空格的实例目录可能导致加载到错误文件，而报错又只会说找不到类。此外，工厂方法返回类型声明为 `URLClassLoader`，写成更基类的 `ClassLoader` 在 ART 上会触发 `NoSuchMethodError`，这也是 API 契约的一部分。

**章节来源**

- [android_boot.rs:460-535](../../src-tauri/src/android_boot.rs#L460-L535)

### 共享目录交接

handoff 的目标不是把 GPL 运行层塞进 APK，而是把 `.mrpack` 交给用户已经安装的运行层。流程包括：

1. 使用 App 缓存目录下的 `handoff` 子目录。
2. 用实例名生成 slug，只保留字母数字以及 `-_.`，连续非法字符压缩成一个下划线，首尾下划线与点被修剪，结果为空时使用 `aurora-instance`。
3. 把实例导出为 `.mrpack`。
4. 通过 FileProvider 构造 `content://` URI，authority 形如 `${applicationId}.fileprovider`。
5. 对三种 MIME 逐个探测可用活动数量：Modrinth 官方类型、历史别名和 `application/zip`。
6. 始终尝试把包写一份到 `Download/Aurora/`，让不支持 `content://` 的选择页也能看到。
7. 若确实无目标且探测正常，返回“尚未有运行层”的结果；若探测本身失败，则把 `ACTION_VIEW` 直接交给系统，由其决定报 `ActivityNotFoundException` 还是弹出真实选择器。
8. 有人接时才使用 `Intent.createChooser` 显示统一选择面板。

MediaStore 写入需要注意若干平台陷阱：

- SDK_INT < 29 不支持该路径。
- `_display_name` 配合相对路径 `Download/Aurora/`，单独给子目录会落到存储根。
- 不填 `mime_type`，否则 MediaProvider 可能把 `我的新世界.mrpack` 改为 `我的新世界.mrpack.zip`，导致运行层按 `.mrpack` 后缀过滤不到。
- `ContentValues.put` 返回 void，描述符不能用 `Z`。
- 写入用的是 `openOutputStream(Uri, mode)` 返回的 `OutputStream`，不是 `ParcelFileDescriptor`。
- 大文件采用 512 KiB 分块写入，减少单次 JNI 数据复制压力。

**章节来源**

- [handoff.rs:20-190](../../src-tauri/src/handoff.rs#L20-L190)
- [handoff.rs:200-430](../../src-tauri/src/handoff.rs#L200-L430)
- [handoff.rs:430-775](../../src-tauri/src/handoff.rs#L430-L775)

### 系统选择器降级

picker 模块是一个典型的两态适配：

- 非 Android 使用 rfd，支持单选、多选、选文件夹与保存对话框。
- Android 上由于 `rfd` crate 没有 `aarch64-linux-android` 的实现，所有选择函数直接返回空结果。

这意味着安卓上凡是调用 picker 的入口都必须走“系统文件选择器 + 字节上传”的替代路径，而不是假设能从回调取到本地磁盘路径。Picker 在这里扮演的是“不会静默回退到假路径”的安全护栏。

**章节来源**

- [picker.rs:1-72](../../src-tauri/src/picker.rs#L1-L72)

### 设备探测

`DeviceProbe` 收集机器事实，并不承诺“这台能跑 Minecraft”。它至少输出：

- 是否运行于 Android。
- ABI 标签。
- 指针宽度。
- Android API 级别。
- 机型与 GPU 线索。
- 总内存近似值。
- CPU 核数。
- SELinux 模式。
- exec_ok 与 dlopen_ok 两条可执行探针结果。

exec 探针会写一个 shell 脚本、尝试 chmod 755、调用 `std::process::Command`，并根据返回码、NUL 输出、`PermissionDenied`、`InvalidData`、`NotFound` 区分“可执行目录被 W^X / SELinux 拦截”、“内核 ELF loader 不可用”和“找不到解释器”。

dlopen 探针从 64 位或 32 位系统库中选择 libz，复制到应用缓存目录后用原生 `dlopen` 打开，再解析 `uncompress` 符号。这样把“能不能 exec”和“linker 是否允许从数据目录加载共享库”分成两次探测——前者影响 shell 式执行，后者影响 `libjli` 加 `JLI_Launch` 的进程内路线。

Linux 32 位 bionic 中 LP32 的全局 dlopen 标志与 LP64 不同，源码中显式实现了按指针宽度分支的 flag 常量，并用测试覆盖。

GPU 线索优先读 `/sys/class/kgsl/kgsl-3d0/gpu_model` 或 mali 路径；都没有时退回 `ro.soc.model`、`ro.hardware`，都拿不到时报告 `unknown`。这些信息会影响 Android 渲染驱动与 GL4ES/ANGLE 的选择。

**章节来源**

- [device.rs:1-140](../../src-tauri/src/device.rs#L1-L140)
- [device.rs:140-260](../../src-tauri/src/device.rs#L140-L260)
- [device.rs:260-456](../../src-tauri/src/device.rs#L260-L456)

## 自带运行层：四档 Java 与两种包形状

`src-tauri/src/android_runtime.rs` 管的是「APK 自己带一份 JDK，dlopen 起来当进程内 JVM」。索引在
`server/distribution-site/download/runtimes/android/aurora-android-jre-index.json`，现在有四档、每档双 ABI：

| Java | 来源 | 包内布局 | 说明 |
| --- | --- | --- | --- |
| 25 / 21 / 17 | Termux openjdk 重打包（`scripts/jre-pack.py`） | `java/lib/server/libjvm.so` + 兄弟目录 `libs/` | RUNPATH 改成 `$ORIGIN`，`libs/` 里是 `libz.so.1` / `libc++_shared.so` / `libandroid-spawn.so` |
| 8 | Amethyst 一线的 bionic OpenJDK 8 移植（`scripts/jre8-pack.py`） | `java/lib/<OS_ARCH>/{server,client}/libjvm.so` + `java/lib/<OS_ARCH>/jli/libjli.so` + `java/lib/rt.jar` | 没有 `libs/`，也没有 jimage；boot class path 全靠 `rt.jar` |

### 为什么 8 不拍平成 Termux 那种形状

HotSpot 8 用 `os::get_library_location()` 从 libjvm.so **自己的路径**反推 `java.home`，再按
`<java.home>/lib/<OS_ARCH>/` 去找 `libjava.so`、`libverify.so` 这些启动期原生库。把目录挪平确实能少改一处
App 代码，但换来的是一个只在真机上才暴露的「JVM 起来了、一半原生库找不到」的坑，所以选择让 App 侧去找布局。
同理，32 位那档 JDK 的 `release` 写的是 `OS_ARCH="aarch32"`，而我们的索引按安卓 ABI 写 `arm`——
`os_arch_matches()` 必须认这两个写法是同一档，否则 armv7 的 Java 8 包会被判成「架构不符」。

### 找库的三张表

- `JVM_LIB_CANDIDATES`：顺序是 `lib/server` → `lib/aarch64/{server,client}` → `lib/aarch32/{client,server}`。
  两种形状同时存在时吃扁平那份，这样 17/21/25 的老路径一字不变；找不到就把查过的位置逐个吐进错误里，
  因为「文件在、只是目录差一层」和「这颗库根本没进包」是两条不同的下一步。
- `NATIVE_DIRS × NATIVE_SUBDIRS`：给 `libjava.so` / `libjli.so` 用，覆盖 `lib`、`lib/aarch64`、`lib/aarch32`
  各自再乘 `{"", jli, server, client}`，回执里同样列出查过哪些路径。
- `BOOT_JARS`：只有当 `lib/server/libjvm.so` 不存在（也就是 vendor 形状）时才要求 `lib/rt.jar`。

`verify_layout()` 里 `libs/{libz.so.1, libandroid-spawn.so, libc++_shared.so}` 那三条也改成**只在真有兄弟 `libs/`
目录时**才检查——Java 8 那档没有这个目录，按老口径它永远过不了闸门。`LD_LIBRARY_PATH` 从 `<java.home>/lib` 打头，
再拼 jvm 所在目录、`libjava.so` 所在目录和 `libs/`；`java_home_to_libs()` 同样把 `<java.home>/lib` 列在第一个位置，
不再当唯一入口。

### 打包闸门是纯字节的三道

`scripts/jre8-pack.py` 不依赖 readelf，所以能在任何一台机器上跑，判不过就直接失败退出：

1. ELF 类与 `e_machine`（`ELFCLASS64`+183 / `ELFCLASS32`+40）；
2. **从 PT_DYNAMIC 真解析出来的 DT_NEEDED 名单**里不许出现 glibc 那一套带 ABI 号的 soname
   （`libc.so.6` / `libpthread.so.0` / `librt.so.1` / `ld-linux-*`…），且必须有 bionic 的裸 `libc.so`；
   解析不出依赖表就失败，不放行看不清的包；
3. `bin/java` 的 PT_INTERP 必须是 `/system/bin/linker` 或 `/system/bin/linker64`。

第 2 条是改出来的：最初按整块字节扫子串，结果 `lib/aarch64/server/libjvm.so` 被报成「有 glibc 痕迹
`librt.so.1`」，而 `readelf -d` 显示它压根没依赖那颗库——那串只是代码里条件 `dlopen` 用的字符串常量。
`/system/bin/linker64\x00` 这种前缀关系也一样：`/system/bin/linker` 是它的子串，判据要按整条字符串比。
另外这批产物是对着 AOSP bionic 编的、不是 NDK，所以包里**没有 `.note.android.ident`**，那条不能当判据。

实测两档的依赖并集都是同 13 个裸 soname：`libc.so libdl.so libm.so libjvm.so libjava.so libjli.so
libverify.so libnet.so libnio.so libawt.so libawt_headless.so libfreetype.so libtinyiconv.so`，
`GLIBC_*` 符号版本节点为零。

### 「安装运行层」按实例要求挑档，而不是一律最新

`install()` 以前拿的是 `pick_entry(..., required = 0)`，也就是「有最新的就下最新的」——所以 1.12.2 的实例
点这个按钮会白下 60 MiB 的 Java 25。现在命令多一个可选 `instance_id`：Rust 侧用
`required_java_from_versions()` 读该实例版本 JSON 的 `javaVersion.majorVersion`，沿 `inheritsFrom` 往上找
（加载器那条常常不重复写这个字段），再交给 `pick_entry_for()`；读不出来返回 0，退回老行为。
为什么不建 `LaunchContext`：这个按钮的意义就是「在启动之前把对的运行层装上」，而上下文会顺带做账号、资源、
natives 那一整套准备，装个 JRE 不该依赖它们。

### Java 8 到位不等于 1.12.2 能跑

那一代的窗口与输入层是 LWJGL 2 自带的。按 MC 自己的版本 JSON 把 `natives-linux` 拉下来解析：
`liblwjgl64.so` 的 DT_NEEDED 是 `libc.so.6 libm.so.6 libpthread.so.0 libX11.so.6 libXext.so.6 libXcursor.so.1
libXrandr.so.2 libXxf86vm.so.1 libjawt.so`，`libopenal64.so` 再加 `librt.so.1 libdl.so.2`，
`libjinput-linux64.so` 要 `libc.so.6`，`libfliteWrapper.so` 连的是 `libasound.so.2`；而且这几颗的 ELF 头
实测 `e_machine=62/3`——只有 x86 与 x86_64。所以 1.7.10–1.12.2 这条线卡的是原生层，不是 JVM；
Java 8 运行层目前只有静态闸门与分发回执，**没有真机画面**。

## 渲染档位预设

这部分是 Android 进程内启动链新加入的一环：在 JVM 启动前，根据 JAR 清单推导窗口后端、按 ABI 求出一套可用的 Mesa / ANGLE / GL4ES 渲染后端，把环境变数和 `-Dorg.lwjgl.*.libname` 属性下发给 Java。

### 设计原则：表不是移植代码

`android_renderer` 模块被刻意写成“数据表，不是移植代码”。上游（FCL / Zalith / Amethyst）的做法是“换渲染后端 = 换一组 `-Dorg.lwjgl.*.libname` 属性 + 一组环境变量 + 一个能被 dlopen 到的 `.so`，游戏本体一个字节都不改”，这套约定可以直接复用。本仓库维护 MIT，而上游是 GPL-3.0 / LGPL-3.0，所以共享的只有协议事实：LWJGL 的配置属性名、Mesa 的 `MESA_*` / `GALLIUM_DRIVER`、ANGLE 的 `libEGL_angle.so` 这类 soname 和清单路径。

表中每一个 soname 都是实测出来的，来源是 Termux main 的 `mesa 26.3.3`、`libglvnd 1.7.1`、`angle-android 2.1.24923`、`mesa-vulkan-icd-*`、`vulkan-loader-android 30`、`openal-soft 1.25.2` 这几个 deb 的文件清单，不是照抄别家的字符串。

### 窗口后端来自版本 JAR 清单

`WindowBackend` 只有两档：GLFW 与 SDL。判据来自实测的版本 JSON —— 26.3-snapshot-3 及以前列的是 `org.lwjgl:lwjgl-glfw`，MC 26.4 起换成 `org.lwjgl:lwjgl-sdl`。注意这不是对 GPU 能力的判断：窗口层换家才是真正的停步点。两个名字都认不出时按覆盖面更广的 GLFW 处理，猜错的代价只是多报一次“缺 SDL”。

| 入口片段 | 判定结果 |
| --- | --- |
| `lwjgl-sdl` / `lwjgl3-sdl` | `Sdl` |
| `lwjgl-glfw` | `Glfw` |
| 均未出现 | `Glfw`（兜底，代价是可能多出“缺 SDL”告警） |

这一点非常重要：26.4+ 上 `WindowBackend::Sdl` 会让任何一档都因为 `sdl_ready == false` 而被拒绝，此时 `select` 返回 `None`，调用方会把“探了几档、各缺几项”原样贴给用户，而不是用一个默认档位掩盖真实的限制。

### 六个档位的含义与取舍

| id | label | gl | egl | needs 要点 | sdl_ready | desktop_gl | 使用场景 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| zink | Mesa Zink（桌面 GL→Vulkan，走 glvnd 分发） | `libGL.so` | `libEGL.so` | glvnd dispatch、GLX、EGL_mesa、`zink_dri.so`、`50_mesa.json` | false | true | 有 Mesa/Zink 的设备首选，可随仓库分发 |
| turnip | Mesa Zink + Turnip（高通 Adreno 的 Vulkan ICD） | `libGL.so` | `libEGL.so` | zink 全套 + `libvulkan.so` + `libvulkan_freedreno.so` + freedreno ICD 清单 | false | true | 高通 Adreno，仅 64 位验证过 |
| llvmpipe | Mesa Zink + lavapipe（CPU 兜底） | `libGL.so` | `libEGL.so` | zink 全套 + `libvulkan_lvp.so` + lvp ICD 清单 | false | true | 无 GPU 加速时只够验证渲染链通不通 |
| angle | ANGLE（GLES-on-Vulkan，仅覆盖 opengles 绑定） | 空 | `libEGL_angle.so` | `libEGL_angle.so` + `libGLESv2_angle.so` | false | false | 单用不够，需搭配 GL4ES / MobileGlues 之类的翻译层 |
| system-gles | 系统 GLES 直通（不装翻译层） | 空 | 空 | 无 | false | false | 什么都不覆盖，纯粹为了让启动日志把缺哪个符号报清楚 |
| gl4es | GL4ES（桌面 GL→GLES 翻译层，本仓库自编） | `libGL.so.1` | 空 | `lib/libGL.so.1` | false | true | 由 `scripts/gl4es-pack.sh` 编好，启动前作为运行时组件包取到运行层 `renderer/lib/` |

注意这几条边界：

- GL4ES 在 Termux main 里确实没有包，仓库也不分发别家编译产物（FCL 那颗 `NG-GL4ES-release.aar` 一次都没用）——但这一档已经不需要用户自备：上游 `ptitSeb/gl4es` 是 **MIT**（本仓库先前写它是 GPL，错了），`scripts/gl4es-pack.sh` 从上游提交 `afa2a34` 自己为 bionic 编，产物 `libGL.so.1` 连同上游 LICENSE 原文打成 `aurora-gl4es-<abi>.zip`，与 natives 同一套逐颗 sha256 校验后落到运行层 `renderer/lib/`。Mesa 那三档仍然要 一个 X11/Wayland 显示服务：测试机装了 Termux:X11，所以那三档在那台机上不是够不着，但走它们等于把游戏窗口交给 X server（要 `DISPLAY`、要 X 服务在跑），和 SDL/GLFW 那块 Android Surface 是两个屏幕，这条路一次都没验过——第一档排 gl4es 就是因为它是直接画在窗口面上的翻译层。
- Angle 只提供 GLES 层，而 MC 桌面版要的是 `org.lwjgl.opengl`（桌面 GL 入口点），所以这一档单独用不起来。
- `system-gles` 的 `needs` 为空，因此 `usable` 恒为 true——它的价值是让游戏自己报缺哪个符号。
- 现在没有任何一档标记 `sdl_ready`，所以 26.4+ 下 `pick(backend=Sdl)` 一定返回 `None`；这是行为上的真实边界。
- `desktop_gl` 是真机量出来的位：这颗 GPU 的驱动在 EGL 上请求桌面 GL 3.3 core 直接回 `EGL_BAD_ATTRIBUTE`（test11 真机原文），ANGLE 与系统 GLES 都只发 ES，所以只有 glvnd+Mesa（zink / turnip / llvmpipe）和 gl4es 这类翻译层算“给得了桌面 GL”。

### 26.2 及以前的闸门：glfw 与桌面 GL 缺一不可

`WindowBackend::Glfw` 只代表“版本 JSON 没把窗口层换成 SDL”，不代表这一代进得去游戏。真要跑，两样东西缺一不可，`android_boot` 在起 JVM 之前逐个 dlopen 探一遍，缺哪样当场说哪样：

- **窗口层**：Java 侧 `org.lwjgl.glfw.GLFW` 要 dlopen 到 `mapLibraryName("glfw")`。`glfw_candidates` 的搜索顺序是裸 soname（`libglfw.so`、`libglfw.so.3`）在最前，再逐个拼 natives 目录与渲染档位命中的 `lib/`；一律用 `/` 拼接，这些串最终交给设备侧的 linker，不是主机的 `Path`。探到才下发 `org.lwjgl.glfw.libname`，值是**真正 dlopen 成功的那一个**，不是候选表里的第一个——`libname` 吃绝对路径是核对过 LWJGL 的 `Configuration` 分支的。
- **桌面 GL**：上表那一列 `desktop_gl`。只有 glfw 而档位只发 GLES 时，补上文件也照样建不出上下文，所以这一样单独报，不并进“缺 glfw”。

两样都缺时 `glfw_gate` 回 `Missing`，启动链把原因原样贴回界面（`stage = "窗口层"`）并收工，不再让游戏自己抛一份看不懂的 `UnsatisfiedLinkError` 崩溃报告。LWJGL 2 那一代（1.7.10 – 1.12.2）自带窗口层、压根不提 glfw，所以 `jars_reference_glfw` 把它们排除在 **glfw** 这道闸门之外——但那一代不是没有门：`WindowBackend::Lwjgl2` 走 `lwjgl2_gate`，探的是 `liblwjgl.so` / `liblwjgl64.so` 这一颗还没产出的自制窗口层库，加同一个桌面 GL 位，缺哪样照样把查过的位置逐个吐出来。`from_jars` 的兜底方向是 GLFW，所以 LWJGL 2 要按版本 JSON 里的 LWJGL 2 坐标单独认出来，不认一次就是把那一代当成 26.x。

这一段是有单测钉住的（`glfw_gate_lists_every_path_it_probed` 等四项，主机上 `cargo test --offline --lib` 直接跑）：拒绝的措辞必须把查过的位置逐个吐出来，因为“文件明明在，只是名字差一点”和“这台机器根本没装”在真机上是两条不同的下一步。

### 求解链路：prefix → locate → resolve → evaluate → pick

```mermaid
flowchart LR
    A["from_jars(classpath)"] --> B["WindowBackend"]
    B --> C["prefix_roots(store, termux_prefix)"]
    C --> D["evaluate(PROFILES, abi)"]
    D --> E{"forced != auto?"}
    E -->|是| F["按 id 精确匹配（即使不可用也要返回）"]
    E -->|否| G["筛选 usable 且满足窗口层需求的第一档"]
    G --> H{"能找到?"}
    H -->|是| I["Selection{chosen, summary 行}"]
    H -->|否| J["summary 列出每档缺几项"]
```

`prefix_roots` 的顺序是经过刻意安排的：`store/renderer` 排在前头，Termux `$PREFIX` 排在后面。理由很简单——`libGL.so` 谁在前面就用谁，随运行层一起分发的那份版本可控，不该被机器上任意一份 Termux mesa 顶掉。当 store 为空时不会往列表里塞空路径，只剩一条 Termux 前缀。

`locate` 对每个 `needs` 模板做 `{abi}` 展开后再逐目录查找，命中时记住的是**根目录**而不是命中的文件本身——因为 `{prefix}` 要被展开成根目录，如果把文件路径当成 prefix 会拼出类似 `.../lib/libGL.so/lib/dri` 的畸形路径。模板中的 `{prefix}` 与 `{abi}` 都在 `expand` 里做一次替换，确保 `GLIBGL_DRIVERS_PATH` 指向的是正确的 driver 目录而非上层目录。

`resolve` 依次做三件事：遍历 `needs` 记录命中与缺失、单独查 `org.lwjgl.opengl.libname` 与 `org.lwjgl.egl.libname` 对应的 `lib/<soname>`（空串跳过）、最后按 `hit_root → roots.first() → "/"` 的顺序推演出 env 与 props 用到的根。只要 `missing` 非空就说明该档不可用，note 里会带上“缺 N 项：xxx”的明细。

`evaluate` 把所有 Profile 解出来并按 `!usable` 排序——可用的排前面，彼此之间保持表内优先级顺序。这正是“列表顺序就是回退顺序”的统一写法。

`pick` 接受一个 `forced` 参数：`auto` 等价于“表里第一个可用且能顶住这个窗口后端的”，指定 id 时**即使不可用也会返回**，这是为了让用户手工选择的档位仍然能拿到详细的失败原因。

### 命中前后的传播链路

`boot_android` 里的顺序决定了“什么东西在 JVM 启动之前就已经落地”：

1. 从 `plan.required_java` 挑运行层：`26.4.1 要 Java 25，老版本要 21，两份可以并存`。
2. 用 `runtime_root(app) + abi` 求 `renderer`；abi 拿不到（比如 x86 手机）直接 `None`，调用方在消息里补一句“本机架构不是 aarch64/arm，没有对应的渲染预设”。
3. 取 `chosen`：`selected.chosen` 为 None 时整块 env/props 都不会下发。
4. 先填充 `extra_dirs`：ABI 合法时取 `system_dirs(abi)`，再把命中项 `.so` 所在目录追加进去——Termux 形状下的 `<prefix>/lib` 要进 `java.library.path`，Mesa 兄弟依赖（`libgallium-*.so` 那一堆）正是靠 linker 在同一目录里找到的。
5. 算 `sys_props` 清单：**纯字符串逻辑，主机上就能测**；JNI 那侧只负责逐条 `setProperty`。固定下发的有三条——`org.lwjgl.librarypath` 指向 `plan.natives_dir`、`java.library.path` 用 `library_path(plan.natives_dir, &extra_dirs)` 拼装、`org.lwjgl.util.Debug=true`；随后把 `chosen.props` 合并进去。
6. 记录 `renderer_note`：“命中那一档的来路”或“本机架构不是 aarch64/arm，没有对应的渲染预设”。
7. **把命中详情拼进 `out.detail`，不挤进度卡片那行**。
8. `ensure_jvm`、解压 natives、比较 Java 主版本。
9. 把工作闭包交给 `android_gl::boot_on_surface`，成功后把阶段文本追加到 `detail` 末尾。

注释给出了为什么必须在起 JVM 之前就设好的理由：Mesa 那些变量是运行时 `getenv` 的，等 Java 侧跑起来再设就晚了；`LD_LIBRARY_PATH` 更特殊——linker 在进程启动时就缓存过了，运行期改了没用，所以库的位置只能走 `-D` 属性，见 `android_runtime` 模块头。

`system_dirs(abi)` 追加的是系统分区里那批图形库所在的目录。`java.library.path` 只管 `System.loadLibrary` 找得到 `liblwjgl.so` 这一层，Mesa / ANGLE 自己的兄弟依赖（`libGL.so` 拉 `libgallium-*.so`）走的是 linker，所以把 `/system` 与 `/vendor` 的库目录连同 `egl` 子目录一起递过去。按 ABI 分是因为 32 位机器的系统库在 `/system/lib`，写 `lib64` 等于没加：`aarch64` 追加 `/system/lib64`、`/vendor/lib64`、`/system/lib64/egl`，其它 ABI 追加 `/system/lib`、`/vendor/lib`、`/system/lib/egl`。不按 SDK 分档，因为目录不存在时 linker 直接跳过，多带几条没有代价。

`library_path(store, extra)` 的作用是**追加而不是替换**：Termux 的 `$PREFIX/lib` 和系统目录都得在里面，覆盖写法会让 Mesa 找不到自己的 `libgallium`。结果先放 store，再 extend extra，最后 `dedup` 去重并按 `:` 连接——linker 是按顺序找第一个的，所以顺序同样重要。

### 缺项写实例日志的行为

`BootAttempt.stage` 只有在计划阶段、classpath 为空、Java Home 找不到、`ensure_jvm` 失败和 Surface 起不来时才会更新。命中渲染档位后的行为是：

- `message` 里带上“已排队：classpath …、游戏参数 …、mainClass …；运行时 Java X 低于 Y……；Mesa 渲染档位……”一段；
- `out.detail` 里追加“{} 渲染档位 {label}：{note}”，其中 note 来自 `Resolution.note`，即“备注｜缺 N 项：xxx”或原版备注；
- Surface 成功时，又把六阶段的阶段文本以空格拼接追加进 `detail`。

这意味着**“本机架构没有对应预设”“这一档缺哪几项”“六阶段每条属性都打 ✓ 还是 ✗”**全部落在 `detail`（实例日志）里，不会污染进度卡片那行提示。上游看的是“这档能到哪个版本、在这台机器上差什么”，属于值得留着回看的诊断信息。

```mermaid
flowchart TD
    Plan["AndroidPlan<br/>plan.required_java"] --> Rm["installed_java_home(required_java)"]
    Rm --> Be["WindowBackend.from_jars(classpath + missing_natives)"]
    Be --> Sel["select(root, abi, backend)"]
    Sel --> Hit{"chosen 非空?"}
    Hit -->|"是"| Env["set_env(key,val) × 命中档 env"]
    Env --> Extra["extra_dirs += system_dirs(abi) + found(.so) 父目录"]
    Extra --> Props["sys_props += org.lwjgl.librarypath / java.library.path / Debug"]
    Props --> MoreProps["合并 chosen.props（org.lwjgl.*.libname 等）"]
    MoreProps --> Detail["out.detail 追加「渲染档位 label」+ note"]
    Detail --> Boot["ensure_jvm → unpack_android_natives"]
    Boot --> Surface["boot_on_surface(六阶段闭包)"]
    Surface --> Ok["ok=true，阶段文本追加 detail"]
    Hit -->|"否"| Note["renderer_note 写进 message：无对应预设"]
    Note --> Boot
```

**图表来源**

- [android_boot.rs:120-220](../../src-tauri/src/android_boot.rs#L120-L220)
- [android_renderer.rs:260-430](../../src-tauri/src/android_renderer.rs#L260-L430)
- [android_renderer.rs:396-424](../../src-tauri/src/android_renderer.rs#L396-L424)

**章节来源**

- [android_renderer.rs:1-30](../../src-tauri/src/android_renderer.rs#L1-L30)
- [android_renderer.rs:30-190](../../src-tauri/src/android_renderer.rs#L30-L190)
- [android_renderer.rs:190-430](../../src-tauri/src/android_renderer.rs#L190-L430)
- [android_renderer.rs:396-424](../../src-tauri/src/android_renderer.rs#L396-L424)
- [android_renderer.rs:600-664](../../src-tauri/src/android_renderer.rs#L600-L664)

## 架构总览

下图展示一次完整的 Android 自检到进程内启动的时序。注意命令调用是异步落库式的：排队的结果不能通过 `attempt` 的直接返回值获取，必须由前端读取上次结果。

```mermaid
sequenceDiagram
    participant UI as "Tauri 命令"
    participant Boot as "android_boot"
    participant Runtime as "android_runtime"
    participant Renderer as "android_renderer"
    participant GL as "android_gl"
    participant Jvm as "JVM 线程"
    participant Stage as "反射启动六阶段"

    UI->>Boot: attempt(app, ctx)
    Boot->>Runtime: 推导 AndroidPlan
    alt 非 Android
        Boot-->>UI: 只带回计划
    else Android
        Boot->>Runtime: installed_java_home(required_java)
        Runtime-->>Boot: javaHome
        Boot->>Renderer: from_jars(classpath + missing_natives)
        Renderer-->>Boot: WindowBackend
        Boot->>Runtime: runtime_root + abi
        Boot->>Renderer: select(root, abi, backend)
        Renderer-->>Boot: Selection{chosen?, line}
        Boot->>Boot: set_env + sys_props 提前注入
        Boot->>Runtime: ensure_jvm(javaHome)
        Runtime-->>Boot: 已有或新建 JVM
        Boot->>GL: boot_on_surface(任务闭包)
        Note over GL,Jvm: 等待 EGL 已 current 的表面线程
        GL->>Jvm: 在该线程执行任务闭包
        Jvm->>Stage: attach_current_thread
        Stage->>Jvm: setProperty
        Stage->>Jvm: URLClassLoader.newInstance
        Stage->>Jvm: Class.forName(mainClass)
        Stage->>Jvm: getMethod main
        Stage->>Jvm: invoke(Object, String[])
        Stage-->>Jvm: 阶段描述字符串
        Jvm-->>GL: 阶段描述
        GL-->>Boot: last_result()
        Boot-->>UI: ok + stage + message + detail
    end
```

**图表来源**

- [android_boot.rs:80-220](../../src-tauri/src/android_boot.rs#L80-L220)
- [android_gl.rs:300-370](../../src-tauri/src/android_gl.rs#L300-L370)
- [android_renderer.rs:260-395](../../src-tauri/src/android_renderer.rs#L260-L395)

**章节来源**

- [android_boot.rs:80-220](../../src-tauri/src/android_boot.rs#L80-L220)
- [android_gl.rs:300-370](../../src-tauri/src/android_gl.rs#L300-L370)
- [lib.rs:7009-7040](../../src-tauri/src/lib.rs#L7009-L7040)

## 详细组件分析

### AndroidBoot：计划、运行层、渲染档与表面线程交接

`AndroidBoot` 并不是单纯地把 Java 程序启动起来，而是把问题拆解为“有没有计划”“能不能找到 JVM”“Surface 能不能 current”“反射链哪一段断了”。

它的判断顺序是：

1. 生成 `AndroidPlan`。
2. 拼装类路径，把客户端 jar 前置。
3. 检测缺失 jar 数量并给出补装提示。
4. 桌面端立即返回，避免误解进程内链在任何平台上都有同样含义。
5. Android 端确定 Java Home——`required_java` 决定用哪一份自带运行层（26.4.1 要 Java 25，老版本要 21，两份可以并存）。
6. 从 jar 集合推导窗口后端，再根据 abi 选择渲染预设。
7. 提前设置环境变量与系统属性——`org.lwjgl.librarypath`、`java.library.path` 与 `org.lwjgl.util.Debug=true` 之外，还有 `chosen.props` 透传的 `-Dorg.lwjgl.*.libname` 等。
8. 确保 JVM，并记录 `running_java`。
9. 解压原生文件。
10. 比较实际运行的主版本号与要求版本。
11. 把工作闭包交给 `android_gl::boot_on_surface`。
12. 成功后把阶段文本追加进 `detail`。

值得注意的是，`plan.notes` 会被合并进 `out.detail`；natives 解压失败不会中断整条流程，只会作为补充说明出现。这说明“natives 不全”和“反射链失败”在本实现中被视为可以共存的缺陷。而“命中这一档的来路和缺项”也是同样的做法——不进进度卡片，只留在实例日志里方便回看。

**章节来源**

- [android_boot.rs:80-220](../../src-tauri/src/android_boot.rs#L80-L220)
- [android_boot.rs:225-245](../../src-tauri/src/android_boot.rs#L225-L245)

### AndroidGL：EGL 探测与工作队列

`android_gl` 是一个极小却敏感的 native 边界。它有意不用 `khronos-egl` 与 `gl` 高层 crate，只在离线构建、NDK 兼容性和运行时失败语义之间做取舍。

#### 不再静态链接 libGLESv3.so

文档中的原始表述是“不需要额外链 `libGLESv3`”，源码注释进一步说明了动机：GLES 3 才有的入口点一律用 `eglGetProcAddress` 现取，这样 GLES 2.0-only 的机器（系统里没有 `libGLESv3.so`）也不会连库都装不上。NDK stub 里 `glGetStringi` 只在 `libGLESv3.so`，如果写死一条 DT_NEEDED，在不支持的机器上是 `System.loadLibrary` 直接失败、整个启动器一个字节都起不来，而不是“少一个探测信息”。因此 `gl_get_stringi()` 通过 `eglGetProcAddress(b"glGetStringi\0")` 动态取，取不到就返回 None——部分驱动甚至对不认识的函数名回一个会置 `GL_INVALID_ENUM` 的桩，调用方还得靠错误位判断。

#### 双路径扩展枚举

`gl_extension_count()` 现在的行为是：先用 `eglGetIntegerv(GL_NUM_EXTENSIONS, ...)` 取数量，出错位就清空；能取到 `glGetStringi` 就按索引枚举最多 8192 项，且必须真的列出过条目才算走通索引路径；回退到 `GL_EXTENSIONS` 的空格分隔字符串统计，并把 `"—"` 过滤掉。之所以不把 `glGetStringi` 写成编译期链接，就是因为 GLES 2-only 设备上静态 DT_NEEDED 会让 `System.loadLibrary` 失败。

#### EGL 候选策略

配置选择从“资源最高”逐步退到“完全不指定 API”。五档分别是 ES3 + D24 + S8、ES3 + D16、ES3 + RGB565、ES2 + RGB565 和最后一条去掉 `RENDERABLE_TYPE` 的兜底项。只有当 `eglChooseConfig` 成功、返回 config 数量不为零且 config 指针非空时才接受。返回成功但 `num_config = 0` 的情况被单列为“无匹配”，用于区分“驱动拒绝 token”和“真的没有这个配置”。

#### 三帧测试

探测帧序列依次用 `(0.10, 0.72, 0.55)`、`(0.94, 0.55, 0.13)`、`(0.20, 0.42, 0.92)` 清屏并 swap，中间间隔 700 ms。这样截图既能看出画没画，又能确认缓冲交换是否真的提交到屏幕。成功交换帧数和 swap 失败次数都会进入最终报告。

```mermaid
flowchart TD
    Init["eglGetDisplay<br/>+ eglInitialize"] --> Bind["eglBindAPI<br/>OPENGL_ES_API"]
    Bind --> Choose{"eglChooseConfig"}
    Choose -->|成功| Ctx["eglCreateContext"]
    Choose -->|失败| Reject["记录标签与 egl 错误"]
    Reject --> Next["尝试下一个候选"]
    Next --> Choose
    Choose -->|全部失败| ReportFail["报告 eglChooseConfig 全部都不行"]
    Ctx --> Surface["eglCreateWindowSurface"]
    Surface -->|失败| MakeFail["报告 eglCreateWindowSurface"]
    Surface --> Current["eglMakeCurrent"]
    Current -->|失败| MakeCurrentFail["报告 eglMakeCurrent"]
    Current --> Job{"是否有排队任务"}
    Job -->|有| RunJob["同步执行六阶段反射启动"]
    RunJob --> Cleanup["清除上下文、销毁 Surface 和 Display"]
    Job -->|无| Frames["绘制三帧并统计 swap 结果"]
    Frames --> WriteReport["写入 REPORT"]
    WriteReport --> Cleanup
```

**图表来源**

- [android_gl.rs:400-620](../../src-tauri/src/android_gl.rs#L400-L620)

**章节来源**

- [android_gl.rs:1-30](../../src-tauri/src/android_gl.rs#L1-L30)
- [android_gl.rs:230-300](../../src-tauri/src/android_gl.rs#L230-L300)
- [android_gl.rs:300-420](../../src-tauri/src/android_gl.rs#L300-L420)
- [android_gl.rs:420-624](../../src-tauri/src/android_gl.rs#L420-L624)
- [android_gl.rs:624-683](../../src-tauri/src/android_gl.rs#L624-L683)

### Handoff：MRPack 交付三条路

`share_file` 的逻辑需要根据 MIUI 等平台差异区分三种结果：

| 探测结果 | 含义 | 用户可见行为 |
| --- | --- | --- |
| Found | 至少一个 mimeType 有可用活动 | 弹出系统选择器，并把包写进下载目录备用 |
| Empty | 三种 mimeType 都确定返回 0 | 说明运行层尚未安装，返回“无人接手”消息 |
| Broken | 探测过程抛异常 | 直接把原始 ACTION_VIEW 交给系统，由框架反馈 `ActivityNotFoundException` 或真实列表 |

`package_manager` 的两个来源也必须都覆盖：部分 ROM 的 `getPackageManager()` 会直接抛 `NoSuchMethodError`，此时必须退到 `getSystemService("package")`。因此第一个错误的完整信息要保留，而不能因为捕获了异常就丢弃。

resolver_count 的零值具有特殊含义：Android 11+ 包可见性机制会严格按 `<queries>` 过滤，所以 `gen/android` 清单里的 `.mrpack` MIME 注册直接决定了这次计数是否可信。

 chooser 和直接 startActivity 的区别也要讲清楚：chooser 来自应用自己构造的系统选择面板，而直接 startActivity 失败时的诊断更强，因为它走的是框架自己的验证。

**章节来源**

- [handoff.rs:180-360](../../src-tauri/src/handoff.rs#L180-L360)
- [handoff.rs:360-620](../../src-tauri/src/handoff.rs#L360-L620)

### DeviceProbe：执行能力与链接能力分离

设备探针的最大价值是把两类容易混淆的系统限制拆开：

| 探针 | 验证内容 | 失败常见语义 |
| --- | --- | --- |
| exec_probe | 应用私有目录可写、可 chmod、可 exec | SELinux / W^X 禁止、解释器缺如、ELF 格式不可直接执行 |
| dlopen_probe | 应用私有目录中的共享库能被 linker 打开并可取符号 | link 放行规则不同、`RTLD_*` 标志位随位数变化 |
| api_level | 设备 Android 版本 | 影响 MediaStore 路径与权限判断 |
| gpu_hint | SoC / GPU 型号 | 决定 GL4ES 或 ANGLE 相关预处理 |
| ram_total_mib | `/proc/meminfo` 的 `MemTotal` | 不存在时退化为 0 |

`dlopen_now_global` 与 `dlopen_now_local` 暴露的是按指针宽度推导出的 flag，测试明确要求 32 位全局标志不应携带 LP64 的 `0x100`，否则 bionic 会报 “invalid flags to dlopen”。

**章节来源**

- [device.rs:1-160](../../src-tauri/src/device.rs#L1-L160)
- [device.rs:160-260](../../src-tauri/src/device.rs#L160-L260)
- [device.rs:320-456](../../src-tauri/src/device.rs#L320-L456)

### Picker：Android 上的隐式降级

picker 的三个读取函数和一个写入函数，在 Android 上都返回空容器，不会向界面抛异常也不会返回虚假路径。

这种设计的副作用很明显：任何依赖 picker 返回值继续处理本地文件的入口，都必须在 Android 上另有实现。对于文件导入而言，安卓侧应改用系统选择器并接收字节数据流，而不是沿用桌面端的 `PathBuf` 语义。

```mermaid
flowchart LR
    Call["pick_file<br/>pick_files<br/>pick_folder<br/>save_file"] --> Target{"target_os == android?"}
    Target -->|"否"| RFD["rfd::FileDialog"]
    RFD --> ResultDesktop["返回真实路径"]
    Target -->|"是"| Drop["丢弃 title 与 extensions"]
    Drop --> ResultAndroid["返回 None 或空 Vec"]
```

**图表来源**

- [picker.rs:1-72](../../src-tauri/src/picker.rs#L1-L72)

**章节来源**

- [picker.rs:1-72](../../src-tauri/src/picker.rs#L1-L72)

## 依赖关系分析

六个模块形成一条清晰的前后依赖链：

```mermaid
graph LR
    Picker["picker.rs"] --> Tauri["Tauri 上层调用"]
    Device["device.rs"] --> Tauri
    Handoff["handoff.rs"] --> Tauri
    Boot["android_boot.rs"] --> Plan["launch::AndroidPlan"]
    Boot --> Runtime["android_runtime"]
    Boot --> GL["android_gl.rs"]
    Boot --> Renderer["android_renderer.rs"]
    Renderer --> Path["std::path"]
    GL --> JNI["jni + android ndk"]
    Handoff --> JNI
    Handoff --> NdkCtx["ndk_context"]
    Boot --> JNI
    Device --> JNI
    Device --> NdkCtx
```

**图表来源**

- [android_boot.rs:1-220](../../src-tauri/src/android_boot.rs#L1-L220)
- [android_gl.rs:1-35](../../src-tauri/src/android_gl.rs#L1-L35)
- [android_renderer.rs:1-30](../../src-tauri/src/android_renderer.rs#L1-L30)
- [handoff.rs:1-100](../../src-tauri/src/handoff.rs#L1-L100)
- [picker.rs:1-20](../../src-tauri/src/picker.rs#L1-L20)
- [device.rs:1-40](../../src-tauri/src/device.rs#L1-L40)
- [lib.rs:1-25](../../src-tauri/src/lib.rs#L1-L25)

依赖要点：

- `android_boot` 同时依赖计划生成、JVM 生命周期、`android_renderer` 与 surface 线程。它是本主题中最靠上层的协调者。
- `android_renderer` 是纯数据表，只有 std::path 一个依赖，所有真正碰文件系统的逻辑都集中在 `resolve` / `evaluate` / `select` 三个函数里，方便单元测试在主机上跑通（tests 用 `temp` 目录 + 写 ELf 体验证）。
- `android_gl` 是 pure native 层，仅依赖 NDK 与 jni，不需要 Java 类完成 EGL 探测，但需要 `boot_on_surface` 的工作队列才能衔接进程内 JVM。
- `handoff` 与 device 都需要 `ndk_context` 提供的 JavaVM 和 Application Context，但它们访问时机早于大部分 Java 初始化。
- `handoff` 与 device 都复用 `take_exception` 风格处理 Java 异常，防止异常挂住后续 JNI 调用。
- `picker` 与这些模块耦合很弱，只在输入选型处产生行为差异。
- `lib.rs` 在第 3~5 行把 `android_renderer` 与 `android_runtime` 同时 mod 进来，并向上暴露 `android_runtime_status` / `android_runtime_install` / `android_runtime_selftest`、`android_gl_probe` / `android_gl_status` 等命令。

**章节来源**

- [android_boot.rs:1-60](../../src-tauri/src/android_boot.rs#L1-L60)
- [lib.rs:1-25](../../src-tauri/src/lib.rs#L1-L25)
- [lib.rs:7009-7040](../../src-tauri/src/lib.rs#L7009-L7040)
- [handoff.rs:180-210](../../src-tauri/src/handoff.rs#L180-L210)
- [device.rs:200-260](../../src-tauri/src/device.rs#L200-L260)
- [android_renderer.rs:600-664](../../src-tauri/src/android_renderer.rs#L600-L664)

## 性能与风险

这段代码的性能特征来自 Android 平台的固有约束，而不是单纯的算法复杂度：

| 关注点 | 现状 | 建议 |
| --- | --- | --- |
| 渲染档位求解 | `evaluate` 最多遍历 6 个 profile，每个 profile 的 `needs` 走文件系统 exists 检查，常数级开销 | 每次自检做一次足够，无需缓存 |
| prefix_roots 去重 | `roots.dedup()` 保证同一份 Termux prefix 不重复参与查找 | 无额外成本 |
| `{prefix}/{abi}` 展开 | 只在 `expand` 内做一次 `replace` | 无额外成本 |
| Java 启动链 | `library_path` 对 `parts` 做一次 `dedup` 后 `join(":")` | 已按 linker 顺序拼接 |
| JNI 局部引用表 | 每条 classpath 占约三个局部引用，几十个 jar 约二百个；安卓上 `PushLocalFrame` 不可用 | 保持逐 jar 创建，不要在循环里新增大量临时对象 |
| 类加载 | `URLClassLoader.newInstance` 只一次 | 不应在每次自检时重建 |
| classpath 扫描 | 反射只按名称定位主类 | 首次失败时考虑把 classpath 长度加入日志，便于区分“太慢”和“找不到” |
| 主类反射 | 四步 find_class、array、getMethod、toString | 可考虑缓存主类 Class 与 Method，前提是确保加载器一致 |
| 异常链遍历 | 最多向下剥四层 cause，堆栈只取五条帧 | 已经是合理上限 |
| Surface 线程占用 | `main` 同步运行期间一直持有 | 如需长时间在线，必须改为事件驱动或把控制权交还 Activity 生命周期 |
| 下载目录写入 | 按 512 KiB 分块 | 适合大 mrpack，但不应在 UI 线程中阻塞写入 |
| EGL 候选 | 最多五个配置 | 固定常数级，开销可忽略 |
| 扩展枚举 | 上限 8192 | 多数设备远小于该值，可结合驱动扩展名短名单提前截断 |

安全风险方面尤其值得注意：

1. 把 mrpack 放进 `Download/Aurora` 后，其他应用也可能读到该文件；这是为了让不支持 `content://` 的运行层能选中，属于受控妥协而非绝对隔离。
2. `chmod 755` 只在应用私有缓存目录下执行，且脚本内容是固定的探针，不属于任意路径可执行逻辑，但仍应视作可被恶意实例修改的数据区。
3. Intent 带有 GRANT_READ 标记，意味着目标应用能获得 URI 的读权限，应限制其只用于读取单一 mrpack。
4. 未对 mrpack 大小与条目数量做前置校验的话，导出与共享步骤仍是资源消耗点。
5. 渲染档位求解会把 `{prefix}` 和 `{abi}` 展开进 `LIBGL_DRIVERS_PATH` / `VK_ICD_FILENAMES` 等 env 与 props，这些值最终通过 `System.setProperty` 下发——虽然值来自自身 `store/renderer` 或 Termux prefix，但如果用户能在运行时向这两处写入任意文件，就可能间接影响 Mesa / Vulkan 驱动的加载顺序。当前实现假设 store 与 prefix 不受普通应用改写。

[本节为通用优化建议，不涉及具体代码片段分析]

## 故障排查指南

### 启动器根本起不来

这类问题不在 Minecraft 内，而在 EGL 或进程入口阶段。应先检查：

- `gl_probe_status` 是否能在三帧内上屏。
- EGL 候选是从哪一档失败的。
- 是否报告 `eglChooseConfig 全部候选都不行`。
- Android 上是否因 `libGLESv3.so` 缺失而被迫使用 `glGetStringi` 动态解析。
- 是否发生 `startActivity` 的 `ActivityNotFoundException`。

若问题是“一个字节都起不来”，通常指向 `android_gl` 中直接链接的库或 JNI 符号。

**章节来源**

- [android_gl.rs:1-40](../../src-tauri/src/android_gl.rs#L1-L40)
- [android_gl.rs:520-620](../../src-tauri/src/android_gl.rs#L520-L620)

### 找不到能顶住窗口层的渲染档位

这类问题的第一手材料在 `message.renderer_note` 和 `detail` 中，不在 `stage`。对照以下路径快速区分：

| 表现 | 应看的位置 |
| --- | --- |
| `message` 带“本机架构不是 aarch64/arm，没有对应的渲染预设” | `select` 收到了 `None` 的 abi，没有走 `evaluate` |
| `detail` 带“没有能顶住 {backend} 窗口层的渲染档位；探了 N 档：zink 缺 3 项、turnip 缺 2 项……” | `select` 求完了全部 profile，`pick` 找不到任一可用档 |
| `detail` 带“{label}｜窗口层 SDL｜属性 N 条、环境变量 M 项” | 命中了一档，但 26.4+ 下 `sdl_ready` 全为 false，调用方主动返回 None 并贴出探表 |
| 命中了 `system-gles` 但画不出来 | 正确行为：该档永不缺失，日志只记录“让它自己报缺哪个符号” |
| gl4es 这一档缺项 | 运行层 `renderer/lib/libGL.so.1` 不在——组件包没取到（启动日志里 `gl4es：` 那一行会说是哪条源失败），不再要求用户自备 `libgl4es_114.so` |
| Angle 相关日志 | Angle 只提供 GLES，还需要 GL→GLES 翻译层 |

`window_layer_comes_from_the_version_jar_list` 这条测试正是为了防误诊：如果从 JAR 名单把 SDL 误判成 GLFW，就会把“窗口后端换家”的失败伪装成“GPU 不行”。`pick` 还有一条常被忽略的特性——指定 `forced=id` 时哪怕档不可用也返回它，让用户能看到详细缺项；`auto` 才会严格过滤。

### 启动器卡在某个阶段

`BootAttempt.stage` 与 `detail` 已经记录了到达的阶段。对照以下路径可以快速定位：

| 表现 | 应看的位置 |
| --- | --- |
| 停留在“计划” | 实例未完成安装或 `plan_android` 推导出错 |
| 停在“classpath” | jar 缺失数量出现在提示信息中 |
| 停在“运行层” | `installed_java_home(required_java)` 返回错误 |
| 停在“JVM” | `ensure_jvm` 失败，可能是目录不可执行或版本不匹配 |
| 停在“Surface” | EGL 探测失败 |
| 六阶段第 ② 步失败 | 查看哪个属性设置失败及对应 Java 异常 |
| 第 ③ 步失败 | URL 数组创建或 jar 不可访问 |
| 第 ④ 步失败 | 主类不存在、加载器不匹配或 `Class.forName` 抛出 |
| 第 ⑤ 步失败 | 方法签名写错、找不到 `main(String[])` |
| 第 ⑥ 步失败 | 参数数组包裹方式、静态初始化或主类自身异常 |

### 反射报 UnsupportedClassVersionError

这个错误不能只当成普通启动失败。文档中明确区分了两条路：JVM 主版本低于要求的失败，与普通 classpath 不完整带来的失败。由于一个进程只能有一个 JVM，第二次点击自检不会自动替换已运行的虚拟机，所以提示会要求从最近任务中划掉启动器重开。

**章节来源**

- [android_boot.rs:140-220](../../src-tauri/src/android_boot.rs#L140-L220)

### 分享按钮点了没反应

首先要区分“没人能接收”和“根本问不出谁”。

1. 先检查 `Download/Aurora/<slug>.mrpack` 是否生成。
2. 如果生成成功但系统没有弹出应用列表，说明三种 mimeType 都返回 0，属于目标运行层尚未安装。
3. 如果提示里带有探测诊断信息，说明 PackageManager 询问过程抛异常，应按提示重装运行层后再试一次。
4. 如果仍然看不到目标，可以让系统自己决定是否报 `ActivityNotFoundException`，这条退路由 `Broken` 分支触发。

**章节来源**

- [handoff.rs:180-360](../../src-tauri/src/handoff.rs#L180-L360)
- [handoff.rs:560-775](../../src-tauri/src/handoff.rs#L560-L775)

### 安卓上文件选择弹窗不出现

这是 picker 的预期行为，不是 bug。`rfd` 在 `aarch64-linux-android` 上无实现，函数统一返回空结果。正确做法是让 UI 层走系统文件选择器并读取上传字节，不要消费该返回值继续拼路径。

**章节来源**

- [picker.rs:1-72](../../src-tauri/src/picker.rs#L1-L72)

### dlopen 探针失败但 exec 成功

二者不是同一种限制。exec 失败代表 Shell 式执行被拦；dlopen 失败代表 linker 不允许从数据目录加载共享库，进而影响 `libjli` + `JLI_Launch` 的进程内 JVM 路径。此时仍可尝试 shell 式方案，或改用运行层自带 Java。

**章节来源**

- [device.rs:200-260](../../src-tauri/src/device.rs#L200-L260)

### Mesa 变量或 ld.so 搜不到兄弟依赖

如果日志里出现了 `MESA_GL_VERSION_OVERRIDE` / `GALLIUM_DRIVER=zink` / `LIBGL_DRIVERS_PATH` 但没有画面，重点查三条：

- `java.library.path` 是不是**追加**而不是替换——`library_path(store, extra)` 会先把 store 拼上，再 extend extra，`dedup` 之后再按 `:` 连接。若是覆盖写法，Mesa 找不到自己的 `libgallium`。
- `extra_dirs` 里有没有命中项 `.so` 的父目录——那是 Mesa 兄弟依赖所在的 `<prefix>/lib`。
- `{prefix}` 展开到的是根目录而不是命中文件本身，`locate` 记住的是 `Hit.root`，避免 `LIBGL_DRIVERS_PATH` 拼成 `…/lib/libGL.so/lib/dri` 这类畸形路径。

`system_dirs(abi)` 按 `aarch64` / 其它 ABI 分别追加 `/system/lib64`+`/vendor/lib64`+`/system/lib64/egl` 与 `/system/lib`+`/vendor/lib`+`/system/lib/egl`——32 位机器上写 `lib64` 等于没加，这一条是 31eae9f 修回来的。不按 SDK 分档是因为目录不存在时 linker 会直接跳过，多带几条没有代价；反而读不到 `ro.build.version.sdk` 的机器最需要这条。

`LD_LIBRARY_PATH` 和 `org.lwjgl.*.libname` 的区别也要分清：前者是 link-time / preload 侧的搜索路径，linker 在进程启动时就缓存过了，运行期改不了；后者才是给 `System.setProperty` 下发的。所以 Mesa 的库位置最终靠 `-Dorg.lwjgl.opengl.libname` 等属性下发，而兄弟依赖靠 `java.library.path` 与 `LD_LIBRARY_PATH` 一起补。

**章节来源**

- [android_boot.rs:120-200](../../src-tauri/src/android_boot.rs#L120-L200)
- [android_renderer.rs:396-424](../../src-tauri/src/android_renderer.rs#L396-L424)

### 只有一帧上屏或全部上屏失败

三帧颜色分别是 `(0.10, 0.72, 0.55)`、`(0.94, 0.55, 0.13)`、`(0.20, 0.42, 0.92)`，间隔 700 ms。报告中会写明 `已上屏 N/3 帧 · M 次上屏失败`，失败次数不等于 0 时尾部追加这一串。三帧之后还有一段 2000 ms 的延迟，原因是“一画完就 `eglDestroySurface`，屏幕上只剩黑，截图永远证不了上过屏”。如果报告是“退到 {label}”，说明五档候选逐档失败，`rejected` 里保留了每一档的原因。

**章节来源**

- [android_gl.rs:480-620](../../src-tauri/src/android_gl.rs#L480-L620)

## 真机证据与路线定调

图形层与反射层各自在两台机器上量过，结论只到"这一步通了"，不外推：

| 设备 | ABI | GPU | 「渲染自测」报告（原样） |
| --- | --- | --- | --- |
| Redmi 9A | armeabi-v7a | PowerVR Rogue GE8320 | 三帧全部上屏，OpenGL ES 3.2 |
| 25102RKBEC（Android 17，`abilist32` 为空） | arm64-v8a | Adreno (TM) 840 | `EGL 1.5 · OpenGL ES 3.2 V@0842.44.1 (GIT@c68cddd35e, I5623c5269d, 1785403797) (Date:07/30/26) · Adreno (TM) 840 · 输出 2608x1200 · 扩展 128 个 · 已上屏 3/3 帧` |

64 位那次装机先按 `md5sum` 核对设备上的 `base.apk` 与本地出货包逐字节相同（`a07e2bf11bcdd2c10b21d9e06444edeb`），
不是只比 `versionCode`——APK 一直是 `versionCode=7005` / `versionName=0.7.5`，四段小版本进不了 Tauri 的 semver，
所以认包只能认哈希。HyperOS 还有一道闸门：`adb install -r -t` 会回
`INSTALL_FAILED_USER_RESTRICTED: Install canceled by user`，光开「USB 安装」不够，
`com.miui.permcenter.install.AdbInstallActivity` 那个带倒计时的「USB安装提示」必须当场点掉「继续安装」。

路线在这一轮改成**两条线并行**，而不是把自研停下：窗口层的自研继续按下一节量出来的账推进，
衍生形态（别人的运行层成品）只进 `aurora-launcher-android-gpl3` 与可替换的运行时组件包，
两边不混用。「壳 + 运行时组件包」这条结构本身仍然成立，因为它量的不是口味而是硬约束：

```
Android Activity
├─ 启动器界面：Tauri / React（WebView），现有 UI 直接复用
├─ 进入游戏：全屏 SurfaceView + 进程内 JVM（JNI 挂 libjvm）——画面绝不走 WebView
└─ 通信：Rust 只做编排（下载 / 安装 / 认证 / 属性下发）→ JNI 与事件桥 → WebView ↔ 原生
```

进程内起 JVM 是硬约束而不是偏好：GLFW / SDL 垫片要通过 JNI 拿**本进程**的 `Surface`，
`Command::spawn` 出来的子进程拿不到 SurfaceFlinger 句柄，所以 Rust 侧只能是编排层。
上面那两台机器的 3/3 帧与 `[aurora-boot]` 分阶段日志，正是这条约束已经成立的证据。

运行层基线取维护中的 `AngelAuraMC/Amethyst-Android@b0c24f8b7646aeda6dba23bdbb1c71d778ef904f`
（LGPL-3.0，默认分支 `v3_openjdk`，未归档）；原始 `PojavLauncherTeam/PojavLauncher` 已 `archived=true`、
最后推送停在 2025-09-23，**不作基线**。Amethyst 的形态已经把这条路走通：`jre_lwjgl3glfw/` 是独立 Gradle 模块，
打过补丁的 `lwjgl-glfw.jar` 与 `angle-release.aar` / `kopper-zink-release.aar` 都以可替换组件分发。
LGPL 边界按「独立组件、动态取用、可替换」执行，不链进 `libaurora_launcher_lib.so`。

许可分层要读整棵树才分得清，不能只看仓库级 license：

- FCL 的 `FCL/src/main/jni/androidnsbypass/` 自带 **MIT（alexytomi, 2026）+ BSD-2-Clause（Billy Laws, 2021）**，
  linker-namespace 绕过与 ELF soname 改写这块在 MIT 自研线按署名吸收即可。
- 窗口层那批是 GPL：`FCL/src/main/java/org/lwjgl/glfw/CallbackBridge.java`（22,652 B）、
  `FCL/libs/SDL-release.aar` / `NG-GL4ES-release.aar` / `kopper-zink-release.aar`、
  `FCL/src/main/jni/native_hooks/sdl_hook.c`。它们只进衍生分支 `aurora-launcher-android-gpl3`
  （整仓改按 GPL-3.0-only 发布，锚点 `SevenZeroMeowTeam/FoldCraftLauncher@abc34f20bee747b02a29a301f642217a74418698`）。
- Zalith 的正确地址是 `ZalithLauncher/ZalithLauncher2`（GPL-3.0，未归档）；`zalith-dev/Zalith` 已 404。

原版安装入口的缺失也是这台 64 位机测出来的：「安装包 → Minecraft」档只有「创建原版实例」，没有任何下载入口，
所以进程内启动一定停在版本 JSON 预检。补法见
[安装管线总览与公共能力](../加载器自动安装/安装管线总览与公共能力.md) 的 `loader == "vanilla"` 一节。

## 64 位真机跑到的位置（2026-12-31）

「进不了游戏」在这一轮从一句感觉变成了两条能分别修掉的栈。同一台 arm64 机（25102RKBEC / Android 17）、
同一个实例 `------1798691796`，点「进程内启动」之后 logcat 原样读回来的排队结论：

```
[aurora-boot] 【进程内启动·已排队】已排队：classpath 68 条（缺 0 个库）、游戏参数 20 个、
mainClass net.minecraft.client.main.Main；运行时满足版本要求的 Java 25；没有能顶住 SDL 窗口层的渲染档位；
探了 6 档：system-gles缺0项、zink缺9项、turnip缺10项、llvmpipe缺10项、angle缺3项、gl4es缺4项。
[aurora-boot] 计划：mainClass net.minecraft.client.main.Main · 要求 Java 25 · jar 68 条（缺 0）·
natives 可解压 0 个（缺原生包 0）· 游戏参数 20 个 · 资源 未下载 ·
natives 目录 /data/user/0/com.aurora.launcher/instances/------1798691796/game/natives/26.4.1
	JVM: OpenJDK 64-Bit Server VM v25.0.5.1 by Termux
```

也就是说反射调用那条链是通的：JVM 真在我们的进程里起来了，`net.minecraft.client.main.Main` 真被调到了，
连 Minecraft 自己的 logger 都在跑（`[06:11:15] [Thread-0/WARN]`）。挡在前面的两处，栈都是原样抄回来的。

**其一：LWJGL 核心的 `liblwjgl.so` 没有。** 注意这跟「没有 bionic 的 GLFW/SDL」是两件事——
核心那颗 .so 是所有 LWJGL 绑定的地基，它一缺，MC 连"自己是跑在什么平台上"都报不出来：

```
[LWJGL] Loading JNI library: lwjgl
	liblwjgl.so not found in org.lwjgl.librarypath=/data/user/0/com.aurora.launcher/instances/
	------1798691796/game/natives/26.4.1
	linux/arm64/org/lwjgl/liblwjgl.so not found in java.library.path=/data/user/0/com.aurora.launcher/
	instances/------1798691796/game/natives/26.4.1:/system/lib64:/vendor/lib64:/system/lib64/egl
[LWJGL] Failed to load a library. Possible solutions:
	a) Add the directory that contains the shared library to -Djava.library.path or -Dorg.lwjgl.librarypath.
	b) Add the JAR that contains the shared library to the classpath.
[06:11:15] [Thread-0/WARN]: Failed to get system info for SDL Platform
java.lang.UnsatisfiedLinkError: Failed to locate library: liblwjgl.so
	at org.lwjgl.system.Library.loadSystem(Library.java:177)
	at org.lwjgl.system.Library.<clinit>(Library.java:55)
	at org.lwjgl.sdl.SDL.<clinit>(SDL.java:12)
	at org.lwjgl.sdl.SDLPlatform$Functions.<clinit>(SDLPlatform.java:25)
	at com.mojang.blaze3d.platform.Window.getPlatform(Window.java:145)
	at net.minecraft.SystemReport.setDetail(SystemReport.java:107)
	at net.minecraft.client.main.Main.main(Main.java:146)
```

`org.lwjgl.sdl.SDLPlatform` 这个包名顺带把上一节的判断钉死了：MC 26.4.1 的窗口层绑定是 **lwjgl-sdl**，
不是 glfw——所以自研要顶上去的是 SDL3，`libglfw.so` 那条退路对这个版本已经没有意义。
`Platform available on classpath: linux/x64` 是 LWJGL 自己按 `SharedLibraryLoader` 的 os 表回来的，
它说明 jar 里带的只有 glibc 那份，跟"版本 JSON 没给任何库留 android 原生包"那条提示是同一个事实的两种说法。

**其二：JNA 的临时目录在机上不存在。** 这条与 LWJGL 无关，是纯工程问题，也是本轮唯一当场修掉的：

```
---- Minecraft Crash Report ----
Description: Loading JNA
java.lang.UnsatisfiedLinkError: Failed to create temporary file for /com/sun/jna/linux-aarch64/libjnidispatch.so
library: JNA temporary directory '/data/data/com.termux/files/usr/tmp' does not exist
	at com.sun.jna.Native.loadNativeDispatchLibraryFromClasspath(Native.java:1126)
	at com.sun.jna.Native.<clinit>(Native.java:231)
	at com.mojang.blaze3d.platform.NativeLibrariesBootstrap.loadJNA(NativeLibrariesBootstrap.java:127)
	at com.mojang.blaze3d.platform.NativeLibrariesBootstrap.loadLibraries(NativeLibrariesBootstrap.java:65)
	at net.minecraft.client.main.Main.main(Main.java:141)
```

原因不在权限，在那颗 JVM 的**默认值**：我们打包的运行层出自 Termux 的 OpenJDK 25，它把
`java.io.tmpdir` 建在 `/data/data/com.termux/files/usr/tmp`，而启动器的私有数据目录是
`/data/user/0/com.aurora.launcher`，那个路径压根没被创建过，`does not exist` 是字面意思。
修法是把它指回实例自己的目录并当场建出来——`AndroidPlan` 多带一个 `tmp_dir` 字段
（`<game>/tmp`），`android_boot` 在算属性清单时 `create_dir_all` 之后同时下发
`java.io.tmpdir` 与 `jna.tmpdir`，后者钉住是防 JNA 按自己的探测再挑回那个不存在的路径。

改动落在 [android_boot.rs](../../src-tauri/src/android_boot.rs) 的属性清单那一段（`sys_props`），
**不是**桌面用的 `prepare()`。这个区分是当场踩出来的：先前误把 `-D` 加进 `prepare()`，
桌面启动会一并跟着改临时目录，而进程内那条链根本不读 `prepare()` 的参数——
安卓侧的 `-D` 只能走 `sys_props`，因为进程内没有命令行，只有 `JavaVMInitArgs` 和 `setProperty`。
现有用例也补了断言：`plan.tmp_dir` 必须以 `tmp` 结尾且落在 `ctx.game_dir` 之下。

修完之后剩下的就是第一处，也就是纯自研线接下来要还的账：**编一颗 bionic 的 `liblwjgl.so`**。
LWJGL 核心是 BSD-3-Clause，与 MIT 自研线兼容，性质和 SDL 的 zlib 一样——不是别家启动器改过的成品，
而是我们自己从上游源码为 bionic 重编的一块地基。可核验的落点是让
`<natives>/linux/arm64/org/lwjgl/liblwjgl.so` 这条 `java.library.path` 搜索路径命中，
或者把同名条目塞进 classpath 里的一颗 jar（LWJGL 报错文案给的两条出路就是这两条）。

### 要编几颗 .so：把 Mojang 的 natives jar 逐个拆开数

这一步不用猜，`libraries.minecraft.net` 上那两个 jar 的文件清单就是答案：

| jar | 里面的唯一 .so |
| --- | --- |
| `lwjgl-3.4.3-mojang-natives-linux.jar` (139,879 B) | `linux/x64/org/lwjgl/liblwjgl.so` |
| `lwjgl-sdl-3.4.3-mojang-natives-linux.jar` (1,670,981 B) | `linux/x64/org/lwjgl/sdl/libSDL3.so` |

关键的一点是**没有** `liblwjgl_sdl.so`：`org/lwjgl/sdl/SDL.class` 里的常量是
`SDL_LIBRARY_NAME = "SDL3"`，绑定类自己不带原生实现，所有对 SDL 的调用都走 core 那颗
`liblwjgl.so` 里的 `Java_org_lwjgl_system_JNI_invokeXX/callXX` 跳板。所以要编的只有两颗：
**LWJGL core（BSD-3-Clause）+ SDL3（zlib-LICENSE）**，都与 MIT 自研线兼容，
都是从上游源码自己为 bionic 重编，不是别家启动器改过的成品。

core 的量也当场数过：`javap -p` 扫 core jar 的 392 个基线类（`META-INF/versions/11` 的多版本副本不算），
共 **2,276 个 native 方法**，
其中 `org.lwjgl.system.JNI` 一个类就占 **1,775**，其余分布在
`liburing.LibURing` 217、`libffi.LibFFI` 52、`jni.JNINativeInterface` 50、`libc.LibCString` 25，
以及一批 windows/macosx 家族。这些 C 在 3.4.3 的 tag 里已经是生成好的：`modules/lwjgl/core/src/` 下共 26 个 .c
（`main/c` 5 个手写 + `generated/c` 11 个跨平台 + `generated/c/linux` 10 个），单文件最大的
`generated/c/org_lwjgl_system_JNI.c` 有 876,245 B / 8,773 行，不需要跑它们的生成器。
上游 `config/linux/build.xml` 的 core 目标给的编译行是
`-O3 -flto=auto -fPIC -pthread -DNDEBUG -DLWJGL_LINUX -DLWJGL_<arch>` 再链 `-ldl` 与 `libffi.a`；
我们的取舍记在 `scripts/lwjgl-core-pack.sh` 里：**去掉 libffi、liburing、UIO 三块**，只编 20 个 .c——
前两者要额外的第三方静态库与内核头而 MC 的调用链碰不到，
`UIO.c` 要的 `process_vm_readv`/`process_vm_writev` 在 bionic 里根本没有。

编出来的结果（NDK 30.0.14904198 clang，`--target=*-android24`，脚本连跑两次哈希一致）：

| 产物 | 大小 | `Java_org_lwjgl_*` | 其中 `system.JNI` | DT_NEEDED |
| --- | --- | --- | --- | --- |
| `liblwjgl-arm64-v8a.so` | 410,920 B | 1,926 | **1,775**（与 jar 逐类对齐） | libdl / liblog / libc |
| `liblwjgl-armeabi-v7a.so` | 325,664 B | 1,926 | 1,775 | libdl / liblog / libc |

`1775 == 1775` 是必看的等式：少一个都会在真机上变成一条懒加载的 `UnsatisfiedLinkError`。
SHA-256：arm64 `e4c322eace8094eb51eec765bfd0d47879e58ac001b22fbe6844ce0d8c7a2683`、
armv7 `7abc6ed99a68754e340e1ecd81d152d6255d83c958885a87757ebfddbc2d97a2`。
SDL3（上游 3.4.x，zlib-LICENSE，同一份 CMake 配置分别出两档）strip 后：

| 产物 | 大小 | `SDL_*@@SDL3` 导出 | `Java_org_libsdl_app_*` | DT_NEEDED |
| --- | --- | --- | --- | --- |
| `libSDL3-arm64-v8a.so` | 2,259,712 B | 1,269 | **67** | libm / libOpenSLES / libdl / liblog / libandroid / libGLESv1_CM / libGLESv2 / libc |
| `libSDL3-armeabi-v7a.so` | 1,685,328 B | 1,269 | **67** | 同上 |

两档的 soname 都是 `libSDL3.so`，导出数一致；符号带 `@@SDL3_0.0.0` 默认版本，
`dlsym("SDL_CreateWindow")` 这种不带版本名的查找能命中。SHA-256：arm64
`ac4b3f2cd98429c95bb5e6b353ed825d44619b7e00b17bf83f18ef010e69e268`、armv7
`0ec4143ceef171db…`（重链后新值，旧那颗是 1,680,176 B / `36fdc2ad…`）。

32 位这颗早期只有 1,271 个动态导出、`Java_org_libsdl_app_*` **一个都没有**。不是少编了文件，
是 `src/dynapi/SDL_dynapi.sym` 末尾那行 `local: *;` 把没点名的符号全收进了私有作用域——
arm64 那份是构建时手工补过一行才有的 67，armv7 照原样配置就漏了。修法是一行导出清单调整：
在 `# extra symbols go here (don't modify this line)` 标记行前加

```
    Java_org_libsdl_app_*;
```

重链即可（不需要重编 400 个 .c）。补完后 armv7 从 1,680,176 B 变 1,685,328 B，
`llvm-readelf --dyn-syms | grep -c Java_org_libsdl_app_` 两档都是 67。
Java 侧那 12 个文件里声明的 `static native` 恰好也是 67 个，逐名比对
`decl=67 exp=67 missing=0 extra=0`（脚本按每个文件的顶层类名拼 JNI 名，内部类不参与
——早期版本把 `SDLActivity$SDLCommandHandler` 也拼进去，凭空多出 44 条假不匹配）。

落盘方式：`liblwjgl.so` / `liblwjgl_opengl.so` / `liblwjgl_stb.so` 三颗进 `jniLibs/<abi>/`，
启动时在 natives 解压之后按 `/proc/self/maps` 里 `libaurora_launcher_lib.so` 所在目录
（APK 解出的 native 目录每次安装都变，从包名拼不出来）复制进 `plan.natives_dir`——
那正是 `org.lwjgl.librarypath` 与 `java.library.path` 的头一项，不需要额外的 `-D`。
**`libSDL3.so` 反其道而行**：只进 `jniLibs`，既不下发 `org.lwjgl.sdl.libname`，也不复制进
实例目录（连旧实例里已经躺着的那颗都要删掉），原因见下面「S1 窗口层落地」一节。

## JNA 这一关：官方有 bionic 产物，但 JNA 的检测走不到它

`jna.tmpdir` 钉对之后，报错只往前挪了一步——解包成功，加载失败：

```
WARNING: java.lang.System::load has been called by com.sun.jna.Native in an unnamed module
    (file:/…/game/libraries/net/java/dev/jna/jna/5.19.1-mojang/jna-5.19.1-mojang.jar)
java.lang.UnsatisfiedLinkError: /…/game/tmp/jna7309009191770989176.tmp:
    dlopen failed: library "libc.so.6" not found: needed by … in namespace clns-10
#@!@# Game crashed! Crash report saved to: …/crash-reports/crash-2026-12-31_08.22.56-client.txt
```

这一条是**机理**问题，不是环境问题，`javap -c` 把三段字节码摆出来就闭合了：

1. **绕不过去。** `NativeLibrariesBootstrap.loadLibraries()` 第 14 条字节码就是 `loadJNA()`，
   在 `configureLWJGLLibraryPath()` 之前；`loadJNA()` 的异常表把 `Throwable` 全接住转成
   CrashReport「Loading JNA」再抛 `ReportedException`。没有属性、没有开关能让它跳过。
   同样地，七个 `loadXxx()` 里只有 `tryLoadingVulkan()` 自带 `catch (Throwable)`，
   其余（SDL / OpenGL / OpenAL / STB / freetype / shaderc / spvc）任一失败都是
   `loadLWJGLLibrary` 包成 CrashReport「Loading libraries」并附「Loading order / Loading index」，
   当场致命。**「先只补 lwjgl 和 SDL 就能进游戏」这个假设是错的。**
2. **JNA 为什么去抽 glibc 那颗。** `Platform` 的静态块判安卓只看 `java.vm.name == "dalvik"`
   （前提 `os.name` 以 Linux 开头）。我们的运行层是 Termux 打包的 HotSpot，
   `java.vm.name` 是 `OpenJDK 64-Bit Server VM`，于是判定落到 LINUX 分支 → 资源前缀
   `linux-aarch64` → 从 jar 抽出 Mojang 编的那颗 glibc 版 → `DT_NEEDED libc.so.6`，
   bionic 没有这个 soname，linker 直接拒。
3. **JNA 找原生层的真实顺序**（`loadNativeDispatchLibrary` 字节码）：
   `jna.boot.library.path` 逐目录 `System.load(绝对路径)` → `!jna.nosys || Platform.isAndroid()`
   时 `System.loadLibrary` → 最后才是从 classpath 抽取。`jna.noclasspath` 能关掉第三条。

### 为什么选 `jna.boot.library.path` 而不是 `-Djava.vm.name=dalvik`

改 VM 名能让 `Platform.isAndroid()` 成立，从而走 `System.loadLibrary("jnidispatch")`；
但**我们的 JNA 类挂在自己 `URLClassLoader.newInstance` 造出来的加载器上**，它没有
`nativeLibraryDirectories`，ART 只会拿 `java.library.path` 去搜 `/system/lib64`、`/vendor/lib64`，
APK 的 `jniLibs` 在这条路上永远看不见。所以只下发绝对路径那一条：

```rust
sys_props.push(("jna.boot.library.path".to_string(), plan.natives_dir.clone()));
sys_props.push(("jna.noclasspath".to_string(), "true".to_string()));
sys_props.push(("jna.debug_load".to_string(), "true".to_string()));
```

`jna.noclasspath` 是防回退：万一文件没就位，宁可要一句
`Unable to locate JNA native support library`，也不要那句把人往权限问题上带的
`library "libc.so.6" not found`。`jna.debug_load` 留下逐目录查找的日志——真机上
读不到 crash report（`/data/user/0/…` 对 `adb shell` 是 Permission denied，release 包不可
debuggable），stdout 是唯一通道。不动 Mojang 的 jar，上游 SHA 校验链因此完整。

### 现成的干净来源：JNA 官方 aar（不用自编）

`jna-5.19.1.jar` 里 30 个平台目录确实一个 android 都没有，但 **aar** 里有——这是 JNA 项目
自己发的产物，不是别家启动器改过的成品，取 Apache-2.0 那一半许可，与 MIT 自研线兼容：

```
https://maven.aliyun.com/repository/central/net/java/dev/jna/jna/5.19.1/jna-5.19.1.aar
  sha256 b57125cb7d16253f0d65a80f7d3a4c3664effa711b8bdbb7f87fb572ce1624ed  (525,093 B)
  jni/arm64-v8a/libjnidispatch.so    176,520 B
  jni/armeabi-v7a/libjnidispatch.so  126,496 B
```

arm64 那颗验过三件事：`DT_NEEDED` 只剩 `libc.so / libdl.so / libm.so`（无 `libc.so.6`，
二进制里 0 次出现）、`Java_com_sun_jna_Native_*` 导出 69 个、内嵌 API 版本串是 `7.0.4`——
与 `jna-5.19.1-mojang.jar` Java 侧 `VERSION_ID` 完全一致，不会触发
「incompatible JNA native library」。落位在 `prefetch_jna_native()`：版本从 classpath 里
`/net/java/dev/jna/jna/<ver>/` 读出并去掉 `-mojang` 后缀（Maven 上没这个坐标），
mirrors 依次是 aliyun central、huaweicloud、repo1。

## 还差几颗：MC 26.4.1 的原生层清单

按上表的加载顺序，把上游 `natives-linux-arm64` 逐个拆开数过（`org/lwjgl/<mod>/` 这个布局
Mojang 与上游一致，只是 Mojang 用 `x64` 而非 `arm64` 目录名）：

| loader | jar 里那颗 .so | 上游大小 | 来源许可 | 自研状态 |
| --- | --- | --- | --- | --- |
| `loadLibraries` 前置 | `libjnidispatch.so` | 176,520 B | JNA Apache-2.0 | 官方 aar 直取，见上节 |
| LWJGL system | `org/lwjgl/liblwjgl.so` | 563,928 B | BSD-3-Clause | **已自编** 410,920 B |
| `loadSdl` | `sdl/libSDL3.so` | 3,616,688 B | zlib | **已自编** 2,259,712 B |
| `loadOpenGL` | `opengl/liblwjgl_opengl.so` | 370,464 B | BSD-3-Clause | 待编（core 同源，桩库） |
| `loadOpenAL` | `openal/libopenal.so` | 1,763,064 B | LGPL-2.1 | 待编（OpenAL-soft 实体） |
| `loadSTB` | `stb/liblwjgl_stb.so` | 512,768 B | BSD-3-Clause + vendored stb | 待编（core 同源，桩库） |
| `loadFreeType` | `freetype/libfreetype.so` | 2,544,696 B | FTL/zlib | 待编（FreeType 实体） |
| `loadShaderc` | `shaderc/libshaderc.so` | 9,047,672 B | Apache-2.0 | 待编（shaderc+glslang，最重） |
| `loadSpvc` | `spvc/libspirv-cross.so` | 2,851,144 B | Apache-2.0 | 待编（SPIRV-Cross） |
| 仅 Vulkan 命中时 | `vma/libvma.so` | — | MIT | 有 `catch`，可暂缓 |
| — | `jemalloc/libjemalloc.so` | 486,752 B | BSD-2 | 不在这七个 loader 里 |

结论要如实写：**LWJGL 全线上游都没有 android 分类器**（`lwjgl` 与七个模块在 Central 上只有
freebsd / linux{,-arm32,-arm64,-ppc64le,-riscv64} / macos{,-arm64} / windows{,-arm64,-x86}），
所以除 JNA 之外这六颗都得自己为 bionic 编。两颗桩库（opengl / stb）与 core 同一份源码树，
成本是 `lwjgl-core-pack.sh` 加几个 `generated/c/<mod>/*.c`；四颗实体库
（openal / freetype / shaderc / spvc）是第三方 C/C++ 的交叉编译，shaderc 那颗 9 MB 说明
它带着整个 glslang。这是纯自研线离「进得去游戏」之间真实剩下的量。

## 窗口层自研设计（SDL 路线的量与不量）

「赌 SDL」这个判断要成立，得先承认它的前提是错的。这一轮把前提逐条量了一遍：

**「Mojang 自带 bionic SDL」不成立。** MC 26.4.1 的版本 JSON 里 `lwjgl-glfw` 出现 0 次、
`org.lwjgl:lwjgl-sdl:3.4.3-mojang` 出现 6 次——窗口后端确实换家了。但它的 natives 只有
`linux` / `macos` / `macos-arm64` / `windows` / `windows-arm64` 五个 classifier；
`libraries.minecraft.net` 上 `lwjgl-sdl-3.4.3-mojang-natives-android-arm64-v8a.jar` 回 **404**，
Maven Central 的 `org.lwjgl:lwjgl-sdl` 最早只到 **3.4.0**（没有 3.3.0），同样没有 android 分类器；
26.4.1 客户端 jar 的 35,199 个条目里 `android` 命名的有 0 个，内嵌 `version.json`（427 B）也不提 android。
所以窗口层不是 Mojang 已经替我们填好的坑，**它仍然是我们的活**。

**「Termux 有现成 bionic SDL」也不成立。** termux-main 索引（3,087 条）里既没有 sdl 也没有 glfw；
termux-x11 仓库（1,208 条）有 `sdl2 2.32.10` / `sdl3 3.4.22` / `glfw 3.5.1-4`，但那是给 X11/Wayland 用的：
索引里这三个包的 `Depends` 直接挂着 libx11、libxcursor、libwayland、libdecor、libxkbcommon、libxss、pulseaudio；
它的 `libSDL2.so` 里 `Java_org_libsdl_app*` 导出 0 个，DT_NEEDED 同样满是 libX11、libwayland-*、libdecor、
libxkbcommon、libiconv——**Android video backend 根本没编进去**。

**自建是通的，而且已经通了。** SDL 3.4.22 用本机 NDK + cmake 3.22.1 + Ninja 一次编过
（`-DCMAKE_ANDROID_ARCH_ABI=arm64-v8a -DANDROID_PLATFORM=android-24`），它自报
`Video drivers: android dummy offscreen`——android 后端在里面。产物 soname `libSDL3.so`，
DT_NEEDED 全是 bionic/系统库。对着 MC 实际带的那份 `lwjgl-sdl-3.4.3-mojang.jar` 里
48 个 `*$Functions.class` 提取出的 **1,047 个 dlsym 名**（去重，`_REAL` 结尾 0 个）比一遍：
命中 99.81%，缺的只有 `SDL_RegisterApp` / `SDL_UnregisterApp`——那是 SDL2 的 Windows 专有函数，
**任何 SDL3 都没有**。也就是说符号闭包实际是满的，`CreateWindow` / `GL_CreateContext` /
`GL_SwapWindow` / `PollEvent` 这些逐个确认在闭包内。

**JNI 绑定不是名字解析，是 `RegisterNatives`。** 这一点最容易搞错：SDL3 的
`src/dynapi/SDL_dynapi.sym:1275` 是 `local: *;`，全文没有 `Java_`，所以编出来的 `.so` 里
`Java_org_libsdl_app_*` 导出是 0——**但这不妨碍绑定**。真正的入口是
`src/core/android/SDL_android.c:578 JNI_OnLoad`，它对五个类调 `register_methods()` →
`RegisterNatives`：`SDLActivity`、`SDLInputConnection`、`SDLAudioManager`、`SDLControllerManager`、
`HIDDeviceManager`。两个直接后果：

1. `JNI_OnLoad` 必须由 ART 调起来。Rust 侧裸 `dlopen` **不会**触发它，所以 libSDL3 要么从 Java
   侧 `System.loadLibrary` 加载，要么 dlopen 之后自己 `dlsym("JNI_OnLoad")` 调一次（它是导出的）。
2. `register_methods` 的类名是写死的字符串 `"org/libsdl/app/SDLActivity"`，而 `SDL_JAVA_PREFIX`
   （`SDL_android.c:49`）是个不可从构建系统覆盖的普通 `#define`。所以我们的 Java 胶水要么就留在
   `org.libsdl.app` 包名，要么改这两处——改自己构建的 SDL 是 zlib 允许的，但必须记进
   `THIRD-PARTY-NOTICES.md`。

**Surface 是「拉」模型，不是「塞」。** `SDL_android.c:1705 Android_JNI_GetNativeWindow()` →
`:1711 CallStaticObjectMethod(mActivityClass, midGetNativeSurface)` → `:1713 ANativeWindow_fromSurface`；
`mActivityClass` 在 `nativeSetupJNI`（`:619`）里 `:660 NewGlobalRef(cls)` 赋值、`:669` 绑上
`getNativeSurface`。全库只有这一个 getter，调用点在 `SDL_androidwindow.c:72` 与 `SDL_android.c:1269`，
而 `Android_VideoInit`（`SDL_androidvideo.c:163`）不碰 surface。注意 `nativeInit` / `nativeSetSurface`
这两个名字在 SDL3 源码里各 0 命中——那是 SDL2 的接口，别照 SDL2 的教程做。
所以要给 SDL 的是**一个带静态 `getNativeSurface()` 的 Activity 类**，不是往它里面塞 window 指针。

**输入桥为什么跟着一起解决。** `MinecraftActivity.kt` 现在只交了 Surface，`onTouchEvent` 一个字都没有。
走 SDL 之后这块不用自己写：`org.libsdl.app` 的胶水负责把 touch / key / IME 灌进 SDL 事件队列，
LWJGL 的 `org.lwjgl.sdl` 再翻成 MC 认的鼠标键盘事件。这是选 SDL 而不是自制 bionic `libglfw.so`
的真正理由——不是为了少编一个库，是为了把输入桥一起拿掉。

**但胶水不是三行，量出来的数是 67 + 41 + 6,152。** 这一节要给的是决策依据，所以把 SDL 3.4.22 源码里
的契约数清楚：`register_methods` 要注册的原生方法共 **67 个**（`SDLActivity` 44、`SDLControllerManager` 10、
`HIDDeviceManager` 8 —— 那张表在 `src/hidapi/android/hid.h:33` 声明为 `HIDDeviceManager_tab[8]` ——
`SDLInputConnection` 2、`SDLAudioManager` 3），这正好等于我们之前给 `SDL_dynapi.sym` 补导出时数到的
67 个 `Java_org_libsdl_app_*`，两头对得上。另一半更容易被低估：`nativeSetupJNI` 拿到
`mActivityClass` 之后要 `GetStaticMethodID` **41 个静态方法**——`clipboardGetText`、`getContext`、
`getNativeSurface`、`initTouch`、`setOrientation`、`showTextInput`、`openFileDescriptor` 等等，
缺一个就是拿到 `null` mid，等到运行时才炸。承载这些东西的是上游那 12 个 `.java`，**6,152 行**
（`SDLActivity.java` 一个文件 2,240 行，`SDLControllerManager.java` 1,045 行）。
`register_methods`（`:568`）在 `FindClass` 失败时只打日志然后 `return`，`JNI_OnLoad` 照样回
`JNI_VERSION_1_4`，所以**少类不会当场报错**——它把坑推到后面，这也是别指望「先塞个空 Activity 试试」的原因。
结论：走 SDL 的净账是「我们编的一个 `.so` + 上游 zlib 的整个 `org.libsdl.app` 包」，
而 `MinecraftActivity` 得变成 SDL 那个 Activity（`mSurface` 由它建），不是继续在我们自己的 SurfaceView 旁边加垫片。

**音频是独立的小活，已经量完。** Termux `openal-soft 1.25.2-3`（aarch64，728,624 B）实测 soname
`libopenal.so`，DT_NEEDED 里挂着 `libc++_shared.so`——**不给它 libc++_shared 就 dlopen 失败**，
这是最容易漏的一项。`resolve()` 现在会在找得到 `lib/libopenal.so` 时下发
`-Dorg.lwjgl.openal.libname=<绝对路径>`，找不到就不写这个属性，也不把它算进档位的「缺项」：
没声音是可用的降级，不该把整档判成不可用（用例 `openal_is_wired_when_present_and_never_blocks_a_tier`）。

**生命周期：结论必须活过进程。** 真机读数：`[aurora-boot]` 报「已排队…运行时满足版本要求的 Java 25」之后
1.5 秒，`ActivityManager: Process com.aurora.launcher (pid 5680) has died: fg TOP`，
`isCrashing=false`、无 `Fatal signal`——是 `main` 跑完（或游戏自己 exit）把整个进程带走，不是崩溃。
`RESULT` 是进程内静态量，进程一没，下次打开启动器只能显示「没有结论」。所以 `set_result` 现在
除了写内存，还打一行 stdout（release 包不可调试，logcat 是唯一现场）并把结论落进
`<运行层目录>/boot-result.txt`，`last_result(app)` 内存为空时回读文件。

### MC 到底要多少个 SDL 符号：389，不是 1,045

上一节那个 **1,047** 是「这份 jar 一共会去 dlsym 多少名字」，它衡量的是绑定的**全量面**；
做 shim 的取舍要看的是**MC 26.4.1 真会碰到的那一子集**。用同一份
`lwjgl-sdl-3.4.3-mojang.jar` 与客户端 jar 重算一遍（数法：扫客户端每个 `.class` 的常量池，
收集 `org/lwjgl/sdl/X` 引用；再对 X 的 `$Functions.class` 只取 `CONSTANT_String`，因为
`apiGetFunctionAddress(lib, "name")` 的名字是 String 常量，而属性名/方法名只是 Utf8——
早先按全部 Utf8 数会虚高几百）：

- 全量绑定面：**1,045** 个符号，来自 48 个 `*$Functions` 类。与上一节的 1,047 差 2，
  差的就是那两个双前缀的 Windows-only 产物 `SDL_SDL_RegisterApp` / `SDL_SDL_UnregisterApp`
  （单前缀版是 SDL2 的 Windows 函数，SDL3 里根本不存在）。
- MC 引用了 41 个 `org.lwjgl.sdl.*` 类，其中带函数的 **18 类**，合计 **389** 个符号：
  SDLVideo 114、SDLSurface 65、SDLStdinc 37、SDLKeyboard 24、SDLMouse 24、SDLProperties 21、
  SDLEvents 20、SDLLog 18、SDLClipboard 11、SDLPixels 11、SDLInit 10、SDLTimer 10、SDLHints 8、
  SDLVulkan 7、SDLError 5、SDLMessageBox 2、SDLMisc 1、SDLPlatform 1。
- 对着我们自己编的 `libSDL3-arm64-v8a.so`（1,338 个动态导出，其中 1,269 个 `SDL_*`）比：
  **389 个全在，缺 0**；对全量 1,045 也只缺上面那 2 个 Windows-only 名字。

所以 shim 的账是这样的：389 超过「≤150 就直接上 shim」的门槛，但它的分布极不均匀——
便宜的尾巴（SDLError 5 + SDLPlatform 1 + SDLMisc 1 + SDLInit 10 + SDLTimer 10 + SDLHints 8 +
SDLMessageBox 2 + SDLVulkan 7 + SDLClipboard 11 ≈ **55**）几乎不碰窗口与输入，
硬骨头（SDLVideo 114 + SDLSurface 65 + SDLStdinc 37 + 两类输入 48 + SDLProperties 21 +
SDLEvents 20 ≈ **305**）才是窗口层本体。而 LWJGL 的绑定是**按 `$Functions` 类惰性取址、
同一个类内全有或全无**，这正好给了接管粒度：一个类一个类地切，`org.lwjgl.sdl.libname`
指向谁就替换谁，切错的类回退到上游那颗即可。

结论定调（2026-12-31）：窗口层三档里，**S1（整包 vendor 官方 `org.libsdl.app` 胶水 +
继承 `SDLActivity` + 桩 `main`）先跑通管线**，**S3（自研 SDL ABI shim）是主选演进线**而不是备选——
理由不是我们想少写代码，是外部证据把它的性价比抬上来了：专门做这件事的
`FlameLaunchers/FlameLauncher-SDL3` 自述 SDL3 移动端构建要 50 个补丁（**补丁内容我们没有读，
避免 clean-room 污染**），而 shim 路线完全绕开 SDL3 的构建面，只需要实现 MC 真调的那批函数。
S2（自建 Activity 转发 14 项契约）只在「不想引入上游那 6,152 行 Java」时才值得。

## JVM 起来之后：LWJGL 属性层的三堵墙

进程内 JVM 建好、`net.minecraft.client.main.Main` 被反射调起之后，MC 的第一件事是
`NativeLibrariesBootstrap.loadLibraries()`——按 crash report 里那个 `Loading order` 字段，
顺序是 `OpenAL, SDL, spvc, freetype, OpenGL, shaderc, STB`。真机在这条线上连撞三堵墙，
三堵都不是「库文件缺失」，而是**LWJGL 在 bionic 上按桌面平台的默认值去找东西**。共同点是
它们全都报着误导人的标题，所以每一堵都得回到上游源码定位。

### 墙一：默认分配器指向一颗不存在的 `libjemalloc.so`（报成「Loading library STB」）

真机现场是 `Description: Loading library STB` + `UnsatisfiedLinkError: Failed to locate
library: libjemalloc.so`，栈顶在 `LibSTB.<clinit>`，看着像 stb 那颗的问题。往上追：

- `MemoryManage.getInstance()` 的默认分配器顺序是 `mimalloc → rpmalloc → jemalloc`；
- Mojang 的 `lwjgl-*-mojang.jar` 把三者的 Java 侧都带着，于是选中 jemalloc，去 dlopen
  `libjemalloc.so`——上游 LWJGL 在 Maven Central 没有 android 分类器，Mojang 只发 glibc 版，
  这颗在 bionic 上根本不存在；
- `MemoryManage.getInstance` 里 `"system".equals(allocator)` 这条支路直接返回 `StdlibAllocator`，
  用的是 `liblwjgl.so` 已经带上的 `MemoryAccessJNI.malloc/free`——**不需要任何额外原生库**。

修法一条属性：`org.lwjgl.system.allocator=system`。它在
`Configuration.java:193` 定义为 `new Configuration<>("org.lwjgl.system.allocator", StateInit.STRING)`，
是**懒读**（第一次 `getInstance()` 才读），所以走 `sys_props` 的 `System.setProperty` 来得及，
真机 test9 已确认这条生效：STB 那步过了。

### 墙二：`user.dir` 只能走 JVM 创建参数

log4j2.xml 里 `logs/latest.log` 是相对路径，真机进程的工作目录是 `/`，于是刷一屏
`Could not create directory /logs` → `RollingRandomAccessFileAppender` 建不出来 →
`Unable to locate appender "File"`。而 `System.setProperty("user.dir", …)` **改不动**：
`java.io.UnixFileSystem` 把 `user.dir` 收在构造期读的 `private final String userDir`
（取自 `StaticProperty.userDir()`），解析相对路径时看的是那个字段。这条在 Windows 的
JDK 27 上也实测复现。所以它只能进 `ensure_jvm(java_home, extra_opts)` → `default_opts()`
拼成 `-Duser.dir=<--gameDir 的值>`，取的是 MC 自己那对 `--gameDir`，和桌面端「启动器 cd 到
游戏目录再 spawn」同语义。

代价要说清楚：`ensure_jvm` 里 JVM 是 `OnceLock`，一进程只建一次。若这一轮之前用户点过
「运行层自检」，JVM 已经由自检那条路径建好，这条 `-D` 就进不去，日志仍会往 `/logs` 去。
这是自检路径的既有代价，不影响启动本身。

### 墙三：没有 OpenGL 上下文管理 API（安卓的 `libEGL.so` 没有 `.1` 后缀）

test9 的下一个现场是 `Description: Loading library OpenGL` +
`IllegalStateException: There is no OpenGL context management API available.`
（`org.lwjgl.opengl.GL.create(GL.java:116)` ← `GL.<clinit>(GL.java:79)`）。开 DebugLoader 之后
`GL.create()` 的三条支路逐颗报 `not found`：

```
libGLX.so.0 / libGL.so.1 / libGL.so   ← OPENGL_LIBRARY_NAME_DEFAULTS()，桌面 GL，安卓没有
libEGL.so.1                           ← EGL_LIBRARY_NAME_DEFAULTS()，安卓这颗叫 libEGL.so
libOSMesa.so.8 / .6 / (无后缀)         ← 更没有
```

根因在 `Platform` 枚举：LWJGL 3.4.3 只有 `FREEBSD / LINUX / MACOSX / WINDOWS`，安卓被当成
LINUX 处理，于是 `Configuration.EGL_LIBRARY_NAME_DEFAULTS()`（`Configuration.java:522`）给出的是
桌面发行版的 `libEGL.so.1`；而 `libEGL.so` 是 NDK 公开库，bionic 按 soname 就能 dlopen 到。
另外 `GL.create()` 的 `tryEGL` 只在 `contextAPI=="EGL"` 或（未设且 `isWayland()`）时才为真，
而 `isWayland()` 那个 switch 只认 FREEBSD/LINUX 的 `XDG_SESSION_TYPE`——安卓上永远是 false，
所以 EGL 排在了最后一档。两条属性：

```
org.lwjgl.opengl.contextAPI = EGL      # create() 第一档就走 loadEGL()，不白试三颗桌面 GL
org.lwjgl.egl.libname       = libEGL.so
```

`org.lwjgl.egl.libname` 是 `Configuration.EGL_LIBRARY_NAME`（`Configuration.java:519`），
`loadNative` 收到非绝对路径的名字时走 `loadNativeFromSystem` 的 dlopen 按名命中；这颗是系统的，
不需要我们带文件，也不进组件包。两者都是懒读，走 `sys_props`。

### 三条属性的下发通道对照

| 属性 | 值 | 通道 | 为什么 |
| --- | --- | --- | --- |
| `org.lwjgl.system.allocator` | `system` | `sys_props`（`System.setProperty`） | 第一次 `MemoryManage.getInstance()` 才读，晚于 VM 创建 |
| `org.lwjgl.opengl.contextAPI` | `EGL` | `sys_props` | `GL.<clinit>` 里才读 |
| `org.lwjgl.egl.libname` | `libEGL.so` | `sys_props` | 同上 |
| `user.dir` | `--gameDir` 的值 | **JVM 创建参数 `-D`** | `UnixFileSystem` 构造期读成 final 字段 |
| `java.io.tmpdir` / `jna.tmpdir` | 实例目录 | `sys_props` + 目录当场建出来 | JNA 在 `Native.load` 时才读 |

[本节结论全部来自真机 crash report 原文 + 上游 3.4.3 源码逐行定位，不含推测]

## S1 窗口层落地：整包 vendor SDL 官方 Java 胶水

上一节把「OpenGL 那颗找不到」修好之后，下一个必然的停步点是窗口与上下文——MC 26.4 用
`org.lwjgl.sdl` 建窗口，而 `libSDL3.so` 的安卓后端是用**硬编码类名**回连 Java 的：它要
`org/libsdl/app/SDLActivity` 这个类、要那 67 个 `static native` 方法的实现方、要反射
`getNativeSurface()` 取 Surface。所以 S1 的全部内容是「把这层官方胶水原样搬进来 + 三个钩子」。

### 搬了什么

`src-tauri/gen/android/app/src/main/java/org/libsdl/app/` 下 12 个 `.java`、6,152 行，
取自上游 tag `4efb4a0`（SDL 3.4.22）的 `android-project/app/src/main/java/org/libsdl/app/`，
**逐字节照搬、一个文件都没裁**；zlib 许可原文与来源记在同目录的 `NOTICE.txt`。
核对过三件事：与我们的 `.so` 的 JNI 契约 `decl=67 exp=67 missing=0 extra=0`；
零 `R.layout` / `R.string` / `BuildConfig` 引用（所以不需要任何资源文件，直接可编）；
只有 `SDLControllerManager.java` 用了 lambda，而 app 模块的
`compileOptions` 是 `VERSION_1_8`，够用。

### 三个钩子，和为什么不需要单独编一颗桩 `.so`

`SdlMinecraftActivity : SDLActivity()` 只重写 `getLibraries()` 回
`["SDL3", "aurora_launcher_lib"]`。链条是这样闭合的：

- `SDLActivity.getMainSharedObject()`（SDLActivity.java:268）取的是
  `nativeLibraryDir + "/lib" + getLibraries() 最后一颗 + ".so"`；
- `getMainFunction()`（:283）回 `"SDL_main"`；
- `SDL_android.c:851` 用 `dlsym(library_handle, function_name)` 拿到入口，`:903` 交给 `SDL_RunApp`。

也就是说，只要把 `aurora_launcher_lib`（我们的 Tauri cdylib）放在 `getLibraries()` 末尾，
SDL 就会自己去那颗里找 `SDL_main`——不必再编 `libaurora_sdlmain.so`，也省掉一条
「桩函数 park 在信号量上等 Rust 通知」的跨库同步。Rust 侧对应
`android_sdl.rs` 里 `#[no_mangle] pub extern "C" fn SDL_main(argc, argv)`，
它是**导出**侧（不经名称改编），与上次那起因手写 `#[link]` 引用被 snake_case 掉而
`System.loadLibrary` 当场死的坑不同方向；装机前仍照规矩跑 `check-native-deps.sh` 对着真机导出表核。

#### 闸门自己也得有个闸门（test22 补）

`check-native-deps.sh` 原先只比符号名，不看缓存里那批 `.so` 是从哪种机器上拉的。
`devlibs-arm64/` 里一度躺着从另一台 32 位机 `/system/lib` 拉的 ELF32，而图形栈的符号名
在 32 / 64 位命名空间里几乎一样——于是 arm64 包每轮都报「全在真机上」，那句话其实一次都
没验过 64 位命名空间。现在闸门做两件事：

- 缓存目录按 abi 选：`arm64-v8a` → `devlibs-arm64/`，其余 → `devlibs/`；显式
  `AURORA_DEVLIBS` 仍然优先（留给临时排错）。
- 用 `llvm-readelf --file-header` 读缓存里每一颗的 `Class:`，`arm64-v8a` 要 `ELF64`、
  `armeabi-v7a` 要 `ELF32`，对不上就打印重拉命令并 `exit 2`。

两个方向都实测过。把 32 位缓存硬指给 arm64 包：

```
WRONG-ABI libEGL.so 是 ELF32，arm64-v8a 要 ELF64 —— 这批缓存是从别的机器拉的
  重拉：AURORA_ADB_SERIAL=<serial> AURORA_DEVLIBS=… bash pull-devlibs.sh …
（退出码 2）
```

换回正确缓存后全绿（退出码 0）：

```
cache /c/aurora-android/devlibs-arm64：8 只都是 ELF64，与 arm64-v8a 一致
OK  libSDL3.so：63 个图形符号全在真机上（共 8 个库）
OK  libaurora_launcher_lib.so：25 个图形符号全在真机上（共 8 个库）
```

注意别把闸门输出直接管道给 `tail`/`head`——那会拿到管道命令的退出码，`exit 2` 看起来像成功。

### 线程模型：游戏跑在 SDLThread 上

`SDLActivity.java:864` 起 `new Thread(new SDLMain(), "SDLThread")`，`SDL_main` 就跑在这条线程上，
而 `boot_body`（建 URLClassLoader → 反射 `main`）是它的直接下家。于是：

- MC 的 `SDL_CreateWindow` / `SDL_GL_CreateContext` / `SDL_GL_MakeCurrent` 与游戏渲染循环
  **同线程**，和桌面端「main 跑在窗口线程上」的形状一致，不需要我们把 GL 上下文跨线程递出去；
- 原来那条 `android_gl.rs` 自己 `eglMakeCurrent` 的 Surface 线程只留给 GLFW 那一代和
  「渲染自测」的三帧，两条按 `WindowBackend` 分岔，不并存；
- 起线程前 Java 侧已经卡好 `mSurface.mIsSurfaceReady && mHasFocus && mIsResumedCalled`
  （:859），所以 `SDL_main` 被调到时 Surface 已在 SDL 手里，不存在「先建窗口 Surface 后到」的竞态。

`SDL_main` 里的活儿跑完才返回；返回即 SDL 认为应用退出。一个槽位排队（`SDL_PENDING`），
连着点两次「进程内启动」当场拒绝第二次，不静默顶掉前一次——和 `android_gl::PENDING` 同规则。

### SDL3 只能有一份实例

这是本轮改动里最容易踩空的一条，也是把 `org.lwjgl.sdl.libname` 从属性表里**删掉**、并且
不再往实例 natives 目录复制 `libSDL3.so`（旧实例里已有的那颗要删）的原因：

`org.lwjgl.sdl.SDL`（`SDL.java:12`）是
`Library.loadNative(SDL.class, "org.lwjgl.sdl", Configuration.SDL_LIBRARY_NAME.get(
Platform.mapLibraryNameBundled("SDL3")), true)`。`loadNative` 的搜索顺序是
绝对路径 → classpath → `org.lwjgl.librarypath` 目录 → dlopen 按名。给了绝对路径或者
实例目录里有同名文件，它就 dlopen **那一份**；而 bionic 只按 realpath 去重，实例目录那颗和
APK 装的那颗是两个 inode。于是会出现两份 SDL3 全局状态：JNI 方法、JavaVM、Surface 全登记在
`SDLActivity` 用 `System.loadLibrary("SDL3")` 装上那份上，而 MC 调 `SDL_CreateWindow` 走的是
另一份——那份从没拿到过 Surface。test9 的 DebugLoader 原文
`Loading library: …/natives/26.4.1/libSDL3.so` 就是这个状态。

删掉之后 LWJGL 落到 `loadNativeFromSystem("libSDL3.so")`：按 soname 的 dlopen 走本进程
命名空间的搜索路径，命中的正是 `System.loadLibrary` 已经装上那一份，天然同实例。
预检也跟着改：九库闸门里 `libSDL3.so` 这一颗**按名验**而不是拼实例目录路径，
报「按名命中」而不是字节数。

### Manifest 与版本闸门

SDL 的 `onCreate` 用 `nativeCheckSDLThreadCounter()` 判断「原生代码是不是第一次跑」，
不为 0 且没开 `SDL_ANDROID_ALLOW_ACTIVITY_RECREATION` 时直接 `System.exit(0)`。
在进程内起 JVM 的前提下这等于把启动器一起带走，所以 `.SdlMinecraftActivity` 的
`configChanges` 按上游 android-project 的全集再补 `density|mcc|mnc|touchscreen|screenOrientation`，
外加 `alwaysRetainTaskState="true"`、`launchMode="singleTask"`、`screenOrientation="sensorLandscape"`。

另一道闸门是版本一致性：`SDLActivity.java:62-64` 的 `SDL_MAJOR/MINOR/MICRO_VERSION = 3.4.22`
必须等于 `nativeGetVersion()` 报回来的值，不符就直接弹「SDL C/Java version mismatch」。
我们的两档 `.so` 正是从同一个 tag 编的（`3.4.22` 串在二进制里核过），所以这条**只能靠同标签
构建来保证**，一旦有人换了 SDL 源码树又忘了同步 Java 侧文件，症状是「点开游戏弹一个框」。

### 本轮状态（真机版，`0.7.5.8-test10` / arm64-v8a / 26.4.1，2026-12-31）

先说被证实的那半句：**S1 窗口层在真机上是对的**，而且证据是 SDL 自己写的日志——

```
V/SDL(10917): nativeInitSDLThread() 1 time
V/SDL(10917): Running main function SDL_main from library
      /data/app/~~0MECnQc8TxTJwbtyYuGsmA==/com.aurora.launcher-70jbl8tEipANdjDf1r9z0w==/lib/arm64/libaurora_launcher_lib.so
I/RustStdoutStderr(10917): [aurora-boot] SDL_main：SDLThread 已接管，开始进程内启动
```

这一段把「整包 vendor + 继承 `SDLActivity` + 不编桩 `.so`」这个决定的三个前提一次全验掉了：
`getLibraries() = ["SDL3", "aurora_launcher_lib"]` 让 `getMainSharedObject()` 拼出的路径正是
APK 的 native 目录里那颗 Tauri cdylib；`SDL_android.c:851` 的 `dlsym` 拿到了 `SDL_main`；
`SDL_main` 跑在 `SDLThread` 上，于是 `boot_body`（建 `URLClassLoader` → 反射 `main`）
在这条线程上直接下家接上。`configChanges` 那一大串也没让 `nativeCheckSDLThreadCounter()`
判成「第二次跑」而 `System.exit(0)`——`nativeInitSDLThread() 1 time` 里的 `1` 就是第一次。

紧随其后是七颗库的加载记录，**`libSDL3.so` 这一颗是 LWJGL 自己按名命中的**，不是我们下发的路径：

```
[LWJGL] Loading library: libvulkan.so.1        → UnsatisfiedLinkError: Failed to locate library: libvulkan.so.1（唯一非致命的一条）
[LWJGL] Loading library: …/natives/26.4.1/libshaderc.so
[LWJGL] Loading library: libEGL.so
[LWJGL] Loading library: …/natives/26.4.1/libspirv-cross.so
[LWJGL] Loading library: SDL3
[LWJGL] Loading library: …/natives/26.4.1/libopenal.so
[LWJGL] Loading library: …/natives/26.4.1/libfreetype.so
[11:05:03] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
```

`Loading library: SDL3` 这条走的是 `loadNativeFromSystem("libSDL3.so")`，也就是上一节说的那半句：
不给绝对路径，LWJGL 就命中 `System.loadLibrary` 早已装上的那一份，全局状态只有一份。
`libEGL.so`（不带 `.1`）由 test9 那三条属性顶开，MC 一路走到 `Main.java:276` 的
`new Minecraft()` 与 `RenderSystem.initBackendSystem(RenderSystem.java:208)`——
比上一版的 `Description: Loading library OpenGL` 深了整整一层加载器阶段。

**然后停在一个我们此前完全没算到的地方**：`Description: Initializing game`，
`java.lang.InternalError` 套 `UnsatisfiedLinkError`：

```
java.lang.InternalError: java.lang.UnsatisfiedLinkError: 'short org.lwjgl.system.libffi.LibFFI.FFI_TYPE_DOUBLE()'
	at com.mojang.blaze3d.platform.SdlDebug.<clinit>(SdlDebug.java:14)
	at com.mojang.blaze3d.systems.RenderSystem.initBackendSystem(RenderSystem.java:208)
	at net.minecraft.client.Minecraft.<init>(Minecraft.java:502)
	at net.minecraft.client.main.Main.main(Main.java:276)
Caused by: java.lang.UnsatisfiedLinkError: 'short org.lwjgl.system.libffi.LibFFI.FFI_TYPE_DOUBLE()'
	at org.lwjgl.system.libffi.LibFFI.FFI_TYPE_DOUBLE(Native Method)
	at org.lwjgl.system.libffi.LibFFI.<clinit>(LibFFI.java:32)
	at org.lwjgl.sdl.SDL_LogOutputFunctionI.<clinit>(SDL_LogOutputFunctionI.java:23)
```

这条路的形状值得记下来：它不是 MC 主动调 SDL 回调，而是 blaze3d 的 `SdlDebug` 里一个 lambda
→ `InnerClassLambdaMetafactory` 要 define 一个隐藏类 → 触发 `SDL_LogOutputFunctionI` 的 `<clinit>`
→ 它建 `Callback.Descriptor` → `LibFFI.<clinit>` 直接调 native 的 `FFI_TYPE_DOUBLE()`。
而 `scripts/lwjgl-core-pack.sh` 当时把 `generated/c/org_lwjgl_system_libffi_*.c` 整块剔了，
上游又只 vendored libffi 的**头**、没有实现，于是这颗库天生缺一个类初始化的依赖。
下一节是补法与证据。

[本节引用上游 SDL 3.4.22 的 `SDLActivity.java` / `SDL_android.c` 行号与 LWJGL 3.4.3 的
`SDL.java` / `Library.java` / `Configuration.java` / `LibFFI.java`；真机部分为
`0.7.5.8-test10` 装机后的 logcat 原文（前缀 `I/RustStdoutStderr`，release 包不可 debug，
stdout 是唯一通道），存档 `/c/aurora-android/shots/t10c.log`。]

## libffi 之墙：回调机制在安卓上没有实现

test10 那句 `'short org.lwjgl.system.libffi.LibFFI.FFI_TYPE_DOUBLE()'` 的成因很短：
LWJGL 3.4.3 的 `modules/lwjgl/core/src/main/c/libffi/` 里只有 `ffi.h` 与各架构的
`ffitarget.h`，**没有任何 .c**——上游的 `config/linux/build.xml` 是链一个外部
`libffi.a` 进来的，而 Maven Central 上的 `lwjgl` 构件根本没有 android 分类器。
所以 `generated/c/org_lwjgl_system_libffi_*.c` 这三颗（`LibFFI` / `FFICIF` / `FFIClosure`）
编出来就是一批「声明了但没人实现」的 JNI 入口：`System.load` 成功、`RegisterNatives` 成功、
一调就 `UnsatisfiedLinkError`。要么自己编 libffi，要么永远进不了 SDL 回调这条路。

### 为什么必须静态接进 `liblwjgl.so`，而不是多装一颗 `libffi.so`

`FFICIF.c` / `FFIClosure.c` 各自只导出一个方法，实测就是这两条：

```
Java_org_lwjgl_system_libffi_FFICIF_offsets
Java_org_lwjgl_system_libffi_FFIClosure_offsets
```

它们把 `offsetof` / `alignof` / `sizeof(ffi_cif)`、`sizeof(ffi_closure)` 算成数组交给 Java，
Java 侧照这个布局自己分配一块内存，再把它**指回** libffi 的原生函数里用。也就是说
「谁分配」和「谁填写」之间没有类型系统兜底，只有头文件一致这一个保证。所以
`scripts/libffi-pack.sh` 不做版本协商，直接让 libffi 与那三颗绑定**共用同一份头的字节**：
`ffi.h` / `ffitarget.h` 原样复制 LWJGL vendored 的那一份。核对过这件事是安全的——
把上游 3.8.3 的 `include/ffi.h.in` 按 android 取值展开后与之逐行 diff，差异只有
TARGET 保护宏被注释、`HAVE_LONG_DOUBLE 0`、macOS 的 `FFI_EXEC_TRAMPOLINE_TABLE` 分支、
版本号字符串四处，**结构体与常量布局一字不差**。
静态接入还顺带少一次 dlopen 预检（九库闸门就是逐颗验的，多一颗多一个失败面）。

### 编哪些、开哪些宏

取的是 libffi 官方发布 tarball `3.8.3`（MIT；SHA-256
`ec4eced49619165c5a18a66b00a0a501250e74eb1b0e7b6547c8beabf95a98e2` 与 release 页一致，
脚本里钉死），不是别家启动器改过的成品。每个 ABI 八个编译单元：

```
src/prep_cif.c  src/types.c  src/raw_api.c  src/java_raw_api.c
src/closures.c  src/tramp.c  src/<arch>/ffi.c  src/<arch>/sysv.S
```

`fficonfig.h` 由上游模板 `fficonfig.h.in` 生成，只把命中的 `#undef` 换成 `#define`，
取值直接抄 libffi 自己 `configure.ac` 的 `*-linux-android*` 分支：`FFI_MMAP_EXEC_WRIT 1`
（W^X 环境走「同一文件两次映射」那条路）、`FFI_EXEC_TRAMPOLINE_TABLE 0`（那是 Apple 专属）、
`HAVE_MEMFD_CREATE` 不定义（NDK 在 API<30 不导出它，Termux 那边同样 `--disable`）。
模板尾部那段 `FFI_HIDDEN` 推导（`HAVE_HIDDEN_VISIBILITY_ATTRIBUTE` + `LIBFFI_ASM` 两支）
必须跟着走——自己手写配置头会漏掉它，后果是汇编侧的 `.hidden` 全丢、内部符号整批泄进导出表，
更直接的后果是 `ffi_common.h` 里那些带 `FFI_HIDDEN` 的原型在 `expected ')' after type name` 处炸。

编译开关与 `lwjgl-core-pack.sh` 的 `COMMON` **逐字对齐**，这不是形式主义：
`-D_FILE_OFFSET_BITS=64` 在 armv7 上会把 `ftruncate`→`ftruncate64`、`mmap`→`mmap64`、
`pwrite`→`pwrite64` 改名，两边不一致的话同一颗 `liblwjgl.so` 里就会出现两种 `off_t` ABI。
另外 `long double` 是真事不是假设：NDK clang 实测 aarch64 上 `sizeof(long double)==16`、
armv7 上是 `8`，而 LWJGL 那份共用头把 `HAVE_LONG_DOUBLE` 钉成 `0`，
于是两档都是 `FFI_TYPE_LONGDOUBLE == FFI_TYPE_DOUBLE`，`types.c` 里那条分支不会分叉。

### 运行时那一头：闭包内存要落在能执行的文件上

`src/closures.c` 找临时目录的顺序是 `LIBFFI_TMPDIR` → `TMPDIR` → `/tmp` → `/var/tmp` →
`/dev/shm` → `HOME` → 再拿 mtab 试。bionic 上 `/tmp` 不存在、`TMPDIR` 可能指着从没建过的
Termux 目录（JNA 那关就是栽在同一件事上），`HOME` 是 `/`。所以 `android_boot.rs` 在
`preflight_native_libs` **之前**下了一条：

```rust
crate::android_runtime::set_env("LIBFFI_TMPDIR", &plan.natives_dir);
```

选 natives 目录的理由不是「这里能写」，而是「这一轮已经证明这里能执行」——同一目录里的
`.so` 刚刚被链接器映射成代码段，同一套挂载属性自然也能让 libffi 映射它的 trampoline。
用 `setenv` 而不是 `-D` 是因为这条根本没有命令行：`closures.c` 读的是进程 `environ`，
而进程内 JVM 的参数只有 `JavaVMInitArgs` 与 `setProperty` 那两条通道。

### 装机前的三道静态闸门（两档实测）

`libffi-pack.sh` 结尾自己编一遍那三颗绑定、和 libffi 的目标文件链成一个临时 `.so`，然后：

1. **绑定层要的 `ffi_*` 一个不缺**——`ffi_*` 缺口 = 无；
2. **GLOBAL 未定义符号必须在 NDK 的 API-24 stub 表里**（`sysroot/usr/lib/<triple>/24/` 下
   `libc/libdl/liblog/libm` 四张表，arm64 1,457 项、arm 1,540 项）——解析不到 = 无；
3. **WEAK 单独列出**：arm64 只有 `memfd_create`，来自 NDK 30 的
   `libclang_rt.builtins-aarch64-android.a(aarch64.c.o)`。weak 不会在 API<30 上拦 `dlopen`，
   NDK 26 那颗归档里根本没有这个引用；`closures.o` 自己也不引它（`llvm-nm -u` 单独验过）。

这一环针对的就是 selftest10 变砖那一类事故：链接期允许未定义符号，真机上 `dlopen` 才当场报
`cannot locate symbol`，而报的时候人已经在手机跟前了。产物落定后 `liblwjgl.so` 变成
451,552 B / 358,876 B，`Java_org_lwjgl_*` 从 1,926 涨到 1,980（`+52` 条 `LibFFI`
`+2` 条 `FFICIF_offsets` / `FFIClosure_offsets`），`DT_NEEDED` 仍是
`libdl.so / liblog.so / libc.so` 三颗——没有 `libffi.so`，证明是静态接上的。
`gate-0758.sh` 第 4 环就是拿这三条对着**包内**那颗再验一遍（`ffi_call` 已定义、绑定导出 54、
仍未解析的 `ffi_*` 为 0），并把「包内符号集哈希 == 上游 staged 那颗」一起当装机前置条件。

### 许可与来源

libffi 是 MIT（`LICENSE` 在源码树里），与本项目 MIT 兼容，可以名正言顺地静态接进我们编的
`liblwjgl.so`；LWJGL 本体是 BSD-3-Clause。两节的致谢在 [README](../../README.md) 的
「安卓原生层的地基来自这些上游」。

> 待补：以上都是源码级推演 + 静态闸门。`0.7.5.8-test11` 的装机结果见下一节——那一节里
> libffi 这条已经**被真机证实**（MC 自己的 SDL 日志桥打出来了），但第一帧还没有，
> 「这条路能用」这句话仍然没说出口。

## test11 真机：libffi 过了，墙挪到 GL 后端

包 `Aurora-Launcher-0.7.5.8-test11-arm64-release.apk`（19,536,587 B，SHA-256
`3b724f556b3d78d3e6cfff5a8a2d0a63bebb7bfb0f68e449f7157af374a8e0fc`），装机后回读设备上那份
`sha256sum` 与之完全一致；闸门七项全过，其中第 4 环读的是包内那颗
`liblwjgl.so`：`ffi_call` 已定义、`Java_org_lwjgl_system_libffi_*` 54 个、仍未解析的 `ffi_*` 0 个，
导出符号集哈希与 staged 那颗一致（`aca7cbc73b19a4ee3baa4d8b`，两边都 451,552 B）。
启动结论行里原生层那一串也变成 `liblwjgl.so 451552`。

**libffi 这一关的判据不是「没报错」，而是 MC 主动打了东西出来**：

```
[11:48:40] [Render thread/INFO]: SDL [SYSTEM]: App name: Minecraft
[11:48:40] [Render thread/INFO]: SDL [SYSTEM]: App version: 26.4.1
[11:48:40] [Render thread/INFO]: SDL [SYSTEM]: App ID: com.mojang.minecraft
[11:48:40] [Render thread/INFO]: SDL [SYSTEM]: SDL revision: SDL-3.4.22-HEAD-HASH-NOTFOUND
```

这四行是 blaze3d 的 `SdlDebug` 装上 SDL 日志回调之后由回调送回来的——而注册那条回调走的正是
test10 死掉的 `SDL_LogOutputFunctionI.<clinit>` → `Callback.Descriptor` → libffi 闭包。
同一份 logcat 里 `FFI_TYPE_DOUBLE` 出现 0 次。窗口侧也照旧成立：

```
V/SDL: nativeInitSDLThread() 1 time
V/SDL: Running main function SDL_main from library
      /data/app/~~JwI9Znh6icB5c_40riaYnA==/com.aurora.launcher-doxFtlduCGs2aaFDEZGZ3A==/lib/arm64/libaurora_launcher_lib.so
I/RustStdoutStderr: [aurora-boot] SDL_main：SDLThread 已接管，开始进程内启动
```

七颗 loader 的 DebugLoader 记录（`libvulkan.so.1` 是唯一非致命的那条）：

```
[LWJGL] Loading library: libvulkan.so.1   → UnsatisfiedLinkError: Failed to locate library: libvulkan.so.1
[LWJGL] Loading library: SDL3             → 按名命中 APK 那一份（没有第二份实例）
[LWJGL] Loading library: libEGL.so        → Loaded from system paths: /system/lib64/libEGL.so
[LWJGL] Loading library: …/libfreetype.so / libshaderc.so / libspirv-cross.so / libopenal.so
[11:48:40] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
[11:48:40] [Render thread/INFO]: Setting user: Player
```

MC 一路走到 `Minecraft.<init>` 里挑后端，两次都失败，顺序很关键：

```
[Render thread/ERROR]: Failed to create backend Vulkan
  com.mojang.renderpearl.api.device.BackendCreationException: Vulkan loader library is missing
	at com.mojang.renderpearl.backend.vulkan.VulkanBackend.loadLibrary(VulkanBackend.java:73)
	at net.minecraft.client.Minecraft.<init>(Minecraft.java:522)
[Render thread/ERROR]: Failed to create backend OpenGL
  BackendCreationException: Failed to create window for OpenGL context: Couldn't find matching EGL config
      (call to eglChooseConfig failed, reporting an error of EGL_BAD_ATTRIBUTE)
	at com.mojang.renderpearl.backend.opengl.GlDevice.<init>(GlDevice.java:85)
	at com.mojang.renderpearl.backend.opengl.GlBackend.createDevice(GlBackend.java:73)
	at net.minecraft.client.Minecraft.<init>(Minecraft.java:525)
```

同一轮 WindowManager 里确实出现了这个进程的新窗口（`Window{6fd764e u0 Minecraft}`，pid 与
`RustStdoutStderr` 同一个 18563），所以「SDL 建窗口」这一段是通的，卡的是**上下文**。

### 那句 `EGL_BAD_ATTRIBUTE` 不是我们的构建缺陷

`javap -c` 把 MC 要什么摆得清清楚楚。`GlDevice.<init>` 先调
`GlBackend.createWindow("Minecraft - RenderPearl OpenGL Hidden Utility Window", 320, 480, …)`，
而 `createWindow` 的前五条字节码全是 `SDL_GL_SetAttribute`：

```
17, 3   → SDL_GL_CONTEXT_MAJOR_VERSION = 3
18, 3   → SDL_GL_CONTEXT_MINOR_VERSION = 3
19, 2   → SDL_GL_CONTEXT_FLAGS         = SDL_GL_CONTEXT_FORWARD_COMPATIBLE_FLAG
20, 1   → SDL_GL_CONTEXT_PROFILE_MASK  = SDL_GL_CONTEXT_PROFILE_CORE
22, 1   → SDL_GL_CONTEXT_RELEASE_BEHAVIOR = FLUSH
SDL_CreateWindow(..., 2L /* SDL_WINDOW_OPENGL */)
```

（编号按 `include/SDL3/SDL_video.h` 里 `SDL_GLAttr` 的声明顺序数，0 起。）
也就是说 MC 26.4 的 OpenGL 后端要的是**桌面 OpenGL 3.3 core / forward-compatible**，
不是 GLES。SDL 的 EGL 侧于是带着 `EGL_OPENGL_BIT` 去 `eglChooseConfig`，而安卓驱动只发布
ES 那几位——按 EGL 规范，`EGL_RENDERABLE_TYPE` 里出现驱动不支持的位就是
`EGL_BAD_ATTRIBUTE`（不是「返回 0 个配置」）。这条测试机也只有 OpenGL ES 3.2、没有桌面 GL，
所以 **OpenGL 后端在纯平台驱动的安卓上必死**，跟我们的 `.so` 编得对不对无关。
这也解释了启动结论里那句「没有能顶住 SDL 窗口层的渲染档位」：能顶住桌面 GL 的从来不是平台驱动，
而是 ANGLE / Zink 这类「把桌面 GL 落到 Vulkan 上」的实现——那正是档位表存在的理由。

### 所以第一帧走 Vulkan，只差一条属性

`VulkanBackend.loadLibrary` 的字节码比 OpenGL 那条友好得多：

```
isVulkanLoaderAvailable()  → try { VK.getFunctionProvider() } catch { false }
VK.getFunctionProvider().getPath()  → SDL_Vulkan_LoadLibrary(path)
SDL_Vulkan_GetVkGetInstanceProcAddr()  → 与 provider 里的 vkGetInstanceProcAddr 比对
```

整条链只卡 LWJGL 能不能 dlopen 到 Vulkan loader。而 LWJGL 3.4.3 的 `VK`（`VK.java:71`）在
LINUX 分支——它没有 ANDROID，把安卓当 LINUX——把默认名写死成 `libvulkan.so.1`，
安卓的公开名恰恰没有 `.1`。真机上这两颗都在：

```
/system/lib64/libvulkan.so              274,896 B
/vendor/lib64/hw/vulkan.adreno.so     4,461,504 B
```

我们编的 `libSDL3.so` 也带全 `SDL_Vulkan_{LoadLibrary,UnloadLibrary,GetVkGetInstanceProcAddr,
GetInstanceExtensions,CreateSurface,DestroySurface,GetPresentationSupport}` 七颗。
于是 test12 起多下发一条（只对 `is_file()` 且 `open_lib()` 真能 dlopen 到的才下发，
理由同 `lwjgl_lib_props` 那条铁律）：

```rust
sys_props.push(("org.lwjgl.vulkan.libname".to_string(), "/system/lib64/libvulkan.so"));
```

### 第三条独立的墙：重打包的 JRE 里没有 cacerts

同一份日志里还有一条与图形无关、但迟早要还的：

```
Caused by: java.security.InvalidAlgorithmParameterException: the trustAnchors parameter must be non-empty
[Download-1/WARN]: Services are unavailable, unable to fetch uri for SESSION/getProfileById
[Minecraft Services Discovery/WARN]: Failed to connect
[Download-2/ERROR]: Failed to fetch user properties  (AuthenticationUnavailableException)
```

根因在我们自己的运行层包里：`aurora-android-jre-25-*.zip` 里有
`java/conf/security/java.security`、`java/lib/security/blocked.certs`、
`java/lib/security/public_suffix_list.dat`，**唯独没有 `cacerts`**——Termux 的 OpenJDK 包本来就不带它，
信任库在 Termux 的 `ca-certificates` 包里（`$PREFIX/etc/tls/cacerts`）。HotSpot 找不到信任锚，
任何 HTTPS 都在握手前就死，MC 的服务发现与正版资料拉取因此全废。
这一条本轮**没修**，是故意的：test12 只动 Vulkan 那一条属性，两件事一起改就分不清是谁把路走通的。
修法上也不该把 `cacerts` 塞进 APK 或仓库（本仓库不携带第三方二进制/产物），
而是照 JNA aar 那套：运行时按镜像取 Termux 的 `ca-certificates`、校验 SHA-256、抽这一颗、
再下发 `javax.net.ssl.trustStore` + `trustStoreType=PKCS12`。

### 这一轮能说什么、不能说什么

能说：libffi 静态接入在真机上生效（MC 的 SDL 日志回调跑起来了）；S1 窗口层在真机上成立
（`SDL_main` 被 SDL 调起、`Minecraft` 窗口进了 WindowManager）；七个 loader 全过；
MC 从「Loading library OpenGL」推进到了 `Minecraft.<init>` 里选后端。
不能说：这条路能用——**GL 或 Vulkan 上下文一个都没建成，一帧都没上屏**，
`screen_off_timeout` 之外这台机器此刻显示的还是启动器界面。第一帧的证据要等 test12。

## test12 真机：Vulkan loader 认到了，最后一颗是 vma

包 `Aurora-Launcher-0.7.5.8-test12-arm64-release.apk`（19,536,587 B，SHA-256
`566a2d9984f9f73204e9505d961fb7c1bb2664b6dd427b4e26df3e96b340cb4a`），闸门七项全过、装机回读
哈希一致。这一轮只多了一条 `org.lwjgl.vulkan.libname`，结果很干净：

```
I/RustStdoutStderr: [LWJGL] Loading library: /system/lib64/libvulkan.so
I/RustStdoutStderr: 	Module: org.lwjgl.vulkan
I/RustStdoutStderr: [LWJGL] Loading JNI library: …/natives/26.4.1/liblwjgl.so
I/RustStdoutStderr: [LWJGL] Loading library: SDL3 → Loaded from system paths: …/base.apk!/lib/arm64-v8a/libSDL3.so
V/SDL: nativeInitSDLThread() 1 time
V/SDL: Running main function SDL_main from library /data/app/…/lib/arm64/libaurora_launcher_lib.so
I/RustStdoutStderr: [aurora-boot] SDL_main：SDLThread 已接管，开始进程内启动
```

test11 那两条 `Failed to create backend Vulkan` / `Failed to create backend OpenGL` **都不再出现**——
不是因为后端建起来了，而是 MC 死得更早：`loadLibraries()` 那一步就崩了，压根没走到
`Minecraft.<init>`。新的崩溃报告是这一轮的靶心：

```
Description: Loading library vma
java.lang.UnsatisfiedLinkError: Failed to locate library: liblwjgl_vma.so
	at org.lwjgl.system.Library.loadSystem(Library.java:177)
	at org.lwjgl.util.vma.LibVma.<clinit>(LibVma.java:17)
	at org.lwjgl.util.vma.Vma.<clinit>(Vma.java:24)
	at com.mojang.blaze3d.platform.NativeLibrariesBootstrap.loadVma(NativeLibrariesBootstrap.java:348)
	at com.mojang.blaze3d.platform.NativeLibrariesBootstrap.loadLWJGLLibrary(…:218)
	at com.mojang.blaze3d.platform.NativeLibrariesBootstrap.loadLibraries(…:108)
	at net.minecraft.client.main.Main.main(Main.java:141)
```

LWJGL 自己把原因说透了：`Platform/architecture mismatch detected for module: org.lwjgl.vma
— Platform available on classpath: linux/x64`。Mojang 那颗 `lwjgl-vma` natives 只有 glibc x64，
和 core/opengl/stb 一样得自己为 bionic 编。

### `loadLibraries()` 的完整表：一次数清还差几颗

一轮只撞一颗太慢，所以把 `com/mojang/blaze3d/platform/NativeLibrariesBootstrap.class` 整个
`javap -c` 了一遍。`loadLibraries()` 的真实顺序是：

```
createAndCheckDirectory("jna.tmpdir") → loadJNA()
configureLWJGLLibraryPath() → createAndCheckDirectory(…) → createAndCheckDirectory("io.netty.native.workdir")
loadLWJGLLibrary("LWJGL system", loadLWJGLSystem)
tryLoadingVulkan()                       // 唯一自带 catch(Throwable) 的那个
list = [SDL, OpenGL, OpenAL, STB, freetype, shaderc, spvc, vma]
Collections.shuffle(list)                // 所以每次启动的加载顺序都不一样
for name in list: loadLWJGLLibrary(…, name)   // 中间还夹一次 VulkanFeatureSets.bootstrap()
失败 → CrashReport.forThrowable(t, "Loading libraries")，并写 "Loading order" / "Loading index" / "Library load time: {} ms"
```

也就是说 MC 26.4.1 在 `Main` 里就点名要 **core + SDL + OpenGL + OpenAL + STB + freetype +
shaderc + spvc + vma + JNA** 这一整批，`vma` 是这批里我们唯一没有的。补掉它，`loadLibraries()`
就齐了，下一站回到后端选择那一层（test11 量到的那两条）。

顺带一条非致命的：`net.minecraft.SystemReport` 想要 `oshi-core`，日志里是
`IllegalStateException: No SystemInfoProvider found`，但它被 `SystemReport.ignoreErrors` 包住，
只影响崩溃报告里硬件/软件那两组内容，不影响启动。

### vma 这颗怎么编：`scripts/vma-pack.sh`

好消息是**不用去上游取任何新东西**：LWJGL 3.4.3 把 VMA 的头一起 vendored 了——
`modules/lwjgl/vma/src/main/c/vk_mem_alloc.h`，许可证原文就在同模块的 `vma_license.txt`（AMD 的 MIT）。
绑定只有两个 TU（`org_lwjgl_util_vma_Vma.cpp` + `org_lwjgl_util_vma_LibVma.cpp`），
上游那份生成文件里的宏直接抄，脚本一个都不覆盖，其中两处决定了这颗的形状：

- `VMA_STATIC_VULKAN_FUNCTIONS 0` 且 `VMA_DYNAMIC_VULKAN_FUNCTIONS 0`：VMA 的 Vulkan 入口点由调用方
  通过 `VmaVulkanFunctions` 传进来，所以这颗 **不需要 `DT_NEEDED libvulkan.so`**。安卓上
  `libvulkan.so` 没有 `.1` 后缀，少一条依赖就少一处对不上。
- `VMA_SYSTEM_ALIGNED_MALLOC/FREE` 指向 `org_lwjgl_aligned_alloc/free`（core 的 `lwjgl_malloc.h`），
  靠 `#define LWJGL_MALLOC_LIB org_lwjgl_util_vma_LibVma` 在每个 TU 里各生成一份，
  所以也不用链到 `liblwjgl.so`。

三处需要判断的地方，都留下了证据：

1. **期望导出集要按非 Windows 分支算。** `nvmaGetMemoryWin32Handle` / `…Handle2` 被
   `#ifdef LWJGL_WINDOWS` 圈住，上游自己的 Linux 版 `liblwjgl_vma.so` 同样没有这两颗，而 MC 在
   Linux 上跑的就是这份 jar——所以「按文本 grep 全部 `Java_` 名字」会误报缺失。脚本用 awk 跳过
   `#ifdef LWJGL_WINDOWS … #endif` 之后再数，得 72 个。
2. **多出来的那颗是合法的。** 实际导出 73 个，多的 `Java_org_lwjgl_util_vma_LibVma_setupMalloc`
   由 `lwjgl_malloc.h` 里的宏生成，按源码文本数不到。闸门允许它，别的额外名字一律失败。
3. **libc++ 是真依赖，不能赌。** 第一版用 C 驱动链，未解析表里留下 13 个
   `_ZNSt6__ndk1…`（`std::mutex` / `std::shared_mutex` / `std::condition_variable`）加
   `operator delete(void*, size_t)`、`__cxa_pure_virtual`——`DT_NEEDED` 只有 libdl/liblog/libm/libc，
   也就是说这些符号既不在这颗里、也没人提供。这正是 selftest10 变砖那一类形态：链接期与装机前
   静态检查看不出来，`System.loadLibrary` 之后才炸。改成 C++ 驱动 + `-static-libstdc++`
   把 libc++ 收进来，两档都干净收敛。

产物：arm64-v8a **379,440 B**、armeabi-v7a **292,952 B**，`SONAME = liblwjgl_vma.so`，
`DT_NEEDED` 只有 `libdl.so / liblog.so / libm.so / libc.so`，无 glibc soname，绑定面 72 颗全在。

接线三处：随 APK 装（`install_bundled_library` 的清单从三颗变四颗，LWJGL 靠
`org.lwjgl.librarypath` 在 natives 目录里找到它，不需要额外属性）；`ANDROID_NATIVE_PRECHECK`
九颗变**十颗**（起 JVM 之前逐个 dlopen，缺哪颗当场报哪颗）；装机闸门加 4b 环
（vma 导出 ≥72、`setupMalloc` 在位、`_Z`/`vma_`/`vk` 未解析为 0）并把这颗也纳入 symhash 比对。

> 这一轮的结论边界照旧：Vulkan loader 这条路**在真机上被 LWJGL 认到了**，但后端还没建起来，
> 上下文一个没有、一帧没上屏。test13（带 `liblwjgl_vma.so`）才是看能不能开出上下文的那一轮。

## test13 真机：十颗齐了，窗口开出来，进程死在 flite 上

包身份先钉住：`Aurora-Launcher-0.7.5.8-test13-arm64-release.apk` 共 19,917,590 B，
SHA-256 `9d1fe660a5afb03d77324cb9e67976e3e3eda02bfd063b312e78e9dfd2909b48`，装机后
`install-test.sh` 回读设备上的包哈希逐字节相同（`want=… got=…`）。闸门 16 项全绿，其中
`liblwjgl_vma.so：vma 绑定导出 73（应 72+）、setupMalloc 1、C++/vma/vk 未解析 0`，
symhash 与上游 `liblwjgl_vma-arm64-v8a.so` 一致（包内 379,440 B / 源 379,440 B）。
启动那一步的坐标是这一轮重量的：侧栏「游戏实例」文字带 y 784–819 → (330,801)，
实例卡里「进程内启动」图标 x 883–911 + 文字 x 946–1119、y 929–1001 → 中心 (1000,965)。
第一轮按旧坐标点空过一次（屏上还停在「总览」），原因是这一版页面滚动位置不同，
所以坐标每轮重量、点完先看右栏有没有变（44,311 个采样块变化才算数）。

### 十颗点齐之后，`loadLibraries()` 这一关整段过了

23,849 行 logcat 里 `Description:` / `Loading libraries` / `Loading order` **一条都没有**——
test12 那句 `CrashReport.forThrowable(t, "Loading libraries")` 不再出现。原生层的加载轨迹：

```
[LWJGL] Loading library: /system/lib64/libvulkan.so
        Module: org.lwjgl.vulkan
[LWJGL] Loading library: …/natives/26.4.1/libfreetype.so
[LWJGL] Loading library: …/natives/26.4.1/libspirv-cross.so
[LWJGL] Loading library: …/natives/26.4.1/libshaderc.so
[LWJGL] Loading library: …/natives/26.4.1/libopenal.so
[LWJGL] Loading library: libEGL.so
        libEGL.so not found in org.lwjgl.librarypath=…/natives/26.4.1
        Loaded from system paths: /system/lib64/libEGL.so
[LWJGL] Loading library: SDL3
```

启动自检那行也第一次给出了完整口径：`原生层装入 19 颗、十颗致命库可加载：… liblwjgl_vma.so 379440`。

### 后端建起来了，窗口也开出来了

这是十一轮以来第一次有图形上下文出现在日志里：

```
[12:25:52] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
[12:25:52] [Render thread/INFO]: Using graphics backend Vulkan, using drivers: 1.4.295 Qualcomm Technologies Inc. Adreno Vulkan Driver
[12:25:52] [Render thread/INFO]: Using graphics device: Adreno (TM) 840 (QUALCOMM)
[12:25:52] [Render thread/INFO]: Using graphics device extensions: … VK_KHR_android_surface (I), VK_KHR_swapchain (D), VK_KHR_surface (I), VK_EXT_debug_utils (I)
[12:25:52] [Render thread/INFO]: Created window using SDL video driver: android
```

`VK_KHR_android_surface` + `VK_KHR_swapchain` 都在，`SDL video driver: android` 说明
SDL 那层把 Surface 交下去了；`Enabling optional FeatureSet [EXT MultiDraw] / [Wireframe] /
[Calibrated Timestamps]` 是 LWJGL 的 FeatureSet 协商在真机走完。test11 那句
`EGL_BAD_ATTRIBUTE`（MC 的 OpenGL 后端要桌面 GL 3.3 core）和 test12 那句 `Loading library vma`
都不再出现——**第一帧该走 Vulkan 这个判断，到这一轮是被真机接住了**。

音频侧也起来了：`Supported backends: pulse, opensl, alsa, null, wave` →
`Failed to initialize backend "pulse"` → `Initialized backend "opensl"`。

### 然后进程不是抛异常死的，是 signal 11

```
Dec 31, 2026 12:25:53 PM com.sun.jna.NativeLibrary loadLibrary
INFO: Looking for library 'flite'
E/libsigchain(26990): reverting to SIG_DFL handler for signal 11, ucontext 0x7c0d17ce20
I/ActivityManager( 4782): Process com.aurora.launcher (pid 26990) has died: fg  TOP
I/Zygote  ( 3332): Process 26990 exited due to signal 11 (Segmentation fault)
```

最后一行 Java 输出是 JNA 在找 `flite`。归属靠的是三条**否定**证据，不是时间巧合：
`Looking for library 'flite_cmu_us_kal16'` 没出现（它在 flite 之后一步），
`Error while loading the narrator` 和 `ERROR : Couldn't load Narrator library` 也一行没有
（整份 log 里 `Narrator|text2speech` 命中 0 行）。也就是说 `NarratorLinux` 的构造**根本没返回**，
死在 JNA 找 `libflite.so` 这一步里面——Java 侧的 `catch` 拦不住 SIGSEGV。

### 这条路径为什么在安卓上躲不掉（字节码）

26.4.1 的版本 JSON 钉的是 `com.mojang:text2speech:1.19.12`。`javap -c` 读出来：

- `net.minecraft.client.GameNarrator.<init>`：`invokestatic Narrator.getNarrator()`，无条件、无 handler；
- `Narrator.getNarrator()`：`os.name.toLowerCase()` 含 `linux` → `setJNAPath(":")` → `new NarratorLinux()`，
  整段包在 `Exception table: 0 33 → 86 Class java/lang/Throwable` 里，兜底是 `NarratorDummy`；
- `NarratorLinux.<init>`：`FliteLibrary.loadNative()` → `CmuUsKal16.loadNative()` →
  `flite_init()` 非 0 抛 `InitializeException` → `register_cmu_us_kal16(null)` 返回 NULL 也抛；
- `FliteLibrary.loadNative()`：`Native.register(FliteLibrary.class, NativeLibrary.getInstance("flite"))`，
  `catch(Throwable)` → `InitializeException("Failed to load library flite")`；
- `CmuUsKal16.loadNative()`：同一套，库名 `flite_cmu_us_kal16`。

我们那颗 Termux 重打包 JVM 报的 `os.name` 就是 `Linux`，所以 flite 这条路必走；
机上没有 `libflite.so`，JNA 按名字 dlopen 失败后转去跑 `ldconfig -p` 兜底搜索
（真机日志里紧挨着的 `Java_java_lang_ProcessImpl_forkAndExec+1320` 栈就是那次 fork），
而这次搜索把宿主进程撞成了 SIGSEGV。`jna.noclasspath=true` 已经关掉了「从 jar 抽 glibc 那颗」，
所以问题不在抽错库，而在**没找到之后的兜底**。

### 这一轮的修法：两颗桩，把结局交回 MC 自己的 Java 兜底

新增 `scripts/flite-stub-pack.sh`，编 `libflite.so`（arm64 6,112 B）与
`libflite_cmu_us_kal16.so`（arm64 5,544 B）。这两份 C 文件是本仓库自己写的（MIT），
没有抄上游 CMU Flite 的源码或符号表，只按 `javap -p` 读到的六个 native 方法名对齐：
`flite_init` / `flite_synth_text` / `utt_wave` / `play_wave` / `cst_wave_rescale` /
`delete_utterance`，kal16 那颗只有 `register_cmu_us_kal16`。

**`register_cmu_us_kal16` 故意返回 NULL**：MC 看到 NULL 就抛
`InitializeException("flite_cmu_us_kal16 failed to register")`，`getNarrator()` 捕获后换
`NarratorDummy`，并在日志里留下 `Error while loading the narrator`。这句话在 test14 里同时是
两个证据——桩被 dlopen 到了，以及崩溃点已经从原生挪回 Java。

为什么不干脆编真 flite：flite 的放音走 `play_wave` → OSS/ALSA，bionic 上两条都没有，
真编一份只是把崩溃点从 dlopen 挪到放音；朗读在安卓上本来就该交给系统无障碍服务。

接线三处：`install_bundled_library` 清单从四颗变六颗；新增 `jna.library.path=<natives 目录>`
（`jna.boot.library.path` 只管 `libjnidispatch.so`，应用层按名字加载看的是这一条）；
`release-apk-abi.sh` 的烤入清单加两颗；闸门加 4c 环（六符号逐条点名 + kal16 的
`register_cmu_us_kal16` 在位）并把两颗纳入 symhash 比对。

### 这一轮同时暴露的三处非致命缺口

日志已经拍到，但都还没修，按轻重排：

1. **资源对象不全**：`Failed to open pack …/assets/objects/37/37113b3d…`、
   `NoSuchFileException …/assets/objects/80/8030dd9d…`、`Failed to parse vanilla pack metadata`。
   虚拟资源包打不开，进世界前就会体现成材质缺失——这是启动器侧资源下载/校验的活。
2. **HTTPS 全断**：`[Minecraft Services Discovery/WARN]: Failed to connect`、
   `Services are unavailable`、`Failed to fetch user properties`。根因是 test11 已经定位的
   重打包 JRE 里没有 `cacerts`（`trustAnchors parameter must be non-empty`），仍按单变量原则押后。
3. **日志文件建不出来**：`Cannot access RandomFile java.io.FileNotFoundException: logs/latest.log`
   → log4j 的 `RollingRandomAccessFileAppender` 整条挂掉。`-Duser.dir` 已经按 `--gameDir` 下发，
   但 `logs/` 这一级目录没人建，所以那条修复只完成了一半。

> 边界照旧说清楚：**窗口开出来了不等于画面出来了**。这一轮 `t13-after.png` 里是启动器自己的
> 界面（进程 12:25:53 就死了，前台回到 `MainActivity`），一帧都没有上屏。test14 要看的有两件：
> `Error while loading the narrator` 有没有出现，以及过了这一点之后主循环能不能撑到第一次 present。

## test14 真机：flite 桩命中，narrator 回到 Java 兜底，墙挪到资源重载

包身份：`Aurora-Launcher-0.7.5.8-test14-arm64-release.apk` 共 19,950,513 B，
SHA-256 `bad81e22ec347d02add84804722bfefe1ecd7a74409e8e07ec99c6b8d361967a`。这一轮的装机回读走的是
`pm path` + 设备上 `sha256sum`：`/data/app/~~b-M3f1cOsDzpbEf-BlrMDA==/…/base.apk` 算出来是同一个值，
逐字节相同。闸门 18 项全绿，新增的两条是
`flite 桩：libflite.so 六符号缺=[无]，kal16 的 register_cmu_us_kal16 1（应 1）` 和两条 symhash
（包内 3,808 B / 源 6,112 B、包内 3,424 B / 源 5,544 B —— 差的是 `strip` 掉的段，导出符号集一致）。
坐标仍是这一轮重量的：侧栏「游戏实例」文字带 y 790–810 → (330,801)，点完右栏 21,510 个采样块变了；
滚动后「进程内启动」图标 x 883–911 + 五个字 x 946–1119、y 943–980 → 中心 (1000,961)。

### 桩按设计命中，narrator 变成一条 Java 异常

先确认文件真的落到位并且被映射了（SELinux 的 execute 授权就是 dlopen 成功的前置）：

```
type=1400 audit(0.0:62912766): avc:  granted  { execute } for  path="…/natives/26.4.1/libflite.so"
type=1400 audit(0.0:62912767): avc:  granted  { execute } for  path="…/natives/26.4.1/libflite_cmu_us_kal16.so"
[aurora-boot] … 已放好 …/libflite.so 已放好 …/libflite_cmu_us_kal16.so … 原生层装入 21 颗
```

然后是这一轮的靶心。`jna.library.path` 生效后，JNA 不再退到 `ldconfig -p` 那条兜底搜索，
而是逐颗按绝对路径命中（test13 只有 `Looking for library 'flite'` 一行，后面就没了）：

```
INFO: Looking for library 'flite'
INFO: Trying /data/user/0/…/natives/26.4.1/libflite.so
INFO: Found library 'flite' at /data/user/0/…/natives/26.4.1/libflite.so
INFO: Looking for library 'flite_cmu_us_kal16'
INFO: Found library 'flite_cmu_us_kal16' at /data/user/0/…/natives/26.4.1/libflite_cmu_us_kal16.so
[12:52:03] [Render thread/ERROR]: Error while loading the narrator
com.mojang.text2speech.Narrator$InitializeException: flite_cmu_us_kal16 failed to register
	at com.mojang.text2speech.NarratorLinux.<init>(NarratorLinux.java:29)
	at com.mojang.text2speech.Narrator.getNarrator(Narrator.java:41)
	at net.minecraft.client.GameNarrator.<init>(GameNarrator.java:20)
	at net.minecraft.client.Minecraft.<init>(Minecraft.java:743)
```

`register_cmu_us_kal16` 返回 NULL → MC 自己抛 `InitializeException` → `getNarrator()` 的
`catch(Throwable)` 接住 → 换 `NarratorDummy`。栈停在 `Minecraft.java:743` 而进程继续往下走，
说明崩溃点确实从原生挪回了 Java：同一轮里 `Backend library: LWJGL version 3.4.3+4`、
`Using graphics backend Vulkan … Adreno (TM) 840`、`Created window using SDL video driver: android`
全部复现，而且比 test13 多走了一步。顺带一条旁证：
`[Render thread/WARN]: Detected unexpected shutdown during last game startup: resetting fullscreen mode`
——MC 自己读到了上一轮非正常退出的状态文件。

### 新的停点是 `Reloading ResourceManager` 之后，仍然是 signal 11

19,903 行 logcat 里 narrator 之后只剩这些：

```
[12:52:03] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla
[12:52:03] [Render thread/WARN]: Failed to parse vanilla pack metadata
java.nio.file.NoSuchFileException: /data/user/0/…/game/assets/objects/14/144191232b81d0fb1c4f9a7206f7e3fc0d4a2b94
	at net.minecraft.server.packs.linkfs.LinkFSProvider.newByteChannel(LinkFSProvider.java:71)
	at net.minecraft.client.Minecraft.<init>(Minecraft.java:759)
E/libsigchain( 6892): reverting to SIG_DFL handler for signal 11, ucontext 0x79633bde20   （共 6 条）
E/libsigchain( 6892):   #02 pc 00000874  [vdso] (+0)
E/libsigchain( 6892):   #03 pc 00286f2c   (+0)
I/ActivityManager( 4782): Process com.aurora.launcher (pid 6892) has died: fg  TOP
I/Zygote  ( 3332): Process 6892 exited due to signal 11 (Segmentation fault)
```

那条 `NoSuchFileException` 是 WARN、MC 自己 catch 住了（栈打在日志里而不是抛出去），
所以它不是死因；但它说明 `assets/objects` 是空的——启动器只预取了资源**索引**
（`[aurora-boot] 资源：资源索引 36 已在本地`），对象一个没下。这条押在后面单独验。

### 这一轮真正学到的东西是「看不见死在哪」

`libsigchain` 那两条栈只给到 `#03 pc 00286f2c (+0)`：帧落在它认不出名字的映射里，连库名都没有。
其余通道这一轮全部实测是空的——`logcat -b crash` 零行、`dumpsys dropbox` 里没有本包的条目、
`run-as com.aurora.launcher` 回 `package not debuggable`、`ls /data/user/0/com.aurora.launcher/`
回 `Permission denied`。也就是说 HotSpot 那份 `hs_err_pid*.log`（如果写了）落在进程 CWD `/`，
既写不成也读不到。test14 之前几轮的 signal 11 其实都是这么糊过去的。

所以 test15 只做一件事：**把崩溃点变成看得见的东西**。
`-XX:ErrorFile=<game>/tmp/hs_err_pid%p.log` 把报告钉到实例自己的目录（`plan.tmp_dir` 已经
`create_dir_all` 过），起 JVM 之前再跑一次 `dump_crash_reports`，把上一轮那份的头 160 行连同
`Native frames` 段以 `[aurora-boot] hs_err|` 前缀转进 logcat，读完删掉。进程是 signal 11 死的，
自己来不及读，所以一轮里点两次「进程内启动」：第一次崩出报告，第二次的日志里就带着它的原生栈。

> 边界照旧：**还是零帧上屏**。test14 的 `t14-after.png` 是启动器界面，前台回到 `MainActivity`，
> 没有 present、没有 `Sound engine started`、没有加载画面。「这条路能用」这句话仍然没说出口。

## test15 真机：崩溃报告落不下来，HotSpot 的 handler 根本没装

test15 只做诊断，不改任何行为，包是 `Aurora-Launcher-0.7.5.8-test15-arm64-release.apk`
（`597886fb4c570274a20e71e8de8e934439faa1baff789bc601f20526d245cef0`，19,950,513 B，装机前后
`gate-0758.sh` 与 `check-native-deps.sh` 全绿；先在包内的 `libaurora_launcher_lib.so` 里
`grep` 到 `hs_err_pid`、`ErrorFile=`、`崩溃报告：` 三串，再读机上 `pm path` 那颗的 sha256 对齐）。
一轮里点两次「进程内启动」，因为进程是 signal 11 死的、自己来不及读自己。

### 两轮都崩在同一处，但那份报告一个都没落下来

```
I/RustStdoutStderr( 9371): [aurora-boot] 崩溃报告：/data/user/0/com.aurora.launcher/instances/
      ------1798691796/game/tmp 下没有 hs_err_pid*.log（上一轮没崩，或 HotSpot 的处理器没跑）
...
I/RustStdoutStderr(12639): [13:09:24] [Render thread/ERROR]: Error while loading the narrator
I/RustStdoutStderr(12639): [13:09:24] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla
E/libsigchain(12639): reverting to SIG_DFL handler for signal 11, ucontext 0x79523c1e20
I/ActivityManager( 4782): Process com.aurora.launcher (pid 12639) has died: fg  TOP
I/Zygote  ( 3332): Process 12639 exited due to signal 11 (Segmentation fault)
```

第二次点（pid 12639）的转储行同样说「没有」——也就是说**这一轮崩出来的那两份报告也没写出来**。
不是目录不让写：`plan.tmp_dir` 是 `create_dir_all` 建过的，同一个目录里 JNA 与 libffi 的东西都落得下去；
也不是 stderr 转发断了，同一个 pid 里 HotSpot 自己的警告是到了 logcat 的：

```
I/RustStdoutStderr( 9371): WARNING: A restricted method in java.lang.System has been called
I/RustStdoutStderr( 9371): WARNING: sun.misc.Unsafe::objectFieldOffset has been called by
      org.lwjgl.system.MemoryBackendUnsafeLegacy (…/lwjgl-3.4.3-mojang.jar)
```

结论只能落在中间那一档：**这套「在 Rust 线程里 `JNI_CreateJavaVM`」的配置下，HotSpot 的
fatal-error handler 没装上**。最像的原因是 `set_signal_handlers()` 的 `is_first_thread_in_process()`
闸门——安卓 app 进程的第一个线程是 Zygote fork 出来的 UI 线程（tid == pid），而我们建 VM 的线程不是它。
把 VM 建到 UI 线程上（`run_on_main_thread` + 等结果）能验这个假设，但那是改行为、还会撞 ANR 边界，
这一轮不动它。

### 重读 libsigchain：`#03` 就是出错地址，而且它每轮都在变

崩溃那段的帧要这样读：`LogStack` ← `SignalChain::Handler` ← `[vdso]`（信号返回桩）← **出错地址本身**。
所以 `#03` 那一帧才是现场，而三轮的 `#03` 是三个不同的数：

```
test14 pid 6892   #03 pc 00286f2c   (+0)      ← 名字为空
test15 pid 9371   #03 pc 001cc2a0   (+0)
test15 pid 12639  #03 pc 00201ba8   (+0)
```

`(+0)` 加空名字是「这个地址不在链接器认识的 ELF 里」，而映射内偏移每轮都不同，说明它不是某颗 `.so`
里的固定站点，而是**匿名可执行内存**里的地址——首选嫌疑是 HotSpot 自己的 code cache（adapter /
stub / JIT），次选是 libffi 的 closure trampoline（JNA 与 LWJGL 回调都要它，而 bionic 是 W^X）。
顺带修正一处上一轮的误读：日志里另一段 `E/libsigchain(<别的 pid>): Setting SIGSEGV to SIG_DFL`
**不是崩溃**，那是 `ProcessImpl.forkAndExec` 生出的子进程在 exec 前按规矩把信号处置复位，
libsigchain 对被调用的 `sigaction` 打的警告栈；真崩溃的标志是带 `ucontext` 的
`reverting to SIG_DFL handler for signal 11`。

### 下一轮换成自己的眼睛

Java 侧的通道全部实测无效之后，唯一还能自己掌控的是在**原生侧**接住这一发信号。test16 =
`src/android_crash_witness.rs`：`sigaltstack` + `sigaction(SIGSEGV|SIGBUS, SA_SIGINFO|SA_ONSTACK)`，
处理函数里只用 `open`/`read`/`close` ＋手写 hex ＋ `__android_log_write`（不分配、不加锁、不用
`dladdr`——它要拿 loader 锁，崩在 `dlopen` 里就会死锁），从现读的 `/proc/self/maps` 把出错地址翻译成
「哪颗 `.so` / 还是匿名映射 ＋ 段内偏移 ＋ 文件偏移」，再报 `si_addr`、`pc/lr/sp/fp`、x29 帧链和栈上
落在可执行映射里的字。装完之后把 `old=` 一起打出来，顺带就能看见 JVM 建好之后 signal 11 的原处置
到底是什么。三条约束（不改行为、只用信号安全调用、封顶 8 次）写在模块头注释里。

> 边界照旧：**还是零帧上屏**。test15 的两张收尾截图仍然是启动器界面，前台回到 `MainActivity`，
> 没有 present、没有 `Sound engine started`。「这条路能用」这句话仍然没说出口。

## test16 真机：目击者把现场打全了——死在匿名可执行页里，而 HotSpot 的 handler 认不下它

包：`Aurora-Launcher-0.7.5.8-test16-arm64-release.apk`，19,966,897 B，
sha256 `bd852f40821c7bc0b44df03bbb6eee6f3dd2c3b3efc02eb0d40cde88d6c990fa`，装在 25102RKBEC。
装的是第二次构建的产物——判据是 `src/android_crash_witness.rs` 里那句 `首线程=` 只在第二次构建里存在，
装机后 `grep -aoF 首线程` 在包里的 `.so` 上命中（第一次构建的 target 产物没有这个串）。

整条链先走完再看崩溃：`资源索引 36 已在本地` → `JNA 原生层已在本地` → `十颗致命库可加载` →
`已排队：classpath 68 条（缺 0 个库）… mainClass net.minecraft.client.main.Main` →
`SDL_main：SDLThread 已接管，开始进程内启动`，下一行就是崩溃现场。

### 现场原文（logcat 一条不落）

```
E/aurora-crash(14353): [aurora-crash] 第 1/8 次 signal 11 (SIGSEGV) tid=22145 comm=SDLThread si_addr=0xc
E/aurora-crash(14353): [aurora-crash] 寄存器 pc=0x786bfbb628 lr=0x786bfbb88c sp=0x78c483d5c0 fp=0x7ac7f0358 pstate=0x60001000
E/aurora-crash(14353): [aurora-crash] maps 载入 4096 条映射
E/aurora-crash(14353): [aurora-crash] #0 0x786bfbb628 -> <无名映射> +0x0x1d628（文件偏移 0x0x1d628）
E/aurora-crash(14353): [aurora-crash] lr 0x786bfbb88c -> <无名映射> +0x0x1d88c（文件偏移 0x0x1d88c）
E/aurora-crash(14353): [aurora-crash] si_addr 0xc -> 未映射
E/aurora-crash(14353): [aurora-crash] 帧指针链（没留帧指针就停在 #0）
E/aurora-crash(14353): [aurora-crash] 寄存器里的代码地址（x<n>=<段内偏移>@<库>）： x17=0x33aec@/apex/com.android.runtime/lib64/bionic/libc.so
E/aurora-crash(14353): [aurora-crash] sp+0x0x118 -> 0x786ba10a84 -> <无名映射> +0x0x4a84（文件偏移 0x0x4a84）
E/aurora-crash(14353): [aurora-crash] sp+0x0x2b8 -> 0x786ba10818 -> <无名映射> +0x0x4818（文件偏移 0x0x4818）
E/aurora-crash(14353): [aurora-crash] sp+0x0xb68 -> 0x787caef810 -> …/jre25-aarch64/java/lib/server/libjvm.so +0x0xb70810
E/aurora-crash(14353): [aurora-crash] sp+0x0xc18 -> 0x787caeeddc -> …libjvm.so +0x0xb6fddc
E/aurora-crash(14353): [aurora-crash] sp+0x0xd08 -> 0x787d2872c4 -> …libjvm.so +0x0x13082c4
E/aurora-crash(14353): [aurora-crash] 已把 signal 11 恢复成默认动作，进程按原样被同一发信号终止
```

### 读得出来的三件事

1. **处理函数装上了、也被真调到了。** 装的时候 `sig 11 rc=0 old=0x787d1d90f8(已有 handler)`、
   `sig 7 rc=0 old=0x787d1d90f8(已有 handler)`——两个信号的原处置是同一个地址。而崩溃块里
   libsigchain 的第一块 `LogStack` 是 `LogStack ← sigaction ← base.apk+0x590be4 ←
   art::SignalChain::Handler+1160 ← [vdso] ← 0x1db64`：`sigaction` 那一帧就是我们 `chain()` 里
   恢复默认动作的那一次调用，它被 libsigchain 的 `Handler` 夹在中间，说明我们注册进去的处理函数
   确实是经 ART 的链被调起来的，`SA_ONSTACK` 也生效了（栈是备用栈，`sp` 落在 0x78c483d5c0 那段）。
2. **HotSpot 的 handler 装了、进了、并且返回了。** test15 只能靠「目录里没有 hs_err」反推
   「handler 没装」；这一轮 `old` 是个真地址（不是 `SIG_DFL`），而 `chain()` 是**先调用老 handler、
   再**打印最后那行「已把 signal 11 恢复成默认动作」——那行打出来了，就是老 handler 走完 `ret`
   回来的直接证据。它看了这发信号却没接管，于是问题不在「JVM 没装处理器」，而在
   「**出错地址不在 HotSpot 认得的代码里**」：它的隐式空检查只对落在 nmethod / blob 区间内的
   pc 生效，出了区间就原样放行。
3. **出错点在匿名可执行页里，不在任何一颗 `.so` 上。** `pc`、`lr` 同一条匿名映射，段内偏移
   `0x1d628` / `0x1d88c`，libsigchain 自己那帧是 `0x1db64`——三条相距一千多字节的地址落在同一片
   无名可执行页里，这是一段被现编出来（或从别处跳进去）的代码，不是链接期就在那里的库代码。
   `si_addr=0xc` 是「空基址 + 字段偏移 12」，即一条 `ldr x?, [x?, #12]` 取了空对象；
   `#0` 之后帧链一步都走不动（release 没留帧指针），但栈上反复出现同一批偏移
   `0x4818`/`0x4a84`/`0x76c0`/`0x8900`，中间夹着真 `libjvm.so` 的返回地址——这是「同一个小函数被
   套了很多层」的形状，和 test13 那次 JNA 兜底搜索把宿主撞死是同一片嫌疑区（HotSpot 代码缓存 vs
   libffi 闭包池，两者都是匿名可执行页，这一轮的证据还分不开）。
   另外 `首线程=否`（`pid=14353 tid=22116`）也在现场里，test15 那个 `is_first_thread_in_process()`
   假设的现场值就此对上：JVM 不是建在进程的第一个线程上。

### 一处方法上的坑：libsigchain 报的不是 APK 文件偏移

第一版判读把 `#02 pc 00590be4 /data/app/…/base.apk (+0)` 当成 APK 里的文件偏移，顺着它算到
`libSDL3.so` 的 vaddr `0x17cbe4`，`llvm-objdump` 反汇编出来是 `SDL_SetSurfaceColorMod` 中段——
一段普普通通的取色函数，绝不可能去调 `sigaction`。结论是：**从 APK 里映射出来的库，libsigchain 打的
那一列是段内偏移（≈ELF vaddr），不是 APK 文件偏移**，拿它去 `unzip -o` 出来的 `lib/arm64-v8a/*.so`
里按文件位置查会查到别人家代码。我们自己的 `libaurora_launcher_lib.so` 装机前被 `llvm-strip` 剥掉了
符号表，所以 `addr2line` 对它只会回 `??`——这也是这两帧「看不出是谁」的真正原因，不是它们来自 SDL3。

### 4096 正好等于上限，也就是表被写满了

`maps 载入 4096 条映射` 这一行的数字恰好是 test16 的 `MAX_MAPS`。一个装着 JVM + WebView + SDL 的
进程映射数远超于此，**被截掉的是最高址那批映射**——而匿名可执行页正落在最高址段。所以「未映射」
和「无名映射」这两类结论在这一轮都不能全信，尤其 `si_addr 0xc -> 未映射` 只是「0xc 本来就不该被映射」，
而 pc/lr 的邻居信息一条都没有。

### 崩溃之后按钮就点不动了（这是可复现性问题，不是游戏问题）

run 1 之后连点五轮「进程内启动」，logcat 里 `aurora-boot` 一行都不再出现，而触摸确实投给了窗口
（`MIUIInput ... ViewRootImpl windowName 'com.aurora.launcher/com.aurora.launcher.MainActivity',
{ action=ACTION_DOWN … PointF(930.0, 882.0) }`，随后 `ACTION_UP`、`moveCount:0`）。
两张相隔 4 秒的截图做差，变化区只有 `(2118,54)-(2166,72)`——状态栏的时钟，页面内容一个像素都没动。
也就是 **WebView 停在旧帧上，JS 不再响应点击**（这台 ROM 上崩溃后的老问题），拿它当触发口不可复现。
坐标本身是对的：慢速拖动消掉惯性之后按网格量出来的按钮行仍在 (930, 882)。

### 这一轮能说什么、不能说什么

能说：崩溃点第一次有了可核对的原生现场；HotSpot 的 handler「装了且放弃接管」是硬结论；
「死在匿名可执行页 + 空基址取字段」把嫌疑从「某颗 .so 里的固定位置」挪到了「运行时生成的代码」。
不能说：具体是哪一家生成的这段代码（代码缓存还是闭包池）、Java 侧到底走到 MC 的哪一步
（release 包里 MC 自己的 stdout 一行都没进 logcat），以及——**还是零帧上屏**。「这条路能用」
这句话仍然没说出口。

test17 = 目击者 v2，只加观察不加改动：`MAX_MAPS` 提到 12288 并报有没有截断、`pc` 命中的映射打印
`start-end perms off size`、多打 x0..x30 与 `pc` 前后 16 条指令原字（离线用 capstone 反汇编裸字）、
装的时候就把 `old` 那个地址翻译成「哪颗库 + 段内偏移」、`chain()` 里把「交回原 handler」和
「已返回」分成两条 log。另外把触发口从「人点按钮」换成开机读 `debug.aurora.inproc`（属性读不到就退而
读 app 自己外部目录里的 `aurora-auto-launch.txt`），走的仍是同一条 `launch_instance_inner`——
上一节那个卡死的 WebView 已经不能当可复现输入了。

## test17 真机：一轮一条命令，现场反汇编把这段代码的语义读出来了

包：`Aurora-Launcher-0.7.5.8-test17-arm64-release.apk`，19,966,897 B，
`sha256 18fba552d38d94940a822fbbb83ff6f7caf36503524a445daa4f0e5f23e2f92c`；三道装机闸门在
`check17.log` 里都是 exit=0，装机后按 `pm path` 读回来的 `base.apk` 哈希与本地一致（路径是
`/data/app/~~3etvaapRM4dbnnfDcAiaDQ==/com.aurora.launcher-RA1PNdV5YhPqb8SVQmJKCw==/base.apk`，
每次重装都会换随机段，只能现读）。这一轮只做两件事：目击者升到 v2、触发口从手指换成属性。

### 无头触发口：一轮真的只剩一条命令

```
$ bash t17-round.sh 1 45
12-31 22:18:40.938 I/RustStdoutStderr( 1166): [aurora-boot] 自动触发标记：属性 debug.aurora.inproc=1 文件=<空/读不到> 取用=1
12-31 22:18:40.975 I/RustStdoutStderr( 1166): [aurora-boot] 自动触发已排上：实例 ------1798691796（与点「进程内启动」同一条链）
```

`am force-stop` + `am start` 就是一次完整冷启，`setprop` 决定要不要自动跑，跑哪个实例。
上一节那个崩溃之后冻在旧帧的 WebView 从此不是可复现性的瓶颈。两条口里只有属性可用：
外部标记文件 `/storage/emulated/0/Android/data/com.aurora.launcher/files/aurora-auto-launch.txt`
shell 写得进去、app 读不出来（`shell:ext_data_rw 660`），所以 `文件=<空/读不到>` 是实测结论，
不是没实现。

### 现场原文（v2 打出来的关键行）

```
12-31 22:18:45.084 I/RustStdoutStderr( 1166): [aurora-boot] 崩溃目击者：pid=1166 tid=2400 首线程=否 sigaltstack rc=0 size=65536 | sig 11 rc=0 old=0x7878c9f0f8(已有 handler@/data/data/com.aurora.launcher/android-runtime/jre25-aarch64/java/lib/server/libjvm.so+0x125a0f8 r-xp) | sig 7 rc=0 old=0x7878c9f0f8(已有 handler@…libjvm.so+0x125a0f8 r-xp)
12-31 22:18:45.417 E/aurora-crash( 1166): [aurora-crash] 第 1/8 次 signal 11 (SIGSEGV) tid=2496 comm=SDLThread si_addr=0xc
12-31 22:18:45.417 E/aurora-crash( 1166): [aurora-crash] 寄存器 pc=0x7867a82fec lr=0x7867a83258 sp=0x78919f25c0 fp=0x7ac7e9538 pstate=0x60001000
12-31 22:18:45.417 E/aurora-crash( 1166): [aurora-crash] x8..x15: 0x3 0x78919f25c0 0x0 0x0 0x785114a958 0xef34d222 0x7ac7e9568 0x0
12-31 22:18:45.417 E/aurora-crash( 1166): [aurora-crash] x16..x23: 0x7ac7e9538 0x2f0dd780 0x63 0x78919f2550 0x78919f25c0 0x787907d9b8 0x785114a93f 0xc
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] maps 载入 5424 条映射
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] #0 0x7867a82fec -> <无名映射> +0x0x1efec[0x7867a64000-0x7867cd4000 rwxp 2496Ki]
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] si_addr 0xc -> 未映射
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] 指令 @0x7867a82fcc = 0xaa1d03f0 0xb940260a 0xb9401e0b 0x4a40400d 0x6b0a017f 0x5400148c 0xb940160a 0xd37df14f 0xb9400dec 0x340024ec 0x5100058b 0xa0d016b 0x8b2bc9e2 0x34001e8c 0xb940104a 0xd37df14c
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] pc 所在映射的邻居（`*` 是命中那条；size 按 KiB）
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x786020a000-0x78674d2000 ---p off=0x0x0 117536Ki <无名映射>
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x78674d2000-0x7867742000 rwxp off=0x0x0 2496Ki <无名映射>
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x7867742000-0x7867a64000 ---p off=0x0x0 3208Ki <无名映射>
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]  *0x7867a64000-0x7867cd4000 rwxp off=0x0x0 2496Ki <无名映射>
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x7867cd4000-0x786ef9c000 ---p off=0x0x0 117536Ki <无名映射>
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x786ef9c000-0x7877a45000 r--s off=0x0x0 141988Ki /data/data/com.aurora.launcher/android-runtime/jre25-aarch64/java/lib/modules
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash]   0x7877a45000-0x7878f1c000 r-xp off=0x0x0 21340Ki /data/data/com.aurora.launcher/android-runtime/jre25-aarch64/java/lib/server/libjvm.so
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] sp+0x0x118 -> 0x78674d6a84 -> <无名映射> +0x0x4a84[0x78674d2000-0x7867742000 rwxp 2496Ki]
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] sp+0x0x2b8 -> 0x78674d6818 -> <无名映射> +0x0x4818[0x78674d2000-0x7867742000 rwxp 2496Ki]
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] sp+0x0xc18 -> 0x78785b4ddc -> …/libjvm.so +0x0xb6fddc（文件偏移 0x0xb6fddc）
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] sp+0x0xd08 -> 0x7878d4d2c4 -> …/libjvm.so +0x0x13082c4（文件偏移 0x0x13082c4）
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] 交回原 handler 0x0x7878c9f0f8，下面这条「已返回」没出现就是它自己吞下或死在里面
12-31 22:18:45.420 E/aurora-crash( 1166): [aurora-crash] 原 handler 0x0x7878c9f0f8 已返回，没有接管这发信号
12-31 22:18:45.425 E/aurora-crash( 1166): [aurora-crash] 已把 signal 11 恢复成默认动作，进程按原样被同一发信号终止
12-31 22:18:45.467 I/Zygote  ( 3332): Process 1166 exited cleanly (139)
```

`maps 载入 5424 条映射` 说明上一轮 4096 那条上限确实是截断（真机映射比预想的多），
提到 12288 之后既没打截断提示，也把命中映射的权限和邻居形状补齐了。

### 把这 16 条字还原成指令

`C:\aurora-android\decode-window.sh <首字地址> <pc> <字……>`（NDK 那颗 `llvm-objdump` 不认
`-b binary`、又没有 `llvm-mc`，所以离线用 capstone 反汇编裸字）：

```
0x7867a82fcc  mov x16, x29
0x7867a82fd0  ldr w10, [x16, #0x24]
0x7867a82fd4  ldr w11, [x16, #0x1c]
0x7867a82fd8  eor w13, w0, w0, lsr #16
0x7867a82fdc  cmp w11, w10
0x7867a82fe0  b.gt #0x7867a83270
0x7867a82fe4  ldr w10, [x16, #0x14]
0x7867a82fe8  lsl x15, x10, #3
0x7867a82fec  ldr w12, [x15, #0xc]  <<< pc
0x7867a82ff0  cbz w12, #0x7867a8348c
0x7867a82ff4  sub w11, w12, #1
0x7867a82ff8  and w11, w11, w13
0x7867a82ffc  add x2, x15, w11, sxtw #2
0x7867a83000  cbz w12, #0x7867a833d0
0x7867a83004  ldr w10, [x2, #0x10]
0x7867a83008  lsl x12, x10, #3
```

### 读得出来的四件事

1. **`si_addr=0xc` 被指令本身解释了**：`ldr w10, [x16, #0x14]` 读出 0 → `lsl x15, x10, #3`
   还是 0 → `ldr w12, [x15, #0xc]` 落在未映射的 `0xc`。这不是越界也不是野指针，是
   **一个空引用按非空被取了一次字段**。寄存器里 x10=0、x15=0、x23=0xc 完全对得上。
2. **这段代码按 HotSpot 压缩 oop 的语义在走对象**：`heapbase = 0` 时 HotSpot 解压缩指针就是
   `oop = (julong)compressed << 3`，紧跟着 `sub #1 / and / add …, sxtw #2` 是
   `idx = hash & (table.length-1)` 再按 4 字节（压缩槽）取表项，是 JIT 出来的哈希表探查形状。
   而 `fp(x29) = 0x7ac7e9538` **不在这条线程的栈区**（sp=`0x78919f25c0`，差着 3 个数量级），
   却小于 32 GiB、`>>3` 得 `0xf58fd2a7` 是个合法压缩指针——它更像一个堆对象而不是帧指针。
3. **命中映射的形状对得上 HotSpot 的分段代码缓存**：两条 `rwxp 2496Ki` 被 `---p 117536Ki`
   包着，尾巴上 3208 Ki 没提交。`2496 = 39 × 64`（`CodeCacheExpansionSize = 65536`）；
   `117536 + 2496 = 120032 Ki ≈ NonProfiledCodeHeapSize = ProfiledCodeHeapSize = 122945536 B =
   120064 Ki`；三段相加 `5760 + 120064 + 120064 = 245888 Ki = ReservedCodeCacheSize =
   251789312 B`（数字取自本机 Liberica JDK 27 的 `-XX:+PrintFlagsFinal`，和机上那颗 JRE 25
   不同版本，所以这是**形状与量级的比对**，不是逐位相同）。
4. **HotSpot 的 handler 装了、进了、并且原样返回**：`old=0x7878c9f0f8` 被翻译成了
   `libjvm.so+0x125a0f8 r-xp`（signal 11 和 7 是同一个地址），`交回原 handler` 与
   `已返回，没有接管这发信号` 两条都在。test15 那句「根本没装」到此正式作废。

于是矛盾收窄成一句话：**pc 落在代码缓存形状的页里，HotSpot 却查不到它**。能分开这件事的只有两种
解释——要么 blob 表里查不到这一段（还没登记、或已经被 sweeper 刷掉），要么这段可执行页压根不是
HotSpot 的。

### 阶段：两轮同一点，而且比想象的早

test16 `21:40:19.884 SDL_main：SDLThread 已接管` → `21:40:20.147` 崩，263 ms；
test17 `22:18:45.110` → `22:18:45.417`，307 ms。两轮 `[LWJGL]`、`Setting user`、
`Created window` 一条都没有，caller 偏移却完全相同（`+0x158 / +0x4818 / +0x4a84 / +0x76c0`，
都在**另一条** `rwxp 2496Ki` 里）：同一个生成点，发生在 MC 打印任何东西之前，而且栈里还留着
`libjvm.so+0xb6fddc`、`+0x13082c4` 两条原生返回地址。

上一节写的「release 包里 MC 自己的 stdout 一行都没进 logcat」要纠正：**通道是通的**——同一台机
的 `t9all.log` 里 `[LWJGL] Version: 3.4.3+4`、`[LWJGL] Loading library: libvulkan.so.1`
成串出现，最后 `Zygote: Process 27731 exited cleanly (253)`。这一轮没有 Java 输出，只说明它
**还没走到打印那一步**，不能当成「看不见 Java 侧」的证据。

### 这一轮能说什么、不能说什么

能说：崩溃点的语义（空 oop 按非空取字段 + 压缩指针 `<<3` 解码 + 4 字节槽的哈希表探查）、
命中映射的权限与形状、HotSpot handler 的位置与行为、以及「同一次崩溃在两轮里可复现且可单命令触发」。
不能说：这段生成代码具体是 nmethod 还是 stub（没有符号，`find_blob` 的结论只能靠 `-Xint` 反推）、
`x29` 是 oop 还是被污染后的帧指针（现场里 x6 与 x28 都是 `0xb400007996ee2170`，那是 bionic Scudo
打了 MTE 标签的原生指针，不像 HotSpot 的 method/oop 寄存器组）、以及**还是零帧上屏**——
「这条路能用」这句话仍然没说出口。

还有一处自己的账：`libc::raise(sig)` 之后那条「补发之后进程还活着（libsigchain 接管了这一发）」
是 rustc 读完源码之后才写进 `android_crash_witness.rs` 的，装的这个包里没有；同一件事由
`Zygote: Process 1166 exited cleanly (139)` 顶上了，不影响结论，下次构建会带上。

test18 的单变量是 **`-Xint`**：`src-tauri/src/android_boot.rs` 里加了 `debug.aurora.jvmopts`
属性口，建 VM 之前把参数逐个塞进 `JavaVMOption`。第一轮跑
`bash t18-round.sh '-Xint -XX:+PrintCommandLineFlags'`——必须带 `PrintCommandLineFlags`，
因为 `ensure_jvm` 传的是 `ignore_unrecognized = 1`，认不下的参数是**静默丢弃**的，
光看崩没崩区分不出「没注上」和「注上了但没用」。判据：崩溃消失 = 问题在生成代码这一侧；
崩溃照旧 = 不是 JIT，转去查「SDLThread 算不算 HotSpot 认的 JavaThread」这条线。

## test18 真机：解释模式一轮把崩溃整发消掉，墙挪到资源对象

装的是新构建的 `Aurora-Launcher-0.7.5.8-test18-arm64-release.apk`（19,966,897 B，
sha256 `e18d0c9c9a980f9e…`；`pm path` 每次装出来的路径都是随机的，认包只认哈希）。跟 test17
那颗（`18fba552…`）只差两处：`android_boot.rs` 里新增的 `debug.aurora.jvmopts` 属性口——建 VM 之前
把值按空白切开逐个塞进 `JavaVMOption`，于是 `-Xint` 这类参数不用再重新出包就能试；
以及上一节欠的那句「`raise` 之后进程还活着」的申报行。

### 第一轮是空跑，脚本的回执把它抓住了

`t18-round.sh '-Xint -XX:+PrintCommandLineFlags'` 第一轮跑出来 41,300 行日志、50 行
`aurora-crash`——看着像「`-Xint` 没用」，其实**什么都没注入**。原因是 adb 会把参数拼成一条
命令交给远端 `sh`，本地引号在传递过程中就没了，设备侧 `setprop` 收到 4 个参数直接吐
`usage: setprop NAME VALUE`。修法是把引号打在设备侧（`adb shell "setprop k '$OPTS'"`），
并且回读 `getprop` 打印出来。脚本里那行「属性回读」就是这一轮的判活口——没有它，
一次什么都没改的轮次会被当成结论记下来。

### 判据：崩溃没了

第二轮（属性回读确认 `jvmopts=-Xint -XX:+PrintCommandLineFlags`）25,224 行日志，
`aurora-crash` **0 行**——test15/16/17 三轮都能稳定复现的那发 SIGSEGV，只换了 `-Xint`
就整发不见。游戏侧的回执把参数确实生效这件事钉死了，不需要 `PrintCommandLineFlags` 自己说话：

```
Java VM Version: OpenJDK 64-Bit Server VM (interpreted mode), Termux
JVM Flags: 6 total; -Xmx1536m -Xss1m -XX:ActiveProcessorCount=8 -XX:ErrorFile=…/game/tmp/hs_err_pid%p.log -Xint -XX:+PrintCommandLineFlags
```

`interpreted mode` + 命令行里那条 `-Xint` 同时出现，等于「注上了、hotspot 认了、真的在解释执行」。
上一节留的岔路到此分完：**问题在生成代码这一侧**，不是「SDLThread 算不算 HotSpot 认的 JavaThread」——
解释执行一样要走那条线程、一样要有线程态登记，若根因在那儿，`-Xint` 救不回来。

### 走到哪一步：窗口和 Vulkan 都拿到了

```
[14:35:10] [Render thread/INFO]: Setting user: Player
[14:35:11] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
[14:35:11] [Render thread/INFO]: Using graphics backend Vulkan, using drivers: 1.4.295 Qualcomm Technologies Inc. Adreno Vulkan Driver
[14:35:11] [Render thread/INFO]: Using graphics device: Adreno (TM) 840 (QUALCOMM)
[14:35:11] [Render thread/INFO]: Created window using SDL video driver: android
[14:35:12] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla
```

这是这条线到目前为止最远的一次：SDL 的 android 视频驱动开出窗口，LWJGL 认到
`/system/lib64/libvulkan.so`，Vulkan 1.4.295 选到 Adreno 840，然后进第一次资源重载。
同一份日志里第二次尝试（pid 6720）走的是一模一样的路径，可复现。

### 死法换成了一句话：资源对象没下

```
[Render thread/ERROR]: Couldn't set icon
java.nio.file.NoSuchFileException: /data/user/0/com.aurora.launcher/instances/------1798691796/game/assets/objects/80/8030dd9dc315c0381d52c…
	at net.minecraft.server.packs.linkfs.LinkFSProvider.newByteChannel(LinkFSProvider.java:71)
	at com.mojang.blaze3d.platform.Window.createIconSurface(Window.java:286)

[Render thread/ERROR]: Unreported exception thrown!
java.util.concurrent.CompletionException: java.io.UncheckedIOException: java.nio.file.NoSuchFileException: …/game/assets/objects/47/479543f53a23f5efc73f0e5791fc21611a90095b
	at net.minecraft.client.renderer.texture.TextureManager$Entry.lambda$scheduleLoad$0(TextureManager.java:164)
Caused by: java.nio.file.NoSuchFileException: …/assets/objects/47/479543f53a23f5efc73f0e5791fc21611a90095b
	at net.minecraft.client.renderer.texture.CubemapTextureProvider.prepareState(CubemapTextureProvider.java:25)
```

图标那颗是非致命的（`Couldn't set icon` 之后继续跑），cubemap 那颗直接把 reload 打断。
根因是启动器自己的账没记全：MC 26.x 用 `LinkFSProvider` 把 `<assets>/objects/xx/<sha1>`
挂成虚拟文件树，**这个挂载只读，游戏一颗都不会自己下**。而 `prefetch_asset_index` 只取了索引，
注释里写的「剩下的资源对象这一版仍交给游戏自己」在安卓上是错的——桌面版能走到对象下载，
是因为那边由 `download_assets` 管线负责，不是游戏。

索引 36 的账（`piston-meta` 直接下回来数过，626,816 B）：

| 前缀 | 文件数 | 体积 |
| --- | --- | --- |
| `minecraft/sounds` | 5231 | 366.4 MiB |
| `minecraft/lang` | 144 | 89.4 MiB |
| `minecraft/textures` | 7 | 3.3 MiB |
| 其余（font/icons/resourcepacks/realms/`sounds.json`/`pack.mcmeta`） | 22 | 少量 |
| 合计 | **5404**（哈希无重复） | **485,408,223 B** |

纹理只有 7 颗这件事值得记一笔：26.x 的绝大多数纹理在客户端 jar 里的 `vanilla.zip`，
进对象仓的只有 cubemap 这类需要单独寻址的，所以崩溃点落在纹理而不是声音之前。

顺带两处还没账的，都不影响本轮结论：

- `[LWJGL] [ERROR] Incompatible Java and native library versions detected.` 只发生在
  `Loading JNI library: lwjgl_opengl` 那一步；core 那颗（我们自编的 3.4.3+4）是干净的，
  说明 `liblwjgl_opengl.so` 和 core 不是同一个 commit 编的。GL 路径这轮没用上（走的是 Vulkan），
  但它会在「Vulkan 档位不可用要回落」时咬人。
- `Services are unavailable, unable to fetch uri for SIGNALING/getConfiguration` ——
  复刻了 repack JRE 没有 `cacerts` 那笔账；`Failed retrieving info for group hardware:
  No SystemInfoProvider found`（oshi）是原版就有的噪音。

### 这一轮的边界

能说：崩溃归因到 JIT 生成代码；窗口 + Vulkan 设备 + swapchain 之前的全部步骤都拿到了实机回执；
缺的是启动器该下而没下的 463 MiB 对象。不能说：**还是零帧上屏**——`Created window` 不等于画出来，
第一次 reload 都没过，「这条路能用」这句仍然没说出口。

test19 的单变量是**把对象补齐**：`launch.rs` 新增 `prefetch_asset_objects`，复用桌面上那套
`build_asset_items`（按 `objects/前2位/哈希` 跳过已存在）+ `download_all`（`Pipeline::Native`，
并发 16，每 25 个报一次进度），挂在 `android_launch_in_process` 里索引预取之后；下不动也照样放行，
让游戏的报错点名缺哪一颗。`-Xint` 沿用不动，判据：`NoSuchFileException` 不再出现、
reload 走完之后有没有第一帧。

## test19 真机：第一帧上屏了

装机包 `Aurora-Launcher-0.7.5.9-test19-arm64-release.apk`（19,966,897 B，
sha256 `223d14a0a292e9e56e330fe371c8de6c3eedddc5d659d53b00f5470c1ac07ad3`，
`install-test.sh` 回读设备上那份逐字一致）。跟 test18 只差一件事：`launch.rs` 新增
`prefetch_asset_objects`，挂在 `android_launch_in_process` 的索引预取之后、起 JVM 之前，
复用桌面那套 `build_asset_items`（按 `objects/前 2 位/哈希` 跳过已存在）+ `download_all`
（`Pipeline::Native`、并发 16、每 25 颗报一次进度、逐颗 sha1 校验），失败也照样放行。
`-Xint` 沿用不动。

### 下载这一步的现场

```
22:52:15 [aurora-boot] 资源：资源索引 36 已在本地
22:52:15 [aurora-boot] 资源对象：资源对象缺 5213 个 / 475447377 B，开始下载
22:52:15 [aurora-boot] 资源对象：需要检查/下载 5213 个文件
…
23:00:59 [aurora-boot] 资源对象：下载进度 5213/5213
23:00:59 [aurora-boot] 资源对象：下载失败：…/game/assets/objects/23/2382caaea57324875b9873cf1d93c5b3ad28f547（error decoding response body）（继续启动，缺资源会另报）
```

5404 颗索引里有 191 颗已经在本地，所以缺 5213 颗 / 475,447,377 B；八分半钟下完，
只有最后一颗被连接截断（`error decoding response body` 是 reqwest 的传输层报错，不是哈希不符）。
`download_all` 遇错即返回，启动链按设计继续往下走——**这一颗没在标题界面上用到**，
下一轮该把「失败重试」补上，但这一轮的判据不受它影响。

### 链路第一次走完整条

```
[15:01:52] [Render thread/INFO]: Setting user: Player
[15:01:52] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
[15:01:52] [Render thread/INFO]: Using graphics backend Vulkan, using drivers: 1.4.295 Qualcomm Technologies Inc. Adreno Vulkan Driver
[15:01:52] [Render thread/INFO]: Using graphics device: Adreno (TM) 840 (QUALCOMM)
[15:01:53] [Render thread/INFO]: Created window using SDL video driver: android
[15:01:56] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla
[15:01:19] [Datafixer Bootstrap #0/INFO]: 313 Datafixer optimizations took 3373 milliseconds
```

test18 停的那一句 `NoSuchFileException` 这一轮**整份日志 0 次命中**；重载之后
`openal (ALSOFT)` 起来了，narrator 走的是我们预期的 Java 兜底
（`Error while loading the narrator` + `Narrator$InitializeException: flite_cmu_us_kal16 failed to register`，
非致命），然后进程没有再死。`aurora-crash` 目击者 **0 行**。

### 屏幕上的证据，不是日志上的证据

`adb exec-out screencap` 三组对比（脚本在 `C:\aurora-android\t19frame\`）：

| 对比 | 内容区变化 | 结论 |
| --- | --- | --- |
| 23:02 首拍 | — | 标题界面：全景 + `MINECRAFT JAVA EDITION` + 「Welcome to Minecraft!」旁白弹窗 + 四颗按钮 |
| 点 `(600,2560)` 前后（`Continue`） | **85.153%** 像素 | 输入桥是通的，界面换成了主菜单 |
| 主菜单隔 6 秒两张 | **54.587% / 45.488%** | 全景在连续转动，不是一帧定格 |

主菜单那张能直接读出身份：左下 `Minecraft 26.4.1`、右下 `Copyright Mojang AB. Do not distribute!`、
按钮 `Singleplayer / Multiplayer / Minecraft Realms / Options… / Quit Game`、黄色 splash
「Han shot first!」。

线程侧同向印证（`top -H -b -n 1 -p 16622`）：`SDLThread` 72.4% CPU、累计时间从 2:40 涨到 3:41
（进程 23:00:59 起、23:05:37 仍在，约 4.6 分钟），`Sound engine` 44.8%，`alsoft-mixer` 在跑；
`AudioTrackImpl … maxAmplitude 3095` 说明是真出声不是静音。

所以这一轮可以说的话和以前不一样了：**窗口开出来了，第一帧上了屏，而且画面在连续重绘、
触摸有响应**。前面十几轮一直卡着的那句「这条路能用」，到 test19 才有资格说出口。

### 还欠的账（都不挡第一帧）

- `logs/latest.log (No such file or directory)`：进程 CWD 是 `/`，log4j 的
  `RollingRandomAccessFileAppender` 建不出来，报 4 条后自己降级。要么起 JVM 前建好 `logs/`，
  要么把 `user.dir` 指到实例目录。
- `cacerts` 缺失 → `Services are unavailable, unable to fetch uri for SIGNALING/getConfiguration`
  每 23 秒重试一次（authlib 的 signaling 通道）。这是 repack JRE 的旧账，不是安卓新问题。
- `No SystemInfoProvider found`（oshi）→ crash report 的 hardware/software 两组信息拿不到，原版行为。
- `lwjgl_opengl` 的 `Incompatible Java and native library versions detected`：core 干净、
  opengl 那颗不是同一 commit，Vulkan 档位用不上它，但 GL 回落档会被它咬。
- 那一颗下载失败的对象（`23/2382caae…`）：`download_all` 现在遇错即返，应该改成单颗重试后再放弃。

## test20 真机：方向钉死了，画面仍是竖着写的——墙从「转屏时机」挪到 swapchain 的几何

清单给 `SdlMinecraftActivity` 写 `android:screenOrientation="landscape"`，Kotlin 侧再覆写
`setOrientationBis` 忽略 SDL 的方向请求。必须覆写的原因：MC 26.4 建的是 854×480 的 **resizable**
窗口、也不下发 `SDL.AndroidOrientations`，上游那条分支正好算出 `SCREEN_ORIENTATION_FULL_USER`
把清单顶掉（test19 实机 `setOrientation() requestedOrientation=13 … resizable=true hint=`，
紧接着 `Display id=0 rotation changed to 1 from 0`，第一帧是竖屏的）。装机一轮确认钩子生效：

```
V/aurora-sdl( 9933): 忽略 SDL 的方向请求 w=854 h=480 resizable=true hint=，钉死 landscape
V/SDL     ( 9933): Window size: 2608x1200
```

可画面还是一排竖着写的字。`dumpsys SurfaceFlinger --layers` 给出决定性一条——游戏那一层
`geomBufferSize=[0 0 1200 2608]`、`geomContentCrop=[0 0 2608 1200]`、`(ROT_0)(SCALE)`：
**缓冲本身是竖屏形状的**，系统把它整幅旋转再非等比拉伸铺满横屏。所以剩下的墙不在方向，
而在 swapchain 的几何；而 swapchain 一旦建好，MC 26.4 的 Vulkan 后端不会因 SDL 的
`surfaceChanged()` 重建它。启动器改不了游戏本体，也不能往它的字节码里注东西，
唯一的落点是**原生侧的取址入口**。

## test21 真机：自写 Vulkan 垫片把 surface transform 归一，横屏画面正了

唯一的变量是新加的 `libaurora_vk_surface.so`（本仓库自写的 C 垫片，MIT，
由 `scripts/vk-surface-pack.sh` 交叉编译两档，arm64 10,944 B）。装机包
`Aurora-Launcher-0.7.5.4-test21-arm64-release.apk`（19,983,364 B，sha256 `aad32ef14c2bf8e0…`）。

**取址这条路为什么能一处覆盖两头。** LWJGL 的每一个实例级/设备级函数都要过
`vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`，而这两颗本身是 LWJGL 按
`org.lwjgl.vulkan.libname` 指名的库里 `dlsym` 出来的；MC 另外又把 LWJGL 的
`provider.getPath()` 交给 `SDL_Vulkan_LoadLibrary`。所以把属性指到垫片的 soname，
两条路拿到的入口都是我们这一份。`android_boot.rs` 先 `open_lib` 探一次，装上才下发
soname，装不上就退回 `/system/lib64/libvulkan.so` 的原样行为；Kotlin 侧
`SdlMinecraftActivity` 的 companion 再 `System.loadLibrary("aurora_vk_surface")` 一次，
保证 LWJGL 与 SDL 命中同一份已装上的实例（bionic 只在同命名空间内按 soname 去重）。
垫片内部对真 loader 的 `dlopen` 用 `RTLD_NOW|RTLD_LOCAL`，所以既不会递归回自己，
也不污染全局组；链接期不依赖 `libvulkan.so`（闸门里 `NEEDED` 必须为 0）。

真机一轮的原文（`aurora-vksurf` 共 205 行）：

```
12-31 23:58:46.013 V/aurora-sdl( 9933): 已装上 libaurora_vk_surface.so
12-31 23:58:58.568 I/aurora-vksurf( 9933): 真 loader = libvulkan.so
12-31 23:59:38.944 I/RustStdoutStderr( 9933): [15:59:38] [Render thread/INFO]: Using graphics device: Adreno (TM) 840 (QUALCOMM)
12-31 23:59:38.973 I/RustStdoutStderr( 9933): [15:59:38] [Render thread/INFO]: Created window using SDL video driver: android
12-31 23:59:41.959 I/aurora-vksurf( 9933): KHR 原始：currentExtent=2608x1200 min=1x1 max=4096x4096 supportedTransforms=0x1ff currentTransform=0x2
12-31 23:59:41.960 I/aurora-vksurf( 9933): KHR 已改写：currentExtent=1200x2608 min=1x1 max=4096x4096 supportedTransforms=0x1 currentTransform=0x1
```

**驱动报的确实是「横屏 extent + 90° 预旋转」**，这一对值按 Vulkan 语义是自洽的：
`currentTransform` 是 surface 坐标到 framebuffer 坐标的变换，`ROTATE_90` 意味着应用要把自己
画的内容预旋转 90° 再交出去。MC 走的是桌面代码路径，不预旋转，于是合成器按那颗 transform
把整层转 90°——就是 test20 看到的竖字。垫片把 `currentTransform` 写成 `IDENTITY`、
`supportedTransforms` 收窄到只剩 `IDENTITY`（0x1），游戏就没有「要预旋转」这个选项了。

改完之后画面正了，两头都对上：

- 那一层的几何从 `geomBufferSize=[0 0 1200 2608]` 变成 `geomBufferSize=[0 0 2608 1200]`、
  `geomContentCrop=[0 0 2608 1200]`、`geomBufferTransform=0`、`geomLayerTransform (ROT_0)(IDENTITY)`；
  BufferQueue 侧 `w/h:2608x1200 RGBA_8888_UBWC`。
- 截图是读得懂的横屏主菜单：`Singleplayer / Multiplayer / Minecraft Realms / Options… / Quit Game`
  全部横排，比例正常，左下角 `Minecraft 26.4.1`，全景在转（内容区连续两帧差异
  45.204% / 24.705%，跳过状态栏 y≥200）。

**这一轮没有归因干净的地方，写在这里免得下次误读。** 开局脚本想把系统钉在竖屏，但游戏页起来之前
显示已经是横的（`cur=2608x1200 mRotation=3` → 启动后 `mRotation=1`；启动器自己的
`MainActivity` 也是 `sensorLandscape`），所以驱动报的 extent 本来就是横屏形状，垫片那句
「顺手把 extent 也对调」在这台机器上是**空转**——缓冲最终是 2608x1200，也就是 MC 用的是自己的
窗口尺寸而不是我们给的 `currentExtent`。真正承重的只有 transform 归一那半句。下一轮要做的是：

1. 把改写规则收窄成**只动 transform、不动 extent**（现在的写法在「MC 真按 `currentExtent`
   建 swapchain」的设备上会交出一个竖屏形状的尺寸，是潜在坑）；
2. 一轮 A/B 关掉垫片（同一个包加一个 `debug.aurora.vksurf` 开关），确认画面确实会退回歪的，
   才算把「垫片是必要的」这条钉死；
3. 顺带验 `vkCreateSwapchainKHR` 要不要一起包（本轮故意没包，保持一轮一个变量）。

## test22 真机：三档 A/B 钉死垫片必需的是哪一半

test21 留下的两句——「把改写收窄成只动 transform」和「一轮 A/B 关掉垫片」——这轮一起做掉了，
而且**没有出两个包**：垫片自己读 `debug.aurora.vksurf` 选档（`off` / `xform` / `full`，进程里
只读一次），所以三档跑的是同一个 APK、同一个实例、同一个 JIT 档，唯一的变量就是「垫片改不改数据」。
对照包 `111676b2…1fb4`（20,081,668 B）与 0.7.5.7 出厂那份的差别只有这颗垫片：`.text` 尺寸相同、
导出符号哈希相同（`56c0cc333e2924c0`）、指令流指纹相同（`8fd4d80740ffd67562cc6ae7`），
多出来的 8 KiB 全在 `.rodata`（`include_str!` 进去的 RELEASE_NOTES）。

| 档位 | 改了什么 | 设备侧回执（logcat 原文） | 画面 |
| --- | --- | --- | --- |
| `off` | 照样 dlopen、照样转发，一个字段不动 | `KHR 原始：currentExtent=2608x1200 min=1x1 max=4096x4096 supportedTransforms=0x1ff currentTransform=0x2` → `KHR 档位=off，原样交回（一个字段没动）` | **歪的**：主菜单整层转了 90°，字竖着写，按钮成三根竖条 |
| `xform` | 只把 `currentTransform` 钉成 `IDENTITY`、`supportedTransforms` 收到 0x1 | `KHR 已改写（xform）：currentExtent=2608x1200 min=1x1 max=4096x4096 supportedTransforms=0x1 currentTransform=0x1` | **正的** |
| `full` | 再加 extent 三对宽高交换（0.7.5.7 出厂那份） | `KHR 已改写（full）：currentExtent=1200x2608 min=1x1 max=4096x4096 supportedTransforms=0x1 currentTransform=0x1` | 与 `xform` 同级 |

判据不看日志措辞，只看设备侧的硬事实：

- **合成器那一层**。`off` 档 `dumpsys SurfaceFlinger --layers` 里游戏层带着
  `toDisplayTransform={ scale x=2.1733 y=0.4601 }`——2608/1200 与 1200/2608，正是 test20
  那个各向异性拉伸的比值；`xform` 与 `full` 两档这一行不再出现。
- **截图**。`xform` / `full` 都是读得懂的横屏主菜单（`MINECRAFT` / `JAVA EDITION` /
  `Happy New Year!` 横排，左下角 `Minecraft 26.4.1`，右下 `© Mojang AB`，按钮
  单人游戏 / 多人游戏 / Minecraft Realms / 选项… / 退出游戏）；`off` 是同一份内容转 90° 再压扁。
- **动画还在跑**，所以差别不是「有没有在画」而是「画得正不正」：每档三帧连拍的内容区差异
  `off 43.168% / 42.064%`、`xform 50.282% / 49.938%`、`full 50.204% / 49.938%`。
- `xform` 与 `full` 的首帧内容区均值 RGB 差在 0.1 以内（`[69.0,65.7,74.8]` vs
  `[68.9,65.6,74.8]`），差异百分比差 0.078 个百分点——extent 那三对宽高交换在这台机上
  没有任何可观测后果，和 test21 猜的「那句是空转」一致。

**落进代码的结论**：垫片必需，必需的是 transform 那半；extent 交换不必要，所以
`scripts/vk-surface-pack.sh` 的默认档是 `MODE_XFORM`，`full` 只作为回归对照留着。
一轮结束属性按开局值回读还原（`debug.aurora.inproc=` … `debug.aurora.resizepush=1`）。

**这一轮没算干净的三笔，别当成已验**：

1. `t22-round.sh` 里 `geom()` 的 `grep -A3` 窗口只截到 `toDisplayTransform`，没截到
   `geomBufferSize` / `geomContentCrop` / `geomBufferTransform`，所以「缓冲形状」这一项三档
   都没有数据——要按缓冲尺寸下结论得先把那个窗口放宽。
2. test21 那条「`vkCreateSwapchainKHR` 要不要一起包」这轮仍然没碰，垫片还是只包
   `vkGetPhysicalDeviceSurfaceCapabilities{,2}KHR`。
3. 三档都出现 `signal 11 … comm=SDLThread si_addr=0xc si_code=1(SEGV_MAPERR)`（logcat 里
   `aurora-crash` 行数 498 / 469 / 508），数量与档位无关，所以它是既有的另一条线
   （test14 之后的资源重载那一发），不是垫片引入的；画面能出来就说明它被接住了。

## 原生层组件包与十库预检

MC 26.4.1 的 `NativeLibrariesBootstrap.loadLibraries()` 里七个 `loadXxx()` 只有
`tryLoadingVulkan()` 自带 `catch (Throwable)`，其余六个 loader 任一失败都当场致命——
而现场只有一句 `Failed to locate library: libopenal.so` 加一份 crash report。所以这一层
被拆成三件事：**装什么、怎么装、装不上时怎么说**。

**装什么。** `scripts/android-natives-pack.sh` 产出 `aurora-natives-<abi>.zip`，
两档各一张 pin 表（同一版本的 32/64 位 `.deb` 内容不同，哈希不能共用）：

| 文件 | arm64-v8a | armeabi-v7a | 来源 |
| --- | --- | --- | --- |
| libopenal.so | 1,652,224 | 1,169,180 | Termux `openal-soft 1.25.2-3`（LGPL-2.1，≥1.23 才有 AAudio 后端） |
| libfreetype.so | 655,456 | 440,168 | Termux `freetype 2.15.0`（FTL） |
| libshaderc.so | 124,944 | 67,332 | Termux `shaderc 2026.5-1`（Apache-2.0，改名自 `libshaderc_shared.so`） |
| libspirv-cross.so | 3,323,392 | 2,209,548 | Termux `spirv-cross 1.4.370.0`（Apache-2.0，改名自 `libspirv-cross-c-shared.so`） |
| libglslang.so / libSPIRV-Tools-shared.so / libSPIRV.so / libglslang-default-resource-limits.so | 8,057,608 / 1,890,368 / 3,968 / 27,280 | 5,497,296 / … | Termux `glslang 16.7.0`、`spirv-tools 1.4.370.0` |
| libc++_shared.so | 1,423,696 | 994,772 | Termux `libc++ 30` |
| libpng16.so / libz.so.1 / libbz2.so.1.0 / libbrotlidec.so / libbrotlicommon.so | 178,248 / 74,056 / 50,328 / 45,472 / 133,352 | 122,172 / 56,048 / 39,028 / 36,452 / 130,816 | Termux `libpng 1.6.59`、`zlib 1.4`、`libbz2 1.0.8-8`、`brotli 1.2.1` |

合计 14 颗：arm64 未压缩 17,640,392 B / zip 6,449,513 B（sha256 `12b8e1ce…`），
armv7 未压缩 12,157,336 B / zip 5,715,248 B（sha256 `6ab39fd4…`）。
core / opengl / stb 三颗不在包里——它们由 `scripts/lwjgl-core-pack.sh` 自编并随 APK 装。
版本铁律是自然满足的：Mojang 的坐标本身就是
`org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0` 与 `org.lwjgl:lwjgl-shaderc:3.4.3-mojang-2026.5-rc1`，
和 Termux 侧的 freetype 2.15.0 / shaderc 2026.5 正好对上。

**打包闸门三道**，任一不过就 `exit`，不产出半成品：任何一颗的 `DT_NEEDED` 里出现 glibc soname；
包内依赖不闭合（NEEDED 既不在系统库白名单里、也不在包内）；六个入口符号
（`alcCreateContext` / `FT_Init_FreeType` / `shaderc_compiler_initialize` /
`spvc_context_create` / `inflate` / `BZ2_bzDecompressInit`）缺任一。

**怎么装。** `launch::prefetch_android_natives` 与 JNA 那颗同一套做法：先读
`<natives>/.aurora-natives-<abi>.json` 这个 stamp，命中且文件都在就零下载返回；否则按
`android_natives_candidates(abi)` 的三条源（分发站 → GitHub raw 的
`aurora-launcher-android` 分支 → Gitee raw 同分支）依次取 zip，解开后**逐颗**验
sha256 + size + `\x7fELF` 魔数再落盘，stamp 最后写、且直接写 zip 里那份 manifest 原文，
所以中途失败下次会整包重来而不是留下半个。第三方产物不进仓库、不进 APK。

**装不上时怎么说。** `android_boot.rs::preflight_native_libs` 在**创建 JVM 之前**跑，
先按 `ANDROID_NATIVE_PRECHECK` 九颗（`libjnidispatch` / `libopenal` / `libSDL3` /
`libspirv-cross` / `libfreetype` / `liblwjgl` / `libshaderc` / `liblwjgl_opengl` /
`liblwjgl_stb`）逐个绝对路径 `dlopen`，缺文件或加载失败都直接终止并把 linker 原话带回界面：
「包不完整：缺 libshaderc.so」或「包不完整：libopenal.so 加载失败（dlopen failed: …）」。
同时 `lwjgl_lib_props()` 下发 `-Dorg.lwjgl.libname` 与各模块的
`org.lwjgl.{openal,sdl,spvc,freetype,shaderc,shaderc.spirv_tools}.libname` 绝对路径加
`-Dorg.lwjgl.util.DebugLoader=true`；因为 `Library.loadSystem` 的绝对路径分支是
**成功即 return、不回退**，所以属性只对真实存在的文件写，缺的那颗宁可不写让 LWJGL 自己走
`SharedLibraryLoader`。`org.lwjgl.shaderc.spirv_tools.libname` 必须显式给：Mojang 那颗
glibc `libshaderc.so`（9,047,672 B）把 glslang 与 SPIRV-Tools 静态链在了一起，
`ShadercLibrary` 后四个 `load` 拿 `Shaderc::getLibrary()` 兜底就够；Termux 是拆分产物、
`libshaderc.so` 只导出 `shaderc_*`，不给这条属性的话 `SPV` 那 55 个符号会去
`libshaderc.so` 里找。

**真机踩到的那一脚：bionic 不看调用方旁边的目录。** 2026-12-31 装机第一轮，
组件包本身是好的——logcat 原文「组件：原生层组件包已下载并校验 14 颗共 17640392 B → …/natives/26.4.1」——
但预检当场报：

```
【进程内启动·原生层】包不完整：libopenal.so 加载失败
（dlopen failed: library "libc++_shared.so" not found:
  needed by /data/data/com.aurora.launcher/instances/…/natives/26.4.1/libopenal.so in namespace clns-10）
```

`libc++_shared.so` 就躺在同一个目录里，1,423,696 B，sha 也对。原因是 bionic 解析
`DT_NEEDED` 时只看命名空间的搜索路径与「已经装进内存的库」，**不会去看调用方那颗 `.so`
所在的目录**（这正是本文「Mesa 变量或 ld.so 搜不到兄弟依赖」那节的同一个坑，只是这次
换成了我们自己下发的绝对路径）。修法不是给 Termux 的产物重打 `DT_RUNPATH`（那要改二进制，
与「只解包不改字节」的原则冲突），而是**先把包内依赖装进全局组**：预检改成不动点迭代，
一轮把目录里所有 `.so` 各试一次 `dlopen(RTLD_NOW|RTLD_GLOBAL)`，装不进的留下轮再试，
直到某一轮零进展；这样 `libopenal.so` 被试到时装好的 `libc++_shared.so` 已在全局组里。
依赖图不硬编码（两档 ABI 的包内容会变），报错也取**最后一轮**那条，因为第一轮那条往往只是
「依赖还没进全局组」，最后一轮才是真根因。

## 纯自研线与衍生产品不混用

界线按**产物来源**判，不按「许可证名字」判，一句话：**上游项目自己改过或重打包的东西一律不进自研线**。

- 自研线（`aurora-launcher-android`，MIT）只用三类东西：① 我们自己从 SDL 官方源码构建的
  `libSDL3.so`（zlib，改动逐条记档）；② SDL 官方 `android-project` 里那份原始
  `org.libsdl.app` Java 胶水（文件头就是 `Licensed under the zlib license`，署名即可）；
  ③ 作为**运行时组件包**按需下载的 bionic 上游包（mesa / libglvnd / openal-soft / Vulkan ICD），
  它们不链进 `libaurora_launcher_lib.so`，用户可随时替换或删除。
- 衍生线（`aurora-launcher-android-gpl3`）承接别人做好的成品：Amethyst 的 `SDL-release.aar`
  （实测含 arm64 `libSDL3.so` 2,040,128 B、armv7 1,310,804 B，只导出 `JNI_OnLoad`、
  `Java_org_libsdl_app*` 为 0）、`lwjgl-3.4.1-natives-release.aar`、`openal-soft-release.aar`、
  `angle-release.aar`、`kopper-zink-release.aar`，以及 FCL 的窗口层
  （`org/lwjgl/glfw/CallbackBridge.java` 22,652 B、`native_hooks/sdl_hook.c`）。
- 一个必须看清的坑：Amethyst 树里 `org/libsdl/app/SDLSurface.java` 的文件头写着 zlib，
  内容却 `import static org.lwjgl.glfw.CallbackBridge.windowWidth`——**它已经被改成耦合自己的
  GPL 窗口层了**。看文件头判断许可会误判，得看内容。自研线要这份胶水就只能取 SDL 上游原始版本。

顺带改一处口径：`gl4es` 是 **MIT**（上游仓库根的 LICENSE），不是先前这里写的 GPL，所以这一档在自研线上
不是「永远只能显示需要外部提供」，而是 `scripts/gl4es-pack.sh` 从上游提交自编、按运行时组件包分发的一颗
`libGL.so.1`。它的上限是能力不是许可：1,223 个 `gl*` 里没有 UBO（`glBindBufferBase`），顶得住
1.13.2–1.21.5，顶不住 1.21.6 起 RenderPearl 直接用 UBO 的那一批；而且这一档至今只过了编译门与包体闸门，
真机画面还没有。

## 触屏注入层：MC 的事件契约、三条状态通道与可自定义映射

> 代码：`src-tauri/src/android_input.rs`（2,263 行 / 21 个单元测试）与
> `src-tauri/gen/android/app/src/main/java/com/aurora/launcher/AuroraInputOverlay.kt`（1,826 行）。
> 状态：**按键层已在真机确认过**——绘制、开界面自动切指针、常驻诊断行都在 25102RKBEC 的截图与
> logcat 里对过账（见「开合成台 / 背包自动切鼠标指针」那几条回执）。**2027-01-02 新增的布局编辑与
> 108 键选择器也上了屏**：第一轮（`0.7.5.8-t27`）在真机按出四个缺陷，修完的第二轮（`0.7.5.8-t27b`）
> 逐条重验，原文与算式见「布局编辑器在真机第一轮抓出的四个缺陷」。
> 按本页口径，没上屏验证过的事实一律标注状态。

### 为什么只能合成鼠标 + 键盘

MC 26.4 的 `SDLEventHandler.pollEvents()` 只认这几类事件（`javap -c` 数出来的分派表，不是猜的）：

| SDL 事件 | 值 | 游戏里的用途 |
| --- | --- | --- |
| `KEY_DOWN` / `KEY_UP` | 768 / 769 | `InputConstants` 的按键表 |
| `TEXT_EDITING` / `TEXT_INPUT` | 770 / 771 | 聊天框、命名框的打字 |
| `KEYMAP_CHANGED` | 772 | 键盘布局切换 |
| `MOTION` / `BUTTON_DOWN` / `BUTTON_UP` / `WHEEL` | 1024–1027 | 指针移动、点击、滚轮切快捷栏 |
| `DROP_FILE` / `DROP_TEXT` / `DROP_BEGIN` | 4096 / 4098 / 4099 | 拖放 |

**没有任何触屏 / 手指分支**。所以「点得动、挖得掉、打得了怪、能跑步游泳、能打字发指令」这件事，
唯一的路径是把手指翻译成一个鼠标加一块键盘——这也意味着这一层不需要改游戏本体一个字节，
不需要 mixin、不需要注字节码，与 `gl4es` / FCL 那类「改窗口层」的做法完全无关。

### 三条状态通道，缺一条就是静默失败

| 通道 | 原生 API | 谁在读 | 只喂别的通道的后果 |
| --- | --- | --- | --- |
| 事件队列 | `SDL_PushEvent` | `pollEvents()` 的分派表 | `InputConstants.isKeyDown` 不看队列 → 走路键时好时坏 |
| 状态数组 | `SDL_GetKeyboardState` | `InputConstants.isKeyDown` 每帧轮询 | **`PushEvent` 不会更新这个数组** → 按住类动作（疾跑、潜行、持续挖方块）全部无效 |
| 修饰键 | `SDL_SetModState` | 鼠标事件的按钮修饰位**现问这里** | 按键事件体里的 `mod` 字段不算数 → Shift+点击这类组合对不上 |

鼠标还得**同时给绝对坐标与相对位移**：`MouseHandler.onMove(window, x, y, dx, dy)` 在指针抓取
状态下用 `dx/dy`，未抓取时用 `x - xpos`。只给一种的表现是「转视角正常，但菜单里点偏」。
`window == 0` 是被接受的，所以不需要真的拿到 SDL 的 `SDL_Window*`。

文本必须走 `TEXT_INPUT`（771）而不是逐键 `KEY_DOWN`——那是输入法那条路。而且
`SDL_AddEvent` **接管** `event.text.text` 并用 `SDL_free` 释放，所以字符串只能用 `SDL_malloc`
分配、交出去之后绝不自己释放；只有 push 失败时才由我们 `SDL_free`。这条写错的表现是
偶发崩溃或堆损坏，而不是「打字没反应」，最难查。

### SDL3 ABI 事实（对着 tag `4efb4a0` 的头逐字段核对，并进了测试断言）

- `sizeof(SDL_Event) == 128`（`static assert` 在测试里钉住）。
- 字段偏移：`KeyboardEvent` kind@24 scancode@28 mod@32 down@34 repeat@36 padding@37；
  `MotionEvent` state@24 x@28（绝对）… xrel@40（相对写回）；`ButtonEvent` button@24 down@25 x@28；
  `WheelEvent` x@24 direction@32 integer_y@48；`TextInputEvent` text@24。
- `SDL_Button` 与掩码：`SDL_BUTTON_LEFT=1 MIDDLE=2 RIGHT=3`，
  `SDL_BUTTON_MASK(X) = 1u << ((X) - 1)` → 左 1 / 中 2 / 右 4；`state` 字段放的是掩码，不是按钮号。
- 可打印键码就是 ASCII：字母**小写**、`RETURN=0x0d`、`ESC=0x1b`、`BACKSPACE=0x08`、`TAB=0x09`、
  `SPACE=0x20`、`SLASH=0x2f`、`DELETE=0x7f`；不可打印的是 `SDLK_SCANCODE_MASK (1u<<30) | scancode`。
  注意 `ZERO` 的 scancode 是 39 而不是 30（数字 1–9 = 30–38），所以 `'0'` 这个特例不能按算式推。
- 用到的导出符号七个：`SDL_PushEvent`、`SDL_GetKeyboardFocus`、`SDL_GetKeyboardState`、
  `SDL_GetModState`、`SDL_SetModState`、`SDL_GetWindowSize`、`SDL_malloc`（`exports.txt` 共 1,269 个 `SDL_*@@SDL3`）。
  解析时七个都在才认为注入层就绪，缺任何一个就退回「没有屏上控件」，绝不半接线。

**scancode 是 HID 使用表顺序，不是键盘物理排布**：字母按 A=4…Z=29 字母序，所以
Q=20、R=21、T=23，而不是按物理位置猜的 16/17/19；S=22、W=26、E=8、D=7、F=9、C=6、X=27；
数字 1–9 = 30–38、0 = 39；`RETURN=40 ESC=41 BACKSPACE=42 TAB=43 SPACE=44 MINUS=45 EQUALS=46 SLASH=56`；
`F1=58 F3=60 F5=62`；方向键 `RIGHT=79 LEFT=80 DOWN=81 UP=82`；修饰键
`LCTRL=224 LSHIFT=225 LALT=226 LGUI=227 RCTRL=228 RSHIFT=229`；`F1..F12=58..69`、
编辑区 `INSERT/HOME/PAGEUP/DELETE/END/PAGEDOWN=73..78`、小键盘 `NUMLOCKCLEAR..KP_PERIOD=83..99`、
`APPLICATION=101`、媒体键 `MUTE/VOLUMEUP/VOLUMEDOWN=127/128/129` 与 `MEDIA_PLAY_PAUSE=271`。
这一条本轮真踩过：猜值能编过、测试能过一半、真机上「聊天」键静默发到别的键。
现在 `keymap_roundtrip` 与 `broken_keymap_entries_are_dropped_not_fatal` 两个测试都把
`sc::Q == 20` 当断言写着，改错就红。

### 动作目录与自定义映射：语义全在 Rust，Kotlin 只画几何

`ACTIONS` 是 27 条 `ActionSpec{id,label,desc,group,hold,default}`，分 5 组
（移动 / 姿态 / 交互 / 界面 / 快捷栏）。三条设计约束：

1. **摇杆不绑 scancode，绑动作 id**。`STICK_IDS = ["forward","back","left","right"]`，
   摇杆向量 → `stick_axes(vx, vy, dead_zone)` → 该按住哪些 id → 查当前映射 → 发键。
   所以把「前进」改成方向键，摇杆真的跟着变；`stick_targets_are_action_ids_not_scancodes` 钉住这点。
2. **存档只写与默认不同的条目**（`{"command":{"kind":"key","code":56}}`）。默认表将来改了，
   旧存档不会把过时的键塞回来。解析时认不出的动作名 / kind / 越界 code 一律丢掉——
   键位表是用户能改的，改坏了最多是「这个键没反应」，不该让整份映射失效。
3. **`nativeSetBinding` 换键时先用旧绑定发一次抬起**。否则那个槽位正按着就换绑定，旧键永远
   卡在下行状态（人物一直往前走的经典成因）。`nativeKeymapApply` 同理，先 `nativeReleaseAll`，
   并打一行「换映射时松开了 N 个按住的槽位」。删按钮是同一个坑的反方向，见下面
   `nativeForgetBinding` 那一段。

按住集合是**每次重算**而不是增量维护（`refresh_masks` 从 `held` 重新折算鼠标掩码与修饰键），
这样任何一条路径漏发 UP 也不会漂移。「屏幕上显示可执行操作」的数据源就是这份目录
（`catalog_json`：分组、动作、说明、当前绑定、34 个常用候选项、**整张 108 键表与十个分区名**、
**玩家自定义按钮那一列**、摇杆占的四条），
Kotlin 侧渲染它，所以面板写着什么键，按下去发出去的就是什么键。

### 108 键的键位表、布局编辑与自定义按钮

这一节是 2027-01-02 那一轮加上去的：之前面板只有 34 项下拉、键帽位置全写死、玩家不能加按钮。
**分工没变**——键的语义、id 规则、覆盖表与目录 JSON 在 Rust（`cargo test` 测得到），几何与控件在
Kotlin（SharedPreferences 存盘，gradle 编译门兜着），中间只有 JNI 一条通道。

#### 键位表是一份数据，不是控件里的一串字

`android_input.rs` 里的 `KEYBOARD: &[KeyCap]` 有 108 条 `{code, name, zone}`，`zone` 就是物理分区名：

| 分区 | 颗数 | 内容（括号里是 SDL3 的 scancode） |
| --- | --- | --- |
| 功能键 | 16 | `Esc`=41、`F1..F12`=58–69、`打印/滚动锁/暂停`=70/71/72 |
| 主键·数字行 | 14 | `` ` ``=53、`1..9`=30–38、`0`=39、`-`=45、`=`=46、`退格`=42 |
| 主键·上排 | 14 | `Tab`=43、`Q..P`、`[`=47、`]`=48、`\`=49 |
| 主键·中排 | 13 | `大写锁`=57、`A..L`、`;`=51、`'`=52、`回车`=40 |
| 主键·下排 | 12 | 左右 `Shift`=225/229、`Z..M`、`,`=54、`.`=55、`/`=56 |
| 主键·底排 | 8 | 左右 `Ctrl`=224/228、左右 `Win`=227/231、左右 `Alt`=226/230、`空格`=44、`菜单键`=101 |
| 编辑键 | 6 | `插入/Home/PgUp/删除/End/PgDn`=73–78 |
| 方向键 | 4 | `上/左/下/右`=82/80/81/79 |
| 小键盘 | 17 | `Num 锁`=83、`除 × − + 数字回车`=84–88、`7..0` 与 `.`=89–99 |
| 媒体键 | 4 | `静音/音量+/音量−`=127/128/129、`播放/暂停`=271 |

```text
面板里就是照这个顺序一排一排摆，每排横向滚动：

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

颗数（108）、scancode 唯一性、十个分区齐全、以及「34 条常用候选在表里同名存在」全是断言
（`keyboard_table_is_a_complete_108_key_board`）。为什么要这张表：光在文案里写一句「参考 108 键的键盘」
而没有数据在后面钉着，就和「键帽写着 E、按下去发别的键」是同一类错误——编译过、看着对、真机上不对。
主键盘的 1 与小键盘的 1 是两颗不同的 scancode（30 与 89），《Minecraft》也分开认
（`INPUT_K_1` / `INPUT_K_KP_1`），所以断言里专门有一条 `assert_ne!(sc::ONE, sc::KP_1)`，两排不许合并。
媒体键那四颗编号超出 255，走的是 `keycode_of` 里 `SDLK_SCANCODE_MASK` 那一支——它们以前进不了候选表，
现在绑得出去，也是这条断言（`KEYBOARD.iter().any(|k| k.code > 255)`）在看着。

`catalog_json` 因此多带三个字段：`keyboard`（108 条）、`zones`（十个分区名，同时就是渲染顺序）、
`custom`（玩家自己加的按钮，`{id, kind, code, name}`）。Kotlin 侧按 `zones` 逐排渲染
`HorizontalScrollView`；鼠标键单列一排——它的 `code` 与 scancode 不在同一命名空间，`kind` 也不同
（`key` / `button` 到 JNI 才折成 0 / 1）。

#### 布局编辑：几何按「占安全区的比例」存

`Spec{id, text, cx, cy, w, h, stick}` 说的是一颗按钮**长在哪儿、多大**，四个数都是 0..1 的比例，
分别相对安全区（insets 之内）的宽与高。**不存像素**，所以转屏、换分辨率、改缩放都不会把它留在屏外：

```text
  x_像素   = safeL + cx * (safeR - safeL)          （再交给 place() 夹一次，越界就往回挪）
  宽_像素  = w * (safeR - safeL) * uiScale
```

- 编辑态下 `onTouchEvent` 整层接管，触摸不再折算成按键，所以摆布局期间游戏里一颗键都发不出去；
  `enterEdit()` 开头先 `releaseAll()`，免得带着「正按着 W」进编辑。
- 第一下选中（露出右上角 × 与右下角把手）；**选中之后再按第二下仍然按「挪位置」起手**，只有松手时
  位移不足 `DRAG_SLOPE = 12 px` 才算「原地换键」弹键表（为什么不在按下时就弹，见下面真机那四个缺陷第 2 条）。
  拖中心 = 挪位置，拖右下角 = 绕中心缩放（半径取手指到中心的距离，下限 30 px 免得按一下就缩没）；
  挪与缩一律按「起手势的中心 + 这一指的位移」折算，按下点偏出中心多远都不会让键帽凭空跳。
- 「＋新增」先起名、再从同一张键表挑键，**挑中键才 `placeCustom()` 落进比例表**；取消或按返回键
  只把 `pendingAdd` 清掉，不会留下一颗按了没反应的死键。
- 摇杆不是一个 `Slot`，所以在比例表里占一条自己的 id `__stick`（`w` 存直径），可挪可缩可删；
  删掉之后 `layoutFromSpecs` 会把 `stickR` 归零，`inStick` / `moveStick` 都跟着判死，不然旧圈还留在
  原地吃掉本该给视角的触摸。
- `NO_BIND_IDS = {fly, wheel_up, wheel_down}` 不参与换键，只挪位置和改大小——这三颗发的是自家逻辑
  （连点两下跳跃 / 直接发滚轮事件），《Minecraft》里没有对应的键。点它会弹一句说明，不是静默无反应。
- **没编辑过的设备一个像素都不变**：`layout()` 只在 `specsOf(mode)` 有内容（内存或存档）时才走比例表，
  否则原样走那套逐颗写死的出厂几何；存档 JSON 读坏或空表也只当「没有存档」，退回出厂几何。
- 切模式（含开界面自动切档）会先 `exitEdit()` 落盘退出——不然玩家正在拖的键帽会被另一套布局换掉，
  松手时写进的是另一模式的比例表。

#### `cu-` 自定义按钮：加一种按钮，不加一条通道

Rust 侧 `CUSTOM_PREFIX = "cu-"` + `is_custom_id()`（前缀之后 1..24 字节 `[a-z0-9-_]`）认得它。覆盖表
类型从 `BTreeMap<&'static str, Binding>` 换成 `KeyMap = BTreeMap<String, Binding>`，配 `resolve_binding(map, id)`：
**有覆盖吃覆盖，没覆盖吃内置默认，`cu-*` 没绑过就是 `None`**。于是 `nativeAction` 返回 false 并记一行
「按钮 X 还没绑任何键」，而不是随便挑一颗发出去。`parse_keymap` 对 `cu-*` 无条件保留、对其他未知 id
一律丢弃，所以手改存档塞进来的死键活不下来（`custom_button_ids_round_trip_through_the_archive` 测的就是这一圈）。

代价只有一个新 JNI 入口 `nativeForgetBinding(id)`（第 18 个）：删按钮必须**先按当前绑定补发一次抬起、
再摘掉覆盖项**。顺序反过来就是「id 先没了、松键时按 id 查不到绑定」，那一键永远卡在下行状态——
和上面第 3 条设计约束是同一个坑的两个方向。

「内置键位全部恢复默认」也不再一键清空整张覆盖表：Kotlin 侧先把 `cu-*` 摘出来、`nativeKeymapApply`
只交这份，玩家的按钮不会被打成死键。

#### 参考与归属

键表本身取自 SDL3 tag `4efb4a0` 的公开头文件 `SDL_scancode.h`（zlib）——那是 HID usage 顺序的事实表，
`MUTE/VOLUMEUP/VOLUMEDOWN = 127/128/129`、`MEDIA_PLAY_PAUSE = 271`、`APPLICATION = 101` 逐条对着抄的编号；
`SDLEventHandler.pollEvents()` 的分派表仍然只来自 `javap -c` 的只读分析。「选中—拖拽—换键」这个交互形状
是这类布局编辑器的通行做法，但键表、比例存盘、`cu-` id 规则、JNI 契约与全部实现都是本仓库自己写的
（MIT），没有从 FCL / Zalith / Amethyst / Pojav 任何一份源码里搬过一行。

#### 布局编辑器在真机第一轮抓出的四个缺陷

键位表和编辑器编译门一句都没报，四个缺陷全靠手指在 `ff56b154`（25102RKBEC / Android 17，2608×1200，
uiScale=1）上按出来——四处都在 Kotlin 侧，所以判据只能是屏上有反馈 + `aurora-input` 的日志行。

1. **拖拽不跟手，键帽瞬移到左上角**。`editDrag` 原来把「当前手指位置」直接当中心写进比例表
   （`sp.cx = (x - safeL) / sw`）。手指按在键帽边上、偏出中心 200 px，第一帧键帽就凭空跳 200 px；
   往左上拖则立刻被 `coerceIn(0f, 1f)` 夹到 (0, 0)，表现是「一拖好几颗键堆到屏幕左上角」。
   修法：`beginDrag()` 起手时同时记住元素中心 `editStartCx/editStartCy` **和手指落点** `editDownX/editDownY`，
   之后每帧算 `中心 + (手指 − 落点)`；只记中心不记落点就是原来那个偏移。
2. **第二下在任何情况下都弹键表，拖拽中途被抢**。原来判定在 `editDown` 里就做 `pickKeyboard()`，
   于是「按住已选中的那颗往外拖」在按下那一瞬间就进了选择器，手指还在动、底下已经在换键。
   修法：`editDown` 只把目标记进 `editTapId` 并照常按拖拽起手，把「换键 / 拖拽」的分岔挪到 `editUp`——
   `dx² + dy² > DRAG_SLOPE²` 算拖拽，原地松手才弹键表。摇杆和 `NO_BIND_IDS` 那三颗在松手时给一句说明，
   不再静默、也不进键表。
3. **按过「恢复布局」之后整个编辑器失灵**。「恢复布局」把内存里的比例表清成 `null`（存档写 0 条与之等价，
   `parseSpecs("")` 读回来就是 `null`，所以那不是丢数据，是「这一模式按出厂几何摆」）。此后 `editDrag`
   找不到 `Spec` 就 `return`，拖哪颗都没反应，看着像编辑器坏了。修法：新增 `editableSpecs()`——
   当前模式没有内存表时，先按**当前画面**用 `captureDefaults()` 折算一份再改。
4. **「恢复布局」之后删除是空操作，却照样报成功**。`removeSpec` 原来只在「已有存档的那份表」上 `removeAll`，
   表为空时什么都没摘掉，日志仍然打「已删除按钮 …」。修法同第 3 条：当前模式走 `editableSpecs()` 摘；
   另一模式仍只在真有存档时摘，不替玩家凭空造一份布局。

修完之后同一台机器上的回执（包 `0.7.5.8-t27b`，sha256
`1d095426fc89c2ca7cdcd0563219e80de1ce7f9cb0d577b6c1050cbebf384c16`，三道装机闸门
`=== 闸门结论：全部通过 ===`；五颗 `debug.aurora.*` 先逐个 `getprop` 回读确认全为空，跑的是出厂档）。
日志行的格式由 `editUp` 写死：`已${改大小|挪位} <id> → 中心 (cx, cy) · 尺寸 (w, h)，这一指走了 (dx, dy) px`。

```text
进入布局编辑：点一下选中、再点一下换键，拖中心挪位置，拖右下角改大小，点右上角 × 删除
已挪位 pick_block → 中心 (0.753, 0.524) · 尺寸 (0.11, 0.111)，这一指走了 (-455, -182) px
已改大小 pick_block → … 尺寸 (0.202, 0.288)
已新增自定义按钮 cu-911819（自定义）→ 键 F5
已删除按钮 pick_block
布局已存盘：操作模式 0 个元素，指针模式 11 个元素（0 = 这一模式按出厂几何摆）
```

第一行数字和那一指是对得上的：安全区 x∈[166, 2606.6]（宽 2440.6）、y∈[146, 1200]（高 1054），
起手势中心 = `166 + 0.753×2440.6 + 455 ≈ 2458`、`146 + 0.524×1054 + 182 ≈ 880`，正是指针档右列第三行那颗。
存盘之后 `install -r` 与整进程重启都还在（删掉的中键仍是删掉、自定义那颗位置和角标都回来），
所以这条链的持久化也一起验了。

**验证状态**：桌面 21 项 `android_input` 用例全绿、两档交叉编译 0 退出、`:app:compileArm64ReleaseKotlin`
BUILD SUCCESSFUL，**且布局编辑与键位表已在真机上屏**——选中、拖拽、改大小、删除、新增并按下发出绑的那颗键，
以及 `已新增自定义按钮 …` / `布局已存盘：…` 那两行，都是上面 `ff56b154` 的原文，不再只是「过了编译门」。
一处没解释的现象留在这里，不当已完成：`0.7.5.8-t27` 那轮开机时存档里已经躺着一颗 `cu-891d60`「F7」，
位置在右列偏上，比当轮「＋新增」早几分钟；上一轮看到的却是「自定义」在别处。清档重测（恢复布局之后从零建）
没有再复现，所以按「数据来历没查清」记，而不是「已排除」。

### 验证口径

```bash
cd src-tauri
cargo test --offline --lib android_input   # 21 个测试，桌面就能跑（事件布局 cfg 只在 64 位断言）
cargo check --offline --target aarch64-linux-android --lib
cargo check --offline --target armv7-linux-androideabi --lib   # 32 位那遍才是真门
cd gen/android && ./gradlew --offline :app:compileArm64ReleaseKotlin   # 布局编辑与键位表在 Kotlin 侧
```

把语义放在 Rust 正是为了让 `cargo test` 覆盖得到：桌面 `cargo check` 默认根本不编译
`cfg(target_os = "android")`，所以事件构造、映射折算、目录 JSON 这些纯逻辑必须能在桌面上测。
真机那一轮的判据也写死在这里：屏幕上有帧、按键有反应、挖得掉方块、打字进得去，
并且 logcat 里 `aurora-input` 打出「窗口 ID / 窗口尺寸 / 光标 / 按住槽位 / 改过的键位数 / 灵敏度」
那行诊断，才算这一层成立。

## 性能这一关：第一帧之后「非常卡」的三笔账

主菜单和方块都上屏之后，真机反馈是「游玩非常卡」。这一节把卡的来源分成三笔，每一笔都留了现场。

### 第一笔：`-Xint` 是设备上残留的属性，不是代码默认

```
$ adb shell getprop debug.aurora.jvmopts
-XX:TieredStopAtLevel=1
```

`grep -n Xint src-tauri/src/android_boot.rs` 只有注释里没有实参，也就是说解释执行这件事
从 test18 之后一直靠 `debug.aurora.jvmopts` 这条注入口挂在**测试机**上。游戏里那行
`Java VM Version: OpenJDK 64-Bit Server VM (interpreted mode), Termux` 因此不是运行层的问题，
是我们自己留的配置。整个 JVM 在解释执行，慢是必然的——但这也意味着「把 JIT 打开」是这条线上
收益最大也最危险的一步，危险的部分见第三笔。

### 第二笔：`options.txt` 是桌面默认值，其中一条能把帧率直接钉到 10

启动器过去完全不管这份文件。26.4 的键名与取值格式全部从
`client-26.4.1.jar` 的 `net/minecraft/client/Options.class` 里核过：

- 读侧 `OPTION_SPLITTER = Splitter.on(':').limit(2)`（`<clinit>` 里是 `bipush 58` 即 `':'`、
  `iconst_2` 再 `Splitter.limit`），所以一行是 `键:值`，值里再出现冒号整体算值。
- 写侧的值走 `OptionInstance.codec().encodeStart(JsonOps.INSTANCE, get())`，布尔就是 `true`/`false`。
- 枚举存的是各自 codec 里的序列化名而不是常量名：`CloudStatus.OFF` 的字面量就是
  `false`（`FAST`→`fast`、`FANCY`→`true`），`GraphicsPreset.FAST`→`fast`。
- `particles` 用的是 `ParticleStatus.LEGACY_CODEC`（构造点 `getstatic LEGACY_CODEC`），
  按 `id` 存，`MINIMAL.id == 2`，所以是 `particles:2`。

真正值钱的是 `com/mojang/blaze3d/platform/FramerateLimitTracker`。它的
`getFramerateLimit()` 是对 `getThrottleReason()` 的 `tableswitch { 0 to 4 }`，各档上限是
`ICONIFIED_WINDOW_LIMIT=10`、`LONG_AFK_LIMIT=10`、`AFK_LIMIT=min(framerateLimit,30)`、
`OUT_OF_LEVEL_MENU_LIMIT=60`（`isHeavilyThrottled()` 只对 `WINDOW_ICONIFIED` 与 `LONG_AFK`
返回真，正是那两个 10 的档位），阈值是 `60000` 与 `600000` 毫秒：

```
38: invokestatic  // Util.getMillis:()J
42: getfield      // Field latestInputTime:J
48: ldc2_w  #93   // long 600000l     → LONG_AFK
60: ldc2_w  #98   // long 60000l      → SHORT_AFK
```

而 `inactivityFpsLimit` 的默认值是 `AFK`（`Options` 构造里
`getstatic InactivityFpsLimit.AFK` 是那个默认实参）。也就是说：**手机上一分钟不摸屏幕，游戏自己
就把帧率上限压到 30，十分钟压到 10**。盯着屏幕看两秒就变幻灯片，是这一条而不是显卡。
`latestInputTime` 由 `KeyboardHandler.keyPress()` 与 `MouseHandler.onButton()` /
`onScroll()` / `handleAccumulatedMovement()` 调的 `onInputReceived()` 刷新，注入的事件确实走得到
这些入口；但只要测试期间手离开屏幕就照样中招。

所以 `android_boot.rs` 现在在建 VM 之前把一份低负载预设写进 `<game>/options.txt`：
`inactivityFpsLimit:minimized` 只保留「窗口真的最小化」才节流，其余是视野 2 区块、
不渲染云、关 AO / 实体阴影 / 暗角 / 改进雾 / 改进透明 / 树叶裁剪、mipmap 与各向异性归零、
粒子 `minimal`、关垂直同步。落盘规则是覆盖只发生一次（`<game>/aurora-lowload.stamp` 作标记），
之后玩家在视频设置里改的东西不再被抹平；`debug.aurora.lowload` 留了 `0` / `force` / `restore`
三个口做 A/B。`restore` 不是可选项而是必需项：这份 `options.txt` 在 app 内部目录，adb 读不到
（`shell:ext_data_rw 660`，test17 实测），所以「关掉预设」这一侧没法从外面把文件改回去——
第一次动它之前先存 `<game>/options.txt.aurora-bak`（**只存一次**，第二次再动文件时不覆盖，
否则放回去的是上一轮已经改过的版本），`restore` 把它放回并清掉 stamp。`lowload_apply(game_dir, mode)`
把 mode 收成参数而不是直接读属性，也是因为读属性那段整个在 `cfg(android)` 里，宿主机测不到；
`lowload_backup_and_restore_round_trip` 就是在宿主机上跑这个往返的。
合并逻辑是纯函数，宿主机五个用例直接测：全新目录写满、玩家值不动、覆盖只动预设键、
第二轮不再覆盖。

### 第三笔：C1 那一轮崩的其实是 safepoint 轮询，而目击者把它读成了死局

test15/16/17 的默认分层编译崩溃（`si_addr=0xc`，pc 落在无名 `rwxp` 映射里）是另一件事；
把分层关掉只留 C1 之后，游戏能跑到 4.7 秒、打出 `Setting user: Player` 和 SDL / Vulkan 横幅，
然后死在一个新位置：

```
[aurora-crash] 第 1/8 次 signal 11 (SIGSEGV) tid=20863 comm=SDLThread si_addr=0x7c1605d000
[aurora-crash] x8..x15: 0x7c1605d000 0x5 …  （x8 与 si_addr 完全相等）
[aurora-crash] si_addr 0x7c1605d000 -> <无名映射> +0x0x0[0x7c1605d000-0x7c1605e000 ---p 4Ki]
[aurora-crash] 指令 @0x786b4433d0 = 0x54001102 0x93407c22 0xd37ef442 0x91004042
               0xb8626802 0xd37df042 0xaa1f03e3 0xf9401b88 0xb940011f 0…
```

`f9401b88` = `ldr x8, [x28, #48]`，`b940011f` = `ldr wzr, [x8]`，而 aarch64 上 `x28` 就是 HotSpot
的线程寄存器（这里 `x28=0xb400007996…`，正是 Android Scudo 分配器给 `JavaThread` 打的那个前缀）。
「从线程取一个指针再空读它」就是 safepoint 轮询的标准形状；崩的那一页是 `---p 4Ki`，
即轮询页当时就是不可读的。换句话说：**这发 SIGSEGV 本来是设计好的、应当由 JVM 自己兜住的一次轮询**。

问题出在目击者的判据上。`chain()` 把信号交回原 handler 之后，只看「调用返回了没有」：

```rust
f(sig, info, uctx);
// 旧判据：返回了 = 它没接管
```

可轮询恢复恰恰是**改现场里的 pc 再返回**——它不改控制流走向，返回是正常结局。旧代码于是把一次
可恢复的轮询判成死局，恢复默认动作、`raise` 补一发，最后 `_exit(139)`。也就是说，test15 之后
所有「JIT 一开就崩」的结论里，C1 那一轮可能不是 JVM 崩的，是我们杀的。现在 `chain()` 比对
交回前后的 pc：挪走了就记一行「它自己恢复的，返回执行」并放行，没挪才算没接管。
`RECOVERED` 与 `EVENTS` 分开计数，因为隐式空检查与轮询本来就要主动撞信号，混在一起会把真正
那份现场挤掉。

判据写死在这里，方便下一轮直接对着看：pc 挪走并且游戏活过 4.7 秒 → 这条路是通的，JIT 可以开；
pc 没挪、崩点还是同一个 `---p` 页 → 轮询页真的没被 JVM 认下，那才是 JVM 侧的问题。

### 三轮 JIT 对照：修好目击者之后，E / F / G 各只改一个变量

round E 把属性清空（`setprop debug.aurora.jvmopts ''`），装的正是带新判据的 0.7.5.5。
目击者这一轮的账目先说清楚——它证明上一节那个判断是对的：

```
把 pc 从 … 挪到 …（第 N 次改现场）——它自己恢复的，返回执行   → 37 行
返回且 pc 一字未改，才算没接管这发信号                      → 0 行
Zygote: Process N exited cleanly (139)                       → 0 次（round D 是 22 次）
```

`cleanly (139)` 归零就是「不再自杀」的直接证据：round D 那 22 次全是我们 `_exit` 掉的，
所以「C1 一开就崩」从来没有被公平测过。E 轮游戏也确实往前走了一大截，走到了以前没走到的地方：

```
[00:37:24] [Render thread/INFO]: Setting user: Player
[00:37:24] [Render thread/INFO]: Backend library: LWJGL version 3.4.3+4
[00:37:24] [Render thread/INFO]: Created window using SDL video driver: android
[00:37:24] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla
08:37:25.107 E/libsigchain: reverting to SIG_DFL handler for signal 11, ucontext 0x7bf6fb8e20
08:37:25.223 I/Zygote: Process 28417 exited due to signal 11 (Segmentation fault)
```

但**一帧都没上屏**。那一时刻的截图上只有我们自己的覆盖层——`1..9 滚+ 滚- 面板 操作 隐藏`、
`飞行 潜行 跳跃 疾跑 放置 破坏 暂停 背包 指令 聊天 视角 F3 丢弃`，游戏区域全黑，状态行写着
`注入层就绪（同一份 SDL3），windowID=0（还没找到窗口），窗口=0x0`。所以 E 轮的结论只能是
「走到建窗口，死在真段错误」，不能写成「能玩了」。

顺带记一条测量口径的坑：`dumpsys gfxinfo com.aurora.launcher` 这一轮报的是
`Total frames rendered` 6 秒涨 417，看着像 69 fps，可它在 SurfaceFlinger 里对应的层是
`VRI-com.aurora.launcher/…MainActivity`——**应用自己那层 UI**，游戏层压根不在表里。
拿这个数说「游戏 69 帧」是假话，帧率必须等游戏层出现或者读 F3 才算。

round F 单变量换 `-XX:TieredStopAtLevel=1`，注入是真生效的（不是被 `ignore_unrecognized=1`
静默丢掉）：

```
[aurora-boot] 属性注入 JVM 参数：-XX:TieredStopAtLevel=1
[aurora-boot] 运行时回执：java.vm.info=mixed mode, emulated-client name=OpenJDK 64-Bit Server VM
```

200 秒里 22 次 `Setting user` / `Created window` / `Reloading ResourceManager`，22 次
`exited due to signal 11`，`cleanly (139)` 仍是 0。round G 再单变量换 `-XX:-UseCompressedOops`
（动机是现场里 `x28=0xb400007996e6f000` 这种带 Scudo 标签的堆指针，以及 `x22=0x785b23bb3f`
这个不满 8 字节对齐的怪值），30 秒内 3 次同样的段错误——假设被否。

三轮合起来的判断：**崩的是 VM，不是我们**。任何开 JIT 的组合都死在建窗口之后，崩点是生成代码里
一条取数指令（`ldr w12, [x15, #12]`，`si_addr=0xc`），而唯一验证过真能出帧的仍是 `-Xint`。
所以 0.7.5.6 起把默认档写进代码，而不是留在设备属性里：

```rust
const ANDROID_JIT_DEFAULT: &str = "-Xint";
fn jit_options(property: &str) -> (&str, &'static str) {
    match property {
        "" => (ANDROID_JIT_DEFAULT, "内置默认"),
        "none" => ("", "属性=none"),
        other => (other, "属性"),
    }
}
```

`none` 这个哨兵是特意留的：round E 那种「什么都不注入、走 VM 默认分层编译」的对照轮，
在属性为空就等于 `-Xint` 之后就只能靠它做出来。判断逻辑抽成纯函数是为了能在宿主机上测
（`jit_default_covers_an_empty_property`），因为真正调用的那一段整个是 `cfg(android)`。

同一版还把目击者自己那 300 多次同步 logcat 写入限量了：`chain()` 原来每交回一发信号就无条件
打一行「交回原 handler 0x…」，而一轮启动有 300 多发可恢复的轮询与隐式空检查，等于把取证成本
压在游戏线程的信号处理里——我们正在查「非常卡」，不该自己再往里加。现在按 `CHATTER_CAP = 12`
限量，`第 N/EVENTS_CAP` 那份全量现场照旧。

## perf1 真机：第一次真的玩到了，卡顿这笔账因此落到 JIT 上

round E/F/G 把「开 JIT 能不能活」判完之后，perf1（0.7.5.5-perf1，装机记录
`C:\aurora-android\deploy-perf1.log` 09:06）第一次把「解释模式到底能不能玩」这件事做成了事实：
**设备上一个属性都没设**，全新启动就走完了以前只到得了的那条线再往后。

```
Created window using SDL video driver: android      → 有
Reloading ResourceManager: vanilla, vanilla         → 有
Starting integrated minecraft server                → 有
Preparing spawn area                                → 有
（屏上）加载地形中 → 第一人称世界                     → 有，见 shots-h/w1..w3.png
60 秒轮询里 exited due to signal 11                   → 0 次
```

`-Xint` 这一次是不是真的生效，不看属性回读，看屏幕：F3 的 `Performance Impactors` 那一行原样写着
`JIT: Off`。这是比 logcat 更硬的证据——属性口在 0.7.5.5 之前一直是「设备说了算」，而这一轮设备上
根本没有那条属性，能钉死档位的只有内置默认值，而 `JIT: Off` 正是它的回执。

同屏读到的数（`shots-h/f3.png`、放大裁切件 `shots-h/crop1.png`，2608x1200 的小字必须先
crop+resize 才读得清）：

```
7 fps T: 120 (mailbox) @120Hz
Server: Integrated @ 100.9/50.0 ms
Performance Impactors: JIT: Off
Memory Used 34% 376/1536MiB
System Spec: Java 25.0.1 / Display: 2608x1200 (QUALCOMM) / Window: 2608x1200 (1.00x pixel density)
             Adreno (TM) 840 (GPU) / Vulkan 1.4.295 Qualcomm Technologies Inc. Adreno Vulkan Driver
Minecraft 26.4.1 (26.4.1/vanilla)
```

于是「非常卡」这句话有了第一个可核对的分量：**画质这条已经没有可砍的了**。手机预设
`LOWLOAD_OPTIONS` 写进去的 20 项里，`renderDistance` 与 `simulationDistance` 都是 2、
`graphicsPreset=fast`、云 / AO / 实体阴影 / 雾 / 透明度 / 树叶全关、mipmap 0、各向异性 0、
`biomeBlendRadius 0`、粒子 min、vsync off、`inactivityFpsLimit=minimized`——见底了仍是 7 fps，
而 `Server: Integrated @ 100.9/50.0 ms` 说明卡的不只是画，连积分服务端的一 tick 都吃到 100 ms。
剩下的量级差只能来自 `JIT: Off` 这一条：解释执行没有几十倍的余量可以砍，只有量级差可以填。
所以性能这条线的终点仍然接在上面那个没定位的 SIGSEGV 上，而不是接在渲染选项上。

本轮 logcat 没有整份存档（截图是按 `shots-h/<步骤>.png` 落的），所以推进链引用的是当轮屏幕与
现场读到的行，帧率一律以 F3 为准。判据不变：没有 `dumpsys gfxinfo` 的事——上一轮已经写明它统计的是
`VRI-com.aurora.launcher/…MainActivity` 那一层，应用 UI 帧，不是游戏帧。

### 背包 = E：一次「屏上写了、按下去没反应」其实是持久化覆盖

用户口径是「背包=e」。代码里 `ACTIONS` 的默认绑定从来就是 `Binding::Key(sc::E)`
（`sc::E = 8`，就是 SDL_SCANCODE_E），`KEY_OPTIONS` 与 `binding_name` 也都返回 `"E"`，
所以桌面用例看不出任何问题。真机上的原因是另一条链：
`restoreKeymap()` 会无条件把 SharedPreferences 里存过的改绑重新下发，而这台设备上恰好存着
一条 **背包 → T** 的旧覆盖，`T` 同时是「聊天」的默认键——两颗键撞在一起，游戏侧收到的就是聊天那条。

清掉覆盖的过程是有回执的，面板上先看到 `背包 · 现在=T`，选中 `E` 触发 `nativeSetBinding`，
因为新值等于 Rust 侧默认值，Rust 就把这条从覆盖表里**删掉**，状态行于是从

```
改过的键=1   →   改过的键=0
日志：映射 背包 → E
```

这条 bug 的教训不是「默认值写错了」，而是**持久化覆盖能安静地把默认值盖掉，而屏上不显示它到底发了哪个键**。
所以同一轮把显示口径补齐：`AuroraInputOverlay` 的每颗键帽右上角印出这颗实际发送的键
（`背包 E`、`丢弃 Q`、`调试屏 F3`、`视角 F5`、`聊天 T`、`指令 /`、`回车 ⏎`，鼠标则是 `鼠标左键` → 角标 `左键`），
名字取自 `nativeActionCatalog()`，读不到目录时 `bindNames` 留空、只写中文名，**不瞎猜一个键**。
有角标时主字上让半格（`-hint.textSize * 0.35f`），否则两颗字在中间叠成一团。
口径由 `android_input.rs` 的 `interface_chips_show_the_key_the_game_actually_uses` 钉住：
八个界面动作的默认绑定和 `binding_name` 的显示串一起断言，`forward/back/left/right` 必须落在键盘上。
角标这条随 perf2 出包，**尚未在真机游戏里看过**（perf2 只装到了模拟器，见下一节）。

### 崩溃链这条路判完了：目击者不是凶手

上一节立的假设是「E/F/G 三轮开 JIT 全是在装了目击者的情况下崩的，可能是我们的链让
libsigchain 把 signal 11 改回默认处置」。这个假设**用已有日志就能否掉**，不必等新包：

```
round E 现场：[aurora-crash] 原 handler 0x… 把 pc 从 0x… 挪到 0x…（第 1 次改现场）——它自己恢复的，返回执行
              …同一条到「第 5 次」还在出现
```

也就是说 HotSpot 的隐式空检查**确实走通了我们挂在最外面的那条链**并成功恢复；如果目击者把可恢复
信号变成致命，第一条就该死。真正要命那一发的回溯长这样（round F，`reverting to SIG_DFL` 之后 8 ms）：

```
E/libsigchain: reverting to SIG_DFL handler for signal 11, ucontext 0x7bf8d6be20
E/libsigchain:   #00 pc 000067a0  /apex/com.android.art/lib64/libsigchain.so (LogStack()+208)
E/libsigchain:   #01 pc 000070cc  /apex/com.android.art/lib64/libsigchain.so (art::SignalChain::Handler+1200)
E/libsigchain:   #02 pc 00000874  [vdso] (+0)
E/libsigchain:   #03 pc 00b22d94  (+0) (BuildId:)          ← 没有库名、没有 BuildId
```

`#02 [vdso]` 是内核发出的信号蹦床，`#03` 那条**连映射名都没有**——它落在一段匿名可执行映射里，
即 HotSpot 的 code cache。而 `reverting to SIG_DFL` 这句是 libsigchain 走完链上所有 handler
之后「没人认领」才打的，所以它是**结果不是原因**。round G 的 `#03 pc 00034608 (+0)` 是同一形状、
不同地址。结论：崩在编出来的代码里，HotSpot 自己认定那不是你注册过的可恢复点。

顺带把 round D 那一发的形状记下来，别和这轮混：jit-d 的栈里 `#04` 是 `base.apk (+0)`，
下面接 `libc raise` 与 `SignalChain::Handler`——那是目击者自己 `raise` 出去的路径，
所以 `exited cleanly (139)` 归零（round D 22 次 → E/F/G 全 0）也确实是「不再自杀」的证据。

A/B 开关仍然加了（`android_crash_witness.rs::witness_disabled`，属性
`debug.aurora.witness` 取 `0/off/none/false` 时一个处理函数都不装，空值仍是装），
理由不是它还待验证，而是**它让下一轮能把「现场取自哪里」这件事彻底摘干净**：
不装目击者时 `signal 11` 全部交回原处，Zygote 那条就是唯一读数。

### 下一轮的单变量清单（不用重新出包）

`debug.aurora.jvmopts` 接受任意串（`split_whitespace` 逐条进 `JavaVMOption`），所以剩下的假设
全部可以用属性做，一轮一个：

| 变量 | 值 | 针对什么 |
| --- | --- | --- |
| 分支保护 | `-XX:-UseBranchProtection` | 那台 CPU 带 PAC/BTI；编出来的代码里若有 `paciasp`/`bti c` 而密钥不是 HotSpot 自己那套，崩点正好是「取指处、匿名映射」 |
| 隐式空检查 | `-XX:-ImplicitNullChecks` | 现场里那条崩形如 `ldr w12, [x15, #12]` / `si_addr=0xc`，正是「不测空直接取字段」的形状；关掉它换成显式测空，若不再死就锁定在这一处 |
| 只编译纯数学 | `-XX:TieredStopAtLevel=1 -XX:+UnlockDiagnosticVMOptions -XX:CompileCommand=compileonly,net.minecraft.util.Mth.*` | 若崩点是「编译量大就撞上」，那把可编译面收窄到无 native 交互的类，应该既能活又比 `-Xint` 快 |
| 目击者 | `debug.aurora.witness=0` | 已判完，留作对照组 |

`-XX:+IgnoreUnrecognizedVMOptions` 早就开着，认不下的参数是**静默丢弃**的，所以每一轮都必须同时看
`java.vm.info` 的回执，别把「没报错」当成「生效了」。

### 虚拟机这一层能测什么、不能测什么

按「先虚拟再真机」的要求摸了一遍 MuMu Player 12：`MuMuManager.exe` 的实例号是 **1**（不是 0），
`control -v 1 launch` + `hide_window` 起得来，Android 12，`ro.product.cpu.abilist =
x86_64,arm64-v8a,x86,armeabi-v7a,armeabi`（所以 arm64 包能靠转译装上），adb 在宿主
`127.0.0.1:16416`。perf2 在这台上**安装成功**，两道 APK 本地闸门全过：

```
cache /c/aurora-android/devlibs-arm64：8 只都是 ELF64，与 arm64-v8a 一致
OK  libSDL3.so：63 个图形符号全在真机上（共 8 个库）
OK  libaurora_launcher_lib.so：25 个图形符号全在真机上（共 8 个库）
=== 闸门结论：全部通过 ===
```

但闸门 1（从目标机重拉 `/system/lib64` 基线）在这种机器上**不适用**，也不该硬跑：它的 CPU 是
x86_64，`/system/lib64` 里没有 arm64 的 `libEGL.so`。跑之前先把手机那份缓存整目录备份成
`devlibs-arm64.bak-0758-phone`，事后逐颗验 `e_machine` 确认基线没被覆盖。

两条踩坑记录值得留字：

- 闸门一度报 `WRONG-ABI libEGL.so 是 读不到`，看着像缓存坏了。真实原因是同一批命令里为了
  `adb exec-out screencap -p /sdcard/...` 而 `export MSYS_NO_PATHCONV=1`，于是
  Windows 版的 `llvm-readelf.exe` 收到的是 `/c/aurora-android/...`，报
  `No such file or directory`，脚本把「读不到」如实当成 ABI 不符。**关掉这个变量重跑就全绿**。
  同一类坑还会让 `adb pull` 写到 `F:/softmove/…/Git/156/sdcard/…`：要装 APK / 拉文件时用
  Windows 风格路径，别让 MSYS 转换和 `MSYS_NO_PATHCONV` 混用。
- 手边这台 `M2006C3LC`（`dandelion`）的 `abilist` 是 `armeabi-v7a,armeabi`，**纯 32 位用户态**，
  arm64 包装机都装不进去；它的 CPU 也没有 PAC。所以它既不能跑 perf 包，也回答不了分支保护那条假设。

综合下来虚拟机的边界很清楚：它能验「包能不能装、闸门过不过、应用层界面」（这些今天都过了），
**回答不了任何 JIT 问题**——arm64 的 JIT 产物在那台上是转译执行的，崩不崩都不代表真机；
而且它是全新安装，没有实例、没有账号，进不了游戏。所以上面那张清单仍然只能等那台
Adreno 840 回来跑，`C:\aurora-android\scratch\roundH.sh <jvmopts> <witness>` 已经按
「一轮一个变量 + 属性回读 + 目击者那行自证」写好了。

## 根因收口：posix_spawn 把父进程的 SIGSEGV 处置打回默认

round E/F/G 那句「崩的是 VM，不是我们」只对了一半。致死那一发的**前因**在同一份日志里往上翻
三十行就能看到（`C:\aurora-android\tier-g1-tiered.log`，14:06:53.767）：

```
E/libsigchain(14016): Setting SIGSEGV to SIG_DFL
E/libsigchain(14016):   #01 pc 0000737c  libsigchain.so (sigaction+220)
E/libsigchain(14016):   #02 pc 00004d64  /data/data/com.aurora.launcher/android-runtime/jre25-aarch64/libs/libandroid-spawn.so (+0)
E/libsigchain(14016):   #03 pc 00014ef8  .../libjava.so (+0)
E/libsigchain(14016):   #04 pc 00014a38  .../libjava.so (Java_java_lang_ProcessImpl_forkAndExec+1320)
I/RustStdoutStderr(10921): INFO: Looking for library 'flite'      ← 同一毫秒，JNA 在探发音库
```

链路是：JNA 加载 `libflite.so` 时要给它补可执行位，于是 `Runtime.exec` → JDK 的 spawn 走
`libandroid-spawn.so`，而 bionic 的 `posix_spawn` 是 **vfork 语义**——`exec` 之前那段时间父子共用
同一张信号表，子进程把 SIGSEGV 设成 `SIG_DFL` 改的就是**父进程**（10921）的处置。从那以后，一发
本来 HotSpot 会自己挪 pc 修掉的轮询缺页没人接（`reverting to SIG_DFL handler for signal 11`
就在 14:06:53.890，距那次改写 123 ms），`#03 pc 0085a71c (+0)` 落进 code cache，进程死在 signal 11。
`-Xint` 不发这类缺页，所以只有它能活——「一开 JIT 就死」这个占六轮的谜，谜底不在 JIT。

四个计数把这条链钉住（同一台 25102RKBEC，日志都在 `C:\aurora-android\`）：

| 轮 | 处置被改回默认 | 看守装回 | reverting | signal 11 退场 | 进世界 |
| --- | --- | --- | --- | --- | --- |
| tier-g1-tiered（默认分层） | 5 | 0 | 6 | 5 | 否 |
| tier-h2-nullchk（关隐式空检查） | 4 | 0 | 5 | 4 | 否 |
| world-f1（只编译 server/world） | 1 | 0 | 0 | 0 | 是 |
| sw-s1（仍走 posix_spawn + 看守开） | 1 | 1 | 0 | 0 | 是 |
| default-round（内置 `FORK`） | 0 | 0 | 0 | 0 | 是 |

`sw-s1` 那一行是第二道防线自证：14:41:45.852 改写、14:41:45.865 就修回来，隔 13 ms，同一个 10 ms
轮询周期——`[aurora-crash] 信号看守：sig 11 的处置被改成 0x0，已按装机那份装回（第 1 次）`。
`world-f1` 说明改写本身不是必然致死，得撞上那一发缺页；所以两道都要：**不改写 + 改写也守回来**。

两道修的落点：

- 预防——`src-tauri/src/android_boot.rs:246` 把 `-Djdk.lang.Process.launchMechanism=FORK` 作为
  内置 `JavaVMOption` 塞进去（真 fork 的子进程改处置碰不到父进程）。装完 `libandroid-spawn.so`
  在这份包里再没被加载过：default-round 里它的出现次数是 **0**。
- 修复——`src-tauri/src/android_crash_witness.rs:506` 的 `aurora-sigwatch` 线程，10 ms 查一次
  SIGSEGV/SIGBUS 的当前处置，只有从「装机那份」变成 `SIG_DFL`/`SIG_IGN` 才按 `ARM_ACT` 装回，
  封顶 `REARM_CAP = 16` 次（怕和 VM 退场抢处置），`debug.aurora.sigwatch=0` 关掉。

## 出厂档因此换回分层编译：`-Xint` 退役

`ANDROID_JIT_DEFAULT` 从 `"-Xint"` 改成空串（`src-tauri/src/android_boot.rs:1341`），也就是
属性为空时**什么都不注入、走 HotSpot 默认的分层编译**；`none` 那个哨兵留着，现在和空串同一件事。
上一节写的那条 `-Xint` 出厂档（0.7.5.6）就此作废，历史段落在原文里保留没删。

判据不是日志条数，是屏幕。设备上五个 `debug.aurora.*` 全空的常规启动（唯一设的是自动化用的
`debug.aurora.inproc=1`）：

```
[aurora-boot] 运行时回执：java.vm.info=mixed mode name=OpenJDK 64-Bit Server VM
== 结论 档位=mixed mode 重置=0 装回=0 交回默认=0 退场=0 界面开=4 界面关=4
```

F3 同屏读数（`shots-def/d-f3.png`，多轮 4 张取到的）：

```
64 fps T: 120 (mailbox) @120Hz
Server: Integrated @ 6.6/50.0 ms
```

对照 perf1 那轮的 `-Xint`：`7 fps` / `Server: Integrated @ 100.9/50.0 ms` / `JIT: Off`。四轮
合起来是 `65 / 59 / 64 / 60 fps`、`6.2 / 6.6 / 5.5 / 7.0 ms`。**「非常卡」这笔账到这里算是还掉了**
——`T: 120 (mailbox) @120Hz` 仍是同步模式与刷新率，不是帧率，读数以 F3 第一行为准这条口径没变。
（再往下把垫片每帧刷日志那笔开销去掉之后是 **79 fps / 5.1 ms**，见后一节。）

## 开合成台/背包时浮层自动切指针

`Mode.PLAY` 里一次点击是「拖镜头」（`lookId` 分支），虚拟光标还停在 (0,0)，所以菜单点不动；
`Mode.POINTER` 才是绝对定位 + 左键 + 双指滚轮。要自动切，得有个「界面开了」的信号。

信号来自 SDL 而不是 MC：`MouseHandler.grabMouse` 在开界面时释放鼠标，Rust 侧把两个查询位打包成
一个 jint 给浮层（`src-tauri/src/android_input.rs:1240` `nativeWindowGrab`，
`SdlMinecraftActivity.kt:83`）：

| 位 | 含义 |
| --- | --- |
| 1 | 拿到了游戏窗口 |
| 2 / 4 | `SDL_GetWindowMouseGrab` / `SDL_GetWindowRelativeMouseMode` 这两个符号解析到了 |
| 8 / 16 | 对应查询当前为真 |

这台设备上真起作用的是 **16**（relative mode），bit 8 一直是 0——所以判据是两者**取或**，只看
`SDL_GetWindowMouseGrab` 会永远判不出开界面。浮层每 `STATE_MS = 500 ms` 读一次
（`AuroraInputOverlay.kt:265` `followGui()`），抓到 = 游戏里，放开 = 界面开。

起步校准这条是必须的，不是可选项：第一次装这个包时浮层还停在 PLAY，菜单点不动，脚本连进世界都做不到
（第一轮就是这么失败的）。规则是**没在这台设备上见过「抓着」之前先落在指针模式**，让菜单先点得动，
见到第一次抓取再交回自动跟随：

```
01-01 15:18:44.119 I/aurora-input: 还没见过这台设备抓鼠标，先切指针模式让菜单点得动（位=0x7）
01-01 15:19:19.642 I/aurora-input: 第一次看到窗口抓鼠标（位=0x17），界面自动切指针开始生效
01-01 15:19:48.151 I/aurora-input: 界面开（抓鼠标位=0x7，可用=true，跟随=自动）
01-01 15:19:53.155 I/aurora-input: 界面关（抓鼠标位=0x17，可用=true，跟随=自动）
```

四对开合（E 开背包 / ESC 关）都按这个形状出现，截图 `shots-def/d-gui.png` 里是合成台九格、
右上角标「指针」，`d-back.png` 回到「操作」。角标手动点一下会置 `autoFollowGui=false` 脱离自动，
避免玩家刚按下「操作」又被界面事件抢回去。

**一处误判与它的修法**：通知栏让窗口短暂失焦时 MC 也会放开相对模式，那不是玩家开了界面——

```
01-01 15:21:37.701 D/FocusPlugin: onNotificationPosted ...
01-01 15:21:37.702 I/aurora-input: 界面开（抓鼠标位=0x7，可用=true，跟随=自动）   ← 隔 1 ms
```

这一台的通知是持续在发的（`com.byyoung.setting` 一轮里 210 条），摇杆因此会白闪一秒。修法是在
`followGui()` 里加 `if (!hasWindowFocus()) return`（`AuroraInputOverlay.kt:279`）：没焦点时这个信号
不作数，等焦点回来再判，最坏延迟一个 500 ms 轮询周期。下一轮真机复跑（`quiet-round.out`）里
`界面开` 两次，距最近一条通知分别 0.894 s 与 0.423 s，**没有再出现贴脸误开**，而 E → ESC 那对开合
照旧（`shots-quiet/q-gui.png` 角标「指针」、`q-back.png` 回到「操作」）。

同一轮还澄清了一件事：**F3 调试屏不算界面**——按 F3 的那 23 秒里 `抓鼠标` 位一直是 0x17，浮层没切走，
所以盯着帧率玩不会突然失去摇杆。

## 还有一笔没算的开销：垫片每帧刷日志（已改，已验）

`libaurora_vk_surface` 的 `flatten()` 原本每次调用都打「KHR 原始 / 不需要改写」，而它在渲染线程上
被调。boot-pointer 那轮实测：稳定游玩时约 **128 行/秒**，占整份 logcat 的 18%（23,783 / 129,881）。
`scripts/vk-surface-pack.sh` 里现在按 `static int budget = 6` 只在头六次说话，垫片重出为
11,152 B、9 颗 `vk*` 导出、闸门自检通过。

同一台机重跑一轮（`C:\aurora-android\quiet-round.out`，日志 `quiet-round.log`）：

```
-- 垫片：真 loader = libvulkan.so  启动期 KHR 行=12
-- 稳态 23 秒：aurora-vksurf 增加 0 行，logcat 总行数增加 12,979（上一轮同窗口约 2,900 / 3,000）
== 结论 档位=mixed mode 重置=0 退场=0 全程 vksurf=13 总行=107,360 界面开=2 界面关=2
```

启动期一共 12 行（6 次调用 × 2 行）、之后整轮 13 行，也就是进世界后**一句不说**；我们自己的日志
占比从 18% 掉到 0.8%（稳态窗口 125 / 15,214 行，剩下的是这台 MIUI 自己的 `FPS-BOOST` /
`qdgralloc` / `BufferQueueProducer`）。F3 同屏读数因此变成 **79 fps / `Server: Integrated @ 5.1/50.0 ms`**
（`shots-quiet/q-f3.png`），比上一版同样条件下的 64 fps / 6.6 ms 再高一档——**少往渲染线程塞
`__android_log_print` 这件事本身就是性能**。

## 加载器实例（Fabric / Forge / NeoForge / OptiFine）在安卓上缺哪几块

安卓这条线以前只带 `arguments.game`，**`arguments.jvm` 整条丢掉**，症状是「Knot 起来了但找不到
游戏」「BootstrapLauncher 抛 `ResolutionException`」——看着像 classpath 算错了，其实是一个 JVM
参数都没下发。现在 `AndroidPlan.jvm_args` 把合并后版本 JSON 的 `arguments.jvm` 按 `os.name=linux`
过一遍规则、填完占位符，交给 `android_jvm_args()` 折成进程内 JVM 吃得下的形状，再由
`android_boot.rs` 接在 `vm_opts` 最前面（HotSpot 对重复的 `-D`/`-X` 取后者，所以
`-Duser.dir`、`-XX:ErrorFile`、`launchMechanism=FORK` 和 `debug.aurora.jvmopts` 仍然压得住加载器）。

三条有意的改写，都各自有出处：

- `-cp` / `-classpath` 整对丢掉：classpath 是 `URLClassLoader` 的事，launcher 旗标到了
  `JNI_CreateJavaVM` 这里只会被 `ignore_unrecognized` 静默吞掉。但 Fabric 的 Knot 会读
  `java.class.path`——`fabric-loader-0.20.1.jar` 里 771 个 class，只有
  `net/fabricmc/loader/impl/launch/knot/Knot.class` 的常量池命中这个串——所以补一条
  `-Djava.class.path=<冒号拼的那份>` 回去。
- `-Xmx` / `-Xms` 丢掉（连写和分写两种都挡）：手机上堆上限是启动器按这台机器的内存算的，
  版本 JSON 反过来抬高它换来的只是一次更好看的 OOM。
- JPMS 那批带值旗标（`-p`、`--module-path`、`--add-modules`、`--add-opens`、`--add-exports`、
  `--add-reads`、`--limit-modules`、`--upgrade-module-path`、`-javaagent`）一律折成 `=` 一条：
  桌面端它们是 argv 里的相邻两项，而一条 `JavaVMOption` 只装一个字符串，靠 HotSpot 去翻数组
  下一条不如自己拼好。**值里带空格的 `-D` 绝对不能按空白切**——Fabric 26.4 清单里就有
  `-DFabricMcEmu= net.minecraft.client.main.Main ` 这么一条。

四个加载器在这台机上的实测形状，按「能不能装」和「装上了能不能起」分开说：

| 加载器 | 26.4.1 有没有 | 安装要不要 Java | 版本 JSON 的 JVM 参数 | 安卓现状 |
| --- | --- | --- | --- | --- |
| Fabric（loader 0.20.1） | **有**，`meta.fabricmc.net/v2/versions/loader/26.4.1/0.20.1/profile/json` 回 200，`inheritsFrom=26.4.1`，mainClass `…knot.KnotClient` | **不要**：`install_fabric_profile` 直接落清单 + 7 个纯 Java 库，0 个 natives | 3 条，无 JPMS | 计划阶段已经带上；真机未验 |
| Forge | 本机原本只有 ≤1.20.1 那代（1.12.2 / 1.16.5 / 1.20.1 实测）；26.4.1 / 68.0.4 是后来在这台手机上装成并出过画面的 | **要**：官方安装器要跑 processors，APK 里 exec 不了 java | 1.16.5 是 13 条（`-cp ${classpath}` + `--add-exports`） | 26.4.1 已跑通；1.16.5 / 1.20.1 那两代是 GLFW 那一代，先要窗口层 |
| NeoForge | 同上（`maven.neoforged.net` 这台机现在连不上，HTTP 000） | 要 | 本机 `1.20.1-NeoForge_47.1.106.json` 实测 29 条：`-p` 后面七个 jar、`--add-modules ALL-MODULE-PATH`、两条 `--add-opens`、两条 `--add-exports`、`-DlegacyClassPath`、`-DignoreList`、`-DlibraryDirectory` | 同上 |
| OptiFine | **最新只到 26.3**（BMCLAPI `optifine/versionList` 511 条里 26.x 只有 26.1.2 / 26.2 / 26.3） | 要：`AuroraOptiFineDriver` 反射调 `optifine.Installer.doInstall` | — | 装不上；26.3 落在已经跑通的 SDL 那一代，卡的是安装器不是 glfw，26.2 及以前才另外卡在 glfw 闸门 |

所以顺序是：**Fabric 是「现在就有版本可装、装完就差真机一验」的加载器**（26.4.1 那一轮已经出过画面），
Forge / NeoForge / OptiFine 差两道——一道是安装器要 exec Java（这一道已经搬进进程内 JVM，
剩下的问题是 NeoForge 与 OptiFine 还没在这台手机上跑过各自的安装器），另一道是 26.2 及以前需要
bionic 版 `libglfw.so` 和一个能发桌面 GL 入口点的档位（见上面那节闸门）：桌面 GL 那一样由
`scripts/gl4es-pack.sh` 自编的 `libGL.so.1` 顶上了（走运行时组件包按需下载），窗口层那一样
2027-01-02 也编出来了，两样都只过了闸门，见下面那一节。
`-javaagent` 那条路（Fabric 某些版本、authlib-injector 一类）在 `JNI_CreateJavaVM` 下挂不挂得上
还没验过，所以计划里遇到它就明说，不假装能跑。

## test23 真机：Fabric 0.20.1 在手机上装上了，加载器的 JVM 参数也真的进了进程内 JVM

这轮是「连手机测 + 同步支持 fabric/forge/neoforge/optifine」的第一次实机回执，结论分两半：
**能装、参数进得去**是实测成立的；**没有画面**，所以按「屏幕上没画面就不算能用」这条，
Fabric 在安卓上仍然只能写成「装得上，起不来，缺两块」。

### 装：APK 里不 exec java 也装成了

新建实例 `2641-1798807062`（26.4.1 + Fabric loader 0.20.1），全程走真 UI，界面回执原文：

```
已安装 fabric 0.20.1，版本 fabric-loader-0.20.1-26.4.1
```

这条路本来就是为安卓修的——`install_inner` 在 `cfg!(target_os = "android")` 时直接
`return install_fabric_profile(...)`，只落清单 + profile 自己的 7 个纯 Java 库，0 个 natives，
所以不需要 Java。桌面端那条要 exec 安装器 processors 的路在 APK 里是走不了的。

### 起：16 条加载器 JVM 参数确实下发到了 `JNI_CreateJavaVM`

上一轮改的 `AndroidPlan.jvm_args` 在真机上第一次有了回执（`[aurora-boot]` 原文，截掉重复的两条）：

```
[aurora-boot] 加载器 JVM 参数 16 条：-Xss1M | -XX:+UnlockDiagnosticVMOptions | -XX:-UseBASE64Intrinsics
| -XX:StackShadowPages=32 | --enable-native-access=ALL-UNNAMED
| --add-exports=java.base/jdk.internal.misc=ALL-UNNAMED
| -Djava.library.path=…/game/natives/fabric-loader-0.20.1-26.4.1/java
| -Djna.tmpdir=… | -Dorg.lwjgl.system.SharedLibraryExtractPath=… | -Dio.netty.native.workdir=…
| -Dminecraft.launcher.brand=Aurora | -Dminecraft.launcher.version=0.7.5
| -DFabricMcEmu= net.minecraft.client.main.Main  | -Djava.class.path=…/26.4.1.jar:…asm…:…sponge-mixin…:…fabric-loader-0.20.1.jar
```

两个必须记下来的事实：

1. **原版实例不是空的**。16 条里 12 条来自 26.4.1 自己那份 JSON（`-Xss1M`、`StackShadowPages=32`、
   四个 `-D` 落盘目录、`--enable-native-access`…），Fabric 只再加 3 条 + 我们补的
   `-Djava.class.path`。之前代码注释里写的「原版实例是空的——Mojang 自己的 JSON 不写 jvm 参数」
   是错的，已按这条回执改掉。
2. **值里带空格的 `-D` 没被切开**：`-DFabricMcEmu= net.minecraft.client.main.Main ` 原样一条，
   这正是 `android_jvm_args` 不按空白切 token 的那条规则要保的东西。

### 但没有画面：闸门在原生层预检就判死了

```
[aurora-boot] 【进程内启动·原生层】包不完整：缺 libjnidispatch.so
              （…/game/natives/fabric-loader-0.20.1-26.4.1 里没有这颗）
[aurora-boot] 计划：mainClass net.fabricmc.loader.impl.launch.knot.KnotClient · 要求 Java 25
              · jar 8 条（缺 67）· natives 可解压 0 个（缺原生包 0）· 游戏参数 20 个 · 资源 已就绪
```

JVM 根本没起——`attempt` 在 `boot_android` 的十库预检里就返回了。往回倒，两根因都在启动器自己这边：

**① 缺 67 个库。** 安卓装加载器时没人下原版那批库：`ensure_vanilla` 只写版本 JSON + client jar，
`install_fabric_profile` 只下 profile 的 7 条，而进程内启动整条链**绕开了 `launch::prepare()`**
（`prepare` 一上来就是 `find_java` + 内置运行时，在 APK 里必死）。所以 classpath 只有
8 条：原版 jar + 5 个 asm + sponge-mixin + fabric-loader。缺的名单里有
`com.google.code.gson:gson:2.15.0`、`com.github.oshi:oshi-core-ffm:7.7.2`、`com.azure:azure-json:1.4.0`
这一堆——就算闸门放过去，Knot 也只会立刻 `NoClassDefFoundError`（这句是推断，闸门在此之前就返回了，
真机没能走到那一步）。

**② 组件包取不到，而报错把根因遮住了。** 真机看到的是最后那条：

```
[aurora-boot] 组件：取 aurora-natives-arm64-v8a.zip 失败：所有下载源都失败：
              https://gitee.com/xcqmtd/aurora-launcher/raw/aurora-launcher-android/…zip: 请求失败：HTTP 404
```

`fetch_first` 只留最后一条错，所以这句话把两件事混成了一件：拆仓后那两条「仓库副本」兜底早就是死链
（分支名变成了仓库名，而且这颗 zip 从来没进过仓——`git ls-files` 里那目录只有 JRE 索引 JSON），
而真正该报的是**第一条分发站在 45 s 整体超时里没下完**：就在这台手机上 `curl` 拉同一颗 zip，
4,554,198 B 用掉 120.001 s（`code=200 speed=37951B/s`），而客户端那 45 s 连一半都跑不到。

对照证据就在同一段日志里：同一个实例的 5404 个资源对象共 485,408,223 B，从 20:41:35 到 20:48:03
下完，**6 分 28 秒**——所以这台机的网络不差，慢的只有我们自己那台分发站。JRE 包那条早就用了
900 s 的慢源专用客户端（`http_client_long`），组件包和库这批却还在用共用的 45 s，这是纯粹的漏配。

### t24 落进代码的四处（截至写完这段话，还没在真机验过）

| 改动 | 位置 | 治的是哪条 |
| --- | --- | --- |
| `prefetch_missing_libraries()`：按合并后版本 JSON 把 rules 放行、磁盘上没有的库（含原版 jar）补下来，只补主 artifact，不碰带分类器的 natives jar | `launch.rs` | ① 缺 67 个库 |
| 安卓启动链改在补库之后再算计划，并用 `http_client_long(app, 600)` 跑补库 / JNA aar / 组件包 | `lib.rs:android_launch_in_process` | ①②，以及 45 s 掐断 4.5 MB 那条 |
| `fetch_first` 把**每个**候选的错都拼进消息，不再只留最后一条 | `loaders.rs` | 「所有下载源都失败」遮根因 |
| `android_natives_candidates` 只留分发站这一条活源；`INDEX_SOURCES` / `zip_urls` 指回拆仓后的安卓独立仓 `xcqm12/aurora-launcher-android` + `xcqmtd/aurora-launcher-android` 的 `main`，release 兜底也改到新仓的 `android-*` tag | `launch.rs` / `android_runtime.rs` | 死链兜底 |

`AndroidPlan.jvm_args` 那句被真机否掉的注释也跟着改了（原版 12 条）。

### 这一轮没算干净的几笔

1. **实例目录隔离的代价**：`libraries_root = game_dir/libraries`、`assets_root` 同理，所以每建一个
   实例都要重来一遍 67 个库 + 485 MB 资源。同一个 26.4.1 建三个实例就是三份。跨实例共享
   （至少共享 `objects/`）没做。
2. 一颗资源对象 `error decoding response body` 三次重试后仍失败，闸门放行、由游戏自己报错；
   同类串也在加载器页顶部当横幅出现过，没查到是截流还是解码。
3. **Forge / NeoForge 差的是安装器**，不是参数：官方安装器要跑 processors，APK 里 exec 不了 java——
   这一道后来搬进进程内 JVM 跑通了（Forge 26.4.1 / 68.0.4 的画面回执见那一节）。**OptiFine 官方
   版本列表最新只到 26.3**，而 26.3 落在已经跑通的 SDL 那一代上，卡它的是安装器不是 glfw；
   26.2 及以前才另外卡窗口层，那两样在 2027-01-02 有了产物（只过编译门，见下面
   「26.2 及以前那一代缺的两样」）。这三个的 JVM 参数折叠逻辑已经在同一条代码路径上等它们，
   「装得上」这一步 Forge 过了、NeoForge 与 OptiFine 还没过。
4. 十库预检无条件要 `libjnidispatch.so`，而 `prefetch_jna_native` 是按 classpath 里有没有 jna 决定取不取
   ——①修好之后 jna 会在 classpath 里（它就是那 67 个之一），这两条才自洽。真机上那行
   `JNA：classpath 里没有 net.java.dev.jna:jna，不需要 JNA 原生层` 就是①的直接症状。
5. 机上多了一个**误建的 26.2 原版实例** `------1798806584`（点歪了版本下拉），26.2 在 glfw 那一代里，
   留着只是没删；删实例是破坏性操作，等确认。

### 顺带记一条驱动手法（后面几轮都要用）

`adb shell uiautomator dump` 能把 Tauri WebView 的节点树连 `bounds` 一起吐出来，横屏 2608x1200
与 `input tap` 的坐标**1:1**，比看截图准（截图会被缩放）。两个坑：原生 `<select>` 弹出的
`CheckedTextView` 要等渲染完才进树（有时得再 dump 一次）；`input text` 在 MIUI 自带输入法下
**进不了 WebView 的输入框**，硬件键码能进，但字母会被转成拼音（打出来是「发bric64」），
数字键码 `KEYCODE_1..9`（8..16）是按 ASCII 原样落的——所以实例名用数字。

## 加载器标签与版本 JSON 不一致时当场拒绝

实例卡片上的加载器名是 `create_instance` 记下的，**不是安装回执**。两处会让它和真实要启动的那份版本
JSON 脱钩：

- `src-tauri/src/lib.rs:6889-6892` 的回落：`launch_version_id` 为空时，启动用的 `version_id` 取
  `minecraft_version`，于是拿到的是原版那份 JSON；
- `src-tauri/src/packs.rs:436`：导入 `.mrpack` 之后把 `loader`/`loader_version` 写进去，同时把
  `launch_version_id` 显式置成 `None`——而 `packs.rs` 全文没有一处往 `versions/` 写 profile
  （`grep -n versions src-tauri/src/packs.rs` 空回执）。

后果不是崩溃，是**假回执**：点进程内启动会出一屏原版画面，卡片还挂着「Forge」，看的人会把这屏当成
「Forge 装好了」。2027-01-02 真机就误判过一次，所以安卓线现在在起 JVM 之前先读那份 JSON：

```
若 instance.loader ∈ {fabric, legacyfabric, forge, neoforge, optifine, cleanroom}
且 mainClass == "net.minecraft.client.main.Main"
且 JSON 里没有 tweakers / tweakClass
→ 不启动，报错写明查过哪个文件、mainClass 是什么、该去哪一页装
```

`profile_conflicts_with_loader()`（`src-tauri/src/lib.rs:6066`）只看入口类，是因为这六种加载器装好之后都会
改掉入口：Fabric 是 `net.fabricmc.loader.impl.launch.knot.KnotClient`，现代 Forge/NeoForge 是
`cpw.mods.bootstraplauncher.BootstrapLauncher`（1.7.10 那代是 `net.minecraft.launchwrapper.Launch`），
Cleanroom 与 OptiFine 也各自换入口。**LiteLoader 与 LabyMed 不改入口、只挂 tweak**，所以 `tweakers`
非空或文本里出现 `tweakClass` 时一律放行——否则这两条线会被这条判定误封在门外。用例
`vanilla_entry_with_loader_label_is_a_conflict` 把六种加载器、原版实例、以及 liteloader+tweak 这三类
都钉住了。

这条改动只解决「标签与文件不一致还不吭一声」。它**不**证明加载器安装能成：Forge 26.4.1 / 68.0.4 那轮的
画面回执（计划行 `mainClass net.minecraftforge.bootstrap.ForgeBootstrap` + 主菜单 `Forge Beta 68.0.4
(2 mods loaded)`）是另一件事，判据在那一条里；NeoForge 与 OptiFine 仍未在这台手机上出过画面。
另一半遗留也没动：加载器产物 sha1 校验失败时仍然不写版本清单，用户只能重装一遍加载器
（见「Forge 装完了却起原版」那一节的修复过程）。

## 26.2 及以前那一代缺的两样：`libglfw.so` 与按版本的 LWJGL core

上面「这一轮没算干净的几笔」里那句「OptiFine 同样卡 glfw」是错的（26.3 已经在 SDL 那一代上），
GLFW 那一代缺的两样也各自有了产物。**但这一节写的两样都只过了编译门与产物闸门——真机一帧画面都没有**，
所以口径仍然是「26.2 及以前进不去」，改的只是「缺的东西还没有」变成「缺的东西在包里等着验」。

### 窗口层：`scripts/glfw-pack.sh` 产的 `libglfw.so`

不能照 1.19.2 那一版引用的 48 个入口点手写垫片，判据是逐名量出来的。六份版本 JSON 里
`org.lwjgl:lwjgl-glfw`（3.1.6 / 3.2.2 / 3.3.1 / 3.3.2 / 3.3.3 / 3.4.1）的 `glfw*` 引用并集是
**160 个**，而 `org.lwjgl.glfw.GLFW` 这一个类的 `<clinit>` 要一次性解析 **117 个**函数指针字段
（3.3.1 实测；3.4.1 是 125 个）——缺任何一个，症状都是类初始化抛异常，连栈都看不到。
MC 1.16.5–1.21.11 还引用了 `GLFWNativeCocoa` 的两颗桩，所以那两颗也必须导出。

产物形状（160 = 131 + 29 + 1）：

| 来源 | 数量 | 内容 |
| --- | --- | --- |
| 上游 GLFW 3.5.1 直接给 | 131 | 窗口 / 上下文 / 输入 / 剪贴板 / 定时器主面 |
| `scripts/glfw-shim/aurora_glfw_stubs.c`（自写） | 29 | 原生句柄获取器 21（`glfwGetWin32*` / `Cocoa*` / `X11*` / `GLX*` / `Wayland*` / `WGL` / `NSGL` + `glfwAttachWin32Window`：上游把它们放在 `#if defined(_GLFW_WIN32)` 一类的门里，我们那一版这些门全关，而 LWJGL 侧的 `GLFWNative*` 几个类是无条件绑定的，要的只是「名字解析得出来」，所以一律回空）、IME/preedit 7（只在 3.4.1 的绑定表里出现，上游 3.5.1 头文件里也没这几个名字，参数表取自那颗 jar 的字节码）+ `glfwFreeCallbacks` 1 |
| `scripts/glfw-shim/aurora_glfw_sdl.c`（自写后端） | 1 | 平台后端入口，走 `platform.c` 里 `_GLFWplatform` 那张 71 槽的表注册成一条 NULL-ID 的 aurora 后端 |

后端把窗口与上下文全交 SDL，所以这颗**不需要 libEGL 候选表、也不碰 X11**，代价是必须链
`libSDL3.so`（APK 已随装那颗）。对上游源码只动三处：`platform.c` 注册那条后端、版本串追加
` aurora-sdl` 指纹、CMake 源列表加那两颗 `.c`。五道闸门任一不过就不产出：

1. ELF 类（ELF64/ELF32）与 `e_machine`（AArch64/ARM）对得上这档 ABI；
2. `DT_NEEDED` 里没有 glibc soname、每项都在系统库白名单内，且必须有 `libSDL3.so`；
3. 导出面 ⊇ `scripts/glfw-shim/glfw-exports.txt` 那 160 个名字（逐名，不是数总量）；
4. 未定义符号逐个能在链的那颗 SDL3 + NDK sysroot 里找到定义；
5. `.rodata` 里有 `aurora-sdl`，且没有 `glfwInitWin32` / `glfwInitCocoa` / `glfwInitWayland` 那些平台入口。

arm64 111,784 B sha256 `f40b2aeb0cc5f2246d84c42d8169dc78b89f39159c917b4dc373c2cef448642b`；
armv7 75,760 B sha256 `05b575fc687db190a711df4f1e26e3776e0d4fa0a2669edeacf976a44083b924`。
**随 APK 装**（`release-apk-abi.sh` 的 stem 名单里加了 `libglfw`，再 strip 一道落 jniLibs 是 111,216 B），
不走 gl4es 那个组件包通道：这颗才一百多 KiB，而缺它等于那一整代直接进不去。
`LWJGL_BUNDLED_LIBS` 里 `("lwjgl-glfw", &["libglfw.so"])` 把它从 `nativeLibraryDir` 复制进实例
natives 目录，而 `glfw_candidates` 前两位就是裸 soname，所以 `glfw_gate` 探的第一站本来就命中它。

### core 那一代：按版本 JSON 现取的 `aurora-lwjglcore-<tag>-<abi>.zip`

`liblwjgl.so` 这个名字在实例的 natives 目录里只能有一份，而 1.13.2 – 26.2 横跨
3.1.6 / 3.2.x / 3.3.x / 3.4.1 四代 core 布局。判据同样是逐名量的——把每份 jar 的 native 方法
按 JNI 命名规则（`.`→`_`、`_`→`_1`、`$`→`_00024`，单遍）拼成函数名去导出表点名，看**比 APK 里
那份 3.4.3 对照多缺几颗**：

| LWJGL tag | MC 版本 | 比 3.4.3 对照多缺 | 现在有没有 |
| --- | --- | --- | --- |
| 3.4.3 | 26.3 – 26.4.1 | —（就是对照本身） | APK 自带 |
| 3.4.1 | 26.1 – 26.2 | core 4 | 组件包 arm64 363,980 B / armv7 319,381 B，逐名复核多缺 0 |
| 3.3.3 | 1.20.5 – 1.21.5 | core 40–46 + stb 6 | 组件包 334,656 / 281,937 B，多缺只剩 Windows 那几颗 |
| 3.3.2 | 1.20.3 – 1.20.4 | 同上 | 组件包 334,063 / 281,393 B，同上 |
| 3.3.1 | 1.19 – 1.20.2 | 同上 | 组件包 326,960 / 273,688 B，同上 |
| 3.2.1 / 3.2.2 | 1.15 – 1.18.2 | core 93 + opengl 1 + stb 6 | 已编出（2027-01-02）：组件包 339,233 / 282,671 B，导出 1,398 / 2,201 / 205；对同 tag 官方 jar 逐名比过，core 只差 8 颗 jawt、opengl 与 stb 0 差。**尚未进仓、未真机验** |
| 3.1.6 | 1.13.2 – 1.14.4 | opengl 1,162 | **还没编出来**，卡点与 3.2.x 不是同一个（见下） |

（这几档的 LWJGL 版本串是从 piston-meta 的版本 JSON 里逐条读出来的，不是记的：1.15.2 / 1.16.5 /
1.17.1 那种老格式 JSON 会同时列 3.2.1 与 3.2.2，按 rules 取；26.2 里根本没有裸
`org.lwjgl:lwjgl` 那一条，只有 `3.4.1:natives-linux` … `3.4.1:unsafe`。）

所以启动器侧新增一条通道：`AndroidPlan.lwjgl_core_version` 认版本 JSON 里 `org.lwjgl:lwjgl` 那一段，
`lwjgl_core_component_needed()` 判要不要取（对得上 APK 的 3.4.3 就一条请求都不发），
`prefetch_android_lwjgl_core` → `prefetch_component` 按 `aurora-lwjglcore-<tag>-<abi>.zip` 取一份落
natives 目录，`boot_android` 见到匹配 stamp 就不再让 APK 那三颗压它一头（顺序错了就是白下一遍）。
版本键两种写法都归一（`lwjgl_core_component_stem`）：`3.4.3-mojang` / `3.4.1:natives-linux` /
`3.4.1-natives-linux` / `3.3.1-snapshot-20230728` 都指同一个上游 tag——不归一就会出现「下载写的
stamp」和「启动前查的 stamp」互不相认，26.2 那种只有 classifier 形态的 JSON 会被静默拒掉整包。
取包顺序与 gl4es 一致：Gitee raw 在前、自家分发站兜底，两条都实测过 200 与逐颗 sha256 相符。

3.3 那一代一开始编不过，根因值得单独记：`org_lwjgl_system_libffi_LibFFI.c` 要 `FFI_REGISTER` /
`FFI_VFP` / `FFI_UNIX64` 等一批**本架构没有的 ffi_abi 名字**。LWJGL 的合并头
（`main/c/libffi/$A/ffitarget.h`）在枚举尾部追加了一段 `// LWJGL`，把本架构没有的名字一律写成
`NAME = -1`，好让同一份生成码在每个架构都能引用全套名字；上游按架构拆的头里根本没这些名字，
于是 `use of undeclared identifier`。枚举成员不能用 `#ifndef` 测存在性，所以 `libffi-pack.sh`
改成拿两风头的头各 grep 一遍现判：只在「LWJGL 标了 -1、本架构的头里又没出现」时补 `-D…=(-1)`，
本架构真有的一个都不补（补了就是把真值盖成 -1）。同一批 `-D` 也必须进 libffi 自己的**自检探针**
那条编译行——第一版只加在 core 的构建里，探针先一步死在 `FFI_GNUW64` 上，日志里连一行错误都没有。

3.2.x 这一代卡在两处，都已经过去（2027-01-02）：

- 回调机制是 **dyncall** 而不是 libffi（`org_lwjgl_system_dyncall_*.c` 要 61 颗 `dc*` / `dcb*` /
  `dl*` 入口）。**头是 vendored 的**——`modules/lwjgl/core/src/main/c/dyncall/` 里九颗 .h 齐全，
  授权文本在 `modules/lwjgl/core/dyncall_license.txt`（BSD-2 风），先前记的「树里没 vendored」
  是错的；缺的只有实现。实现取 LWJGL 自家 fork `LWJGL-CI/dyncall` 的 **master**（上游 rev 281），
  **不要**取它按 ABI 开的 `master-android-arm64-v8a` / `master-android-armeabi-v7a`：那两条分支只是
  给当年的 travis 加了一层配方（还带一份 NDK r13b 时代的 `android.toolchain.cmake`），源码停在
  上游 rev 241，而 rev 241 的 dynload 里根本没有 `dlGetLibraryPath`——3.2.2 vendored 的
  `dynload.h` 第 49 行就声明了它，照分支编会在链接期缺符号。三处源码改动都留在
  `scripts/dyncall-pack.sh` 里并逐颗留 `.orig`：注释掉顶层 CMakeLists 的 `add_subdirectory(test)`
  与 `add_subdirectory(doc/manual)`（test 里 dynload_plain 用 `exec_program` 跑
  `ldd \`which ls\` | …` 猜 libc 路径，Windows 宿主上拿到带换行的报错文本灌进 `CMAKE_C_FLAGS`，
  `build.ninja` 直接语法错；这两目录本来就挂着 `EXCLUDE_FROM_ALL`）；arm32 汇编里 `%r0`…`r15`
  改成不带 `%` 的写法（老 binutils `as` 认 `%rN`，NDK 30 只有 clang 自带汇编器，它把 `%r3`
  当宏参数引用，报 `unexpected token in operand`；x64 文件里的 `%r15` 是 x86-64 寄存器名，不动）；
  工具链换成 NDK 自带的 `build/cmake/android.toolchain.cmake`。回调页分配走
  `dyncall_alloc_wx_mmap.c`：先 mmap `PROT_READ|PROT_WRITE` 再 mprotect 成
  `PROT_READ|PROT_EXEC`，不做一次性 RWX，这条在 bionic 的 W^X 下才立得住。
- `main/c/linux/LinuxLWJGL.h` 无条件引 `X11/X.h` 与 `X11/Xlib.h`。整棵 core 里引它的只有
  `generated/c/linux/org_lwjgl_system_linux_DynamicLinkLoader.c` 一颗，而它只用 dlfcn；
  `Display` / `Window` / `Atom` / `VisualInfo` / `Bool` / `Status` 在 `generated/c` 里全文零命中。
  所以放两颗空壳头（`scripts/lwjgl-core-shim/x11/X11/`）把这两行落地，不去依赖 Termux 的 libX11。

另外两处是这一代特有的：上游还要链 `linux/wrap_memcpy.c`，实现是
`__asm__(".symver old_memcpy,memcpy@GLIBC_2.2.5")`——bionic 没有符号版本表，收了会在运行期变成
`cannot locate symbol "memcpy" version "GLIBC_2.2.5"`，所以不收；生成码（`org_lwjgl_system_Callback.c`
/ `ThreadLocalUtil.c`）直接用 `fprintf` / `stderr` / `snprintf` 却不引 `<stdio.h>`，在 glibc 上靠
`<jni.h>` 顺手带进来（NIDL 时代 jni.h 里有 `#include <stdio.h>`），bionic 的 jni.h 是干净的，
于是加 `-include stdio.h` 而不是改上游源码。`lwjgl-core-pack.sh` 会数目标文件个数，所以这类问题是
当场失败，而不是链出一颗缺几百个符号的库去真机上炸。

3.1.6 卡的是**另一件**事，不是上面这两处：这一代 release 源码树里根本没有 `src/generated/`，
整个 core 模块只有 5 颗 `.c`（`common_tools` / `Callback` / `MemoryUtil` / `ThreadLocalUtil` /
`linux/wrap_memcpy`），而官方 `lwjgl-3.1.6-natives-linux.jar`（79,787 B）里那颗 `liblwjgl.so`
导出 1,220 颗 `Java_*`，其中 1,037 颗是 `org_lwjgl_system_JNI_*`——那批入口是上游 build 时按
`src/main/kotlin/core/**/templates/*.kt` 现生成的，包里没有。所以这一段要么把当年那套生成器
（老 JDK + 老 Gradle）跑起来，要么照官方导出表自己生成这颗 JNI 面。再一条是 `common_tools.c`
引 `<jvmti.h>`，NDK 30 的 sysroot 里只有 `jni.h`、整棵 NDK find 不到 `jvmti.h`（宿主 JDK 的
`include/` 里有，补 `-I` 就编得过），但运行期它要 `GetEnv(JVMTI_VERSION_1_2)` 拿接口指针，
进程内 JVM 那条同样没验过。

这两档产物（3.2.2 的两包在 `C:\aurora-android\lwjgl-cores\zips\`）都**还没进仓、也没上分发站**：
`android-0.7.5.8` 那轮按「先真机验再发」停着。剩下的原生层缺口于是是 3.1.6 那一段，加上 LWJGL 2
那条（1.7.10 – 1.12.2，自写 `liblwjgl.so` 的交付面按类整取 577 颗、手写窗口/上下文/输入 108 颗）——
这两块合起来就是「最低兼容到 1.7.10」这条线上还没通的部分。

## 结论

这套 Android 启动链路把原本容易混在一起的问题拆成了五层：

- **计划层**回答实例是否完整、是否需要特定 Java。
- **设备层**回答 SELinux、W^X、ABI、API 级别、exec 与 dlopen 的真实能力。
- **渲染档位层**回答“哪一组 `org.lwjgl.*.libname` + 环境变量能在这台机器上找到 Mesa / ANGLE / GL4ES”，并把命中项与缺项原样留在实例日志。
- **图形层**用 EGL 候选退避证明 Surface 能画出画面，并提供 EGL current 的生命周期；GLES 3 入口点一律通过 `eglGetProcAddress` 动态取，GLES 2 上的扩展列表回退到 `GL_EXTENSIONS` 字符串统计。
- **反射层**把进程内启动拆成六个可观测阶段，保留失败前面的每一步。
- **输入层**回答「这块屏上没有鼠标键盘的设备，怎么被游戏当成有」：把手指翻译成 MC 本来就认的
  鼠标 / 键盘事件，三条状态通道同时喂，映射与语义都在 Rust 里被桌面测试覆盖；再往上一层是
  「现在该用摇杆还是指针」——读窗口抓鼠标状态判开界面，见不到抓取证据时先让菜单点得动。

对外交接则采取保守策略：不内嵌 GPL 运行层，只做 mrpack 导出、`content://` 转发和共享目录备份，把选择权完全留给用户已安装的应用。picker 在 Android 上的空结果也是同样的原则——宁可让上层显式处理，也不伪造本地路径。

当前最需要注意的风险，仍是 Surface 线程同步运行 `main` 的模型：它保证了 LWJGL EGL 所要求的线程绑定语义，但也意味着游戏活跃期间这一页不会被回收。另外，26.4+ 下 `WindowBackend::Sdl` 会让所有档位都因为 `sdl_ready == false` 而被拒绝——这是窗口后端换家导致的真实边界，不能被一个默认档位糊过去。未来若想延长在线时间，应该围绕这个线程设计明确的事件边界，而不是简单地在闭包里直接阻塞。