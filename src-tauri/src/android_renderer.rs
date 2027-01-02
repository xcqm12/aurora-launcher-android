//! 安卓渲染后端预设：把 FCL / Zalith / Amethyst 三家共用的那套做法——「换渲染后端 = 换一组
//! `-Dorg.lwjgl.*.libname` 属性 + 一组环境变量 + 一个能被 dlopen 到的 `.so`，游戏本体一个字节
//! 都不改」——接到我们自己的进程内启动链上。
//!
//! 这是**数据表，不是移植代码**。三个上游分别是 GPL-3.0 / LGPL-3.0，本仓库是 MIT，能共享的只有
//! 协议事实：LWJGL 的配置属性名、Mesa 的 `MESA_*` / `GALLIUM_DRIVER`、ANGLE 的 `libEGL_angle.so`
//! 这类 soname 和清单路径。表里每一个 soname 都是实测出来的，来源是 Termux main 的
//! `mesa 26.3.3` / `libglvnd 1.7.1` / `angle-android 2.1.24923` / `mesa-vulkan-icd-*` /
//! `vulkan-loader-android 30` / `openal-soft 1.25.2` 这几个 deb 的文件清单，不是照抄别家的字符串。
//!
//! 最重要的一条天花板（也是三家共同的停步点）：MC 的窗口层换家在 **26.2 → 26.3**。判据是六份
//! 真实版本 JSON（piston-meta 上的 `1.7.10 / 1.13.2 / 1.21.5 / 26.1 / 26.2 / 26.3 / 26.4.1`）：
//! `26.2` 的模块清单里是 `org.lwjgl:lwjgl-glfw:3.4.1`，`26.3` 起换成 `org.lwjgl:lwjgl-sdl:3.4.3`，
//! 而 `1.7.10` / `1.12.2` 那一代连 `org.lwjgl:lwjgl` 都不是——是 `org.lwjgl.lwjgl:lwjgl:2.9.1` /
//! `2.9.4-nightly-20150209`，窗口层在 LWJGL 2 自己那颗 `liblwjgl.so` 里，既没有 glfw 也没有 sdl。
//! 所以窗口层有三种，见 `WindowBackend`。上游的窗口层是各自重写的 `org.lwjgl.glfw` Java 实现
//! （GPL，我们不能搬），所以他们的「最高 26.3」不是 GPU 或 Java 的限制，是**窗口后端换家**。我们的解法是随 APK 带一颗自己为 bionic 编的 `libSDL3.so`，
//! 由 SDL 官方 Java 胶水（`android_sdl` 模块 + `SdlMinecraftActivity`）先 `System.loadLibrary`
//! 装上，LWJGL 再按 soname dlopen 命中同一份实例——**不下发 `org.lwjgl.sdl.libname`、也不往实例
//! 目录复制那颗文件**，否则会出现两份 SDL3 全局状态（见 `launch.rs` 的 `LWJGL_LIB_PROPS`）。
//! 拿不到 SDL 时这一档直接报「不可用 + 缺什么」，而不是摆一个按下去没反应的假开关。

use std::path::{Path, PathBuf};

/// 版本 JSON 用哪个窗口层，决定这一档还能不能用、以及三张原生层表按哪一套走。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBackend {
    /// LWJGL 3 + `org.lwjgl:lwjgl-glfw`（1.13.2 – 26.2）：窗口层是 APK 自带的 `libglfw.so`
    /// （`scripts/glfw-pack.sh` 从上游 GLFW 3.5.1 为 bionic 现编，导出面按六份 jar 的并集 160 个
    /// 逐名核对）——只过了编译门与五道产物闸门，**这一代在真机上还没有过一帧画面**。
    Glfw,
    /// LWJGL 3 + `org.lwjgl:lwjgl-sdl`（26.3+）：窗口层是 APK 自带的 `libSDL3.so`，已真机跑通。
    Sdl,
    /// LWJGL 2（1.7.10 – 1.12.2）：窗口层在 LWJGL 2 自己那颗 `liblwjgl.so` 里，
    /// 既没有 glfw 也没有 sdl，要的是**为 bionic 重编的 LWJGL 2 原生层**。
    Lwjgl2,
}

/// 只从**核心包**的名字里读 LWJGL 的大版本。
///
/// 模块名一律不读：`lwjgl-glfw-3.4.1.jar`、`lwjgl_util-2.9.1.jar`、
/// `lwjgl-platform-2.9.4-nightly-20150209-natives-linux.jar` 这些带后缀的名字给的是模块版本，
/// 而 1.12.2 的 JSON 里同时出现 `lwjgl:2.9.4-nightly-20150209` 和 `lwjgl:2.9.2-nightly-20140822`
/// 两份核心（后者是 `lwjgl_util` 的传递依赖），按字符串扫会把两代混成一代。
///
/// 认两种形状：maven 坐标 `org.lwjgl.lwjgl:lwjgl:2.9.1` / `org.lwjgl:lwjgl:3.4.3-mojang`，
/// 以及文件名 `lwjgl-2.9.1.jar` / `lwjgl-3.4.3-mojang.jar`（路径先剥掉，仓库目录里也有 `lwjgl` 段）。
fn lwjgl_core_major(name: &str) -> Option<u32> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let digits = |text: &str| -> Option<u32> {
        let head: String = text.chars().take_while(|c| c.is_ascii_digit()).collect();
        head.parse().ok()
    };
    if let Some(index) = base.find(":lwjgl:") {
        return digits(&base[index + ":lwjgl:".len()..]);
    }
    digits(base.strip_prefix("lwjgl-")?)
}

impl WindowBackend {
    /// 从 classpath / 缺库清单里认窗口层是哪个。
    ///
    /// 判据来自实测的版本 JSON：26.3 起列的是 `org.lwjgl:lwjgl-sdl`，1.13.2 – 26.2 是
    /// `org.lwjgl:lwjgl-glfw`，1.12.2 及以前是 `org.lwjgl.lwjgl:lwjgl:2.x`（不带任何窗口层模块）。
    /// sdl 优先——26.3+ 的 JSON 里没有 glfw，两者同时出现只能是模组包自己塞了旧 core；
    /// 三个都认不出时按 GLFW 处理，那是覆盖面最广的一档，猜错的代价只是多报一次「缺 SDL」。
    pub fn from_jars<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let (mut sdl, mut glfw, mut lwjgl2) = (false, false, false);
        for name in names {
            let lower = name.to_lowercase();
            if lower.contains("lwjgl-sdl") || lower.contains("lwjgl3-sdl") {
                sdl = true;
            }
            if lower.contains("glfw") {
                glfw = true;
            }
            if lwjgl_core_major(&lower) == Some(2) {
                lwjgl2 = true;
            }
        }
        if sdl {
            WindowBackend::Sdl
        } else if lwjgl2 && !glfw {
            WindowBackend::Lwjgl2
        } else {
            WindowBackend::Glfw
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WindowBackend::Glfw => "GLFW",
            WindowBackend::Sdl => "SDL",
            WindowBackend::Lwjgl2 => "LWJGL 2",
        }
    }
}

/// 一个渲染后端档位。字段全是静态数据，真正的路径在 `Resolution` 里现算。
#[derive(Debug, Clone, Copy)]
pub struct Profile {
    pub id: &'static str,
    pub label: &'static str,
    /// 填进 `-Dorg.lwjgl.opengl.libname` 的 soname（空串 = 不覆盖，让 LWJGL 自己找）。
    pub gl: &'static str,
    /// 填进 `-Dorg.lwjgl.egl.libname` 的 soname。
    pub egl: &'static str,
    /// 这一档必须存在的文件，相对各 prefix 根目录（`lib/libGL.so`、`lib/dri/zink_dri.so`、
    /// `share/glvnd/egl_vendor.d/50_mesa.json` 这种写法）。`{abi}` 会换成本机的 Termux 架构名。
    /// 缺任何一个就判定不可用。
    pub needs: &'static [&'static str],
    /// 环境变量模板，`{prefix}` 换成实际命中的根目录、`{abi}` 换成本机架构名。
    pub env: &'static [(&'static str, &'static str)],
    /// 除 libname 之外还要补的 `-D` 属性模板。
    pub props: &'static [(&'static str, &'static str)],
    /// 能不能顶住 MC 26.3+ 的 SDL 窗口层。
    pub sdl_ready: bool,
    /// 这一档能不能给出**桌面 OpenGL** 入口点（`org.lwjgl.opengl` 那套）。26.2 及以前的 MC
    /// 建上下文要 GL 3.2 core，只有 glvnd+Mesa（zink / turnip / llvmpipe）或 gl4es 这类翻译层顶得住；
    /// ANGLE 只发 GLES，系统直通什么都没有。缺这一样时补上 glfw 也进不去游戏，所以单独列一位。
    /// LWJGL 2 那一代（1.12.2 及以前）同样要桌面 GL 入口点，只是取值的路径不一样：它的 Java 层
    /// 里没有 `libGL` 这个字符串，开库发生在 `liblwjgl.so` 内部（`LinuxDisplay.loadOpenGLLibrary`
    /// 是 native 方法），所以那一代吃的是环境变量 `AURORA_GL_LIB`，见 `gl4es` 档的 `env`。
    pub desktop_gl: bool,
    /// 这一档的来路，写进 UI 与发布说明，避免让人以为是我们自己测出来的结论。
    pub note: &'static str,
}

/// 按 `needs` 是否齐全排序用，靠前的优先——和上游「列表顺序就是回退顺序」一致。
///
/// 顺序是有含义的：`pick(.., "auto")` 取的是**表里第一个可用**的那一档，所以能把桌面 GL 和窗口层
/// 一次给齐的排前面。gl4es 排第一是 2027-01-02 改的：本仓库自编的产物已经落地
/// （`scripts/gl4es-pack.sh`，MIT，产物只有 `libGL.so.1` 一颗），而 Mesa 那三档除了文件多得多，
/// 还额外要一个 X11/Wayland 显示服务才建得出窗口——手机上没有装 Termux:X11 的人是大多数。
pub const PROFILES: &[Profile] = &[
    Profile {
        id: "gl4es",
        label: "GL4ES（桌面 GL→GLES 翻译层，本仓库自编）",
        gl: "libGL.so.1",
        // 不下发 `org.lwjgl.egl.libname`：gl4es 自己按名字 dlopen 系统的 libEGL.so /
        // libGLESv*.so，而且 1.13.2 – 26.2 那些 LWJGL 3 世代的 JSON 里根本没有 `lwjgl-egl` 模块
        // （实测六份版本 JSON，只有 26.3+ 带 vulkan/sdl），指一条它不会读的路径只会让日志更难懂。
        egl: "",
        needs: &["lib/libGL.so.1"],
        env: &[
            ("LIBGL_ES", "3"),
            // 报出去的 GL 版本就取这一条：`src/gl/init.c:193-210` 认 10…45 这些整数，
            // `init.c:394` 把它拼成 `"%d.%d gl4es wrapper …"` 给 `GL_VERSION`，
            // `getter.c:316-319` 又用同一处填 `GL_MAJOR_VERSION` / `GL_MINOR_VERSION`。
            // 取 32 的理由是窗口层那一边：MC 1.13.2 起按 3.2 core 提请求，而 GLFW 3.5 的
            // `_glfwRefreshContextAttribs`（`src/context.c:432`）在**报出来的版本低于请求**时直接
            // 回 `GLFW_VERSION_UNAVAILABLE`，游戏连窗口都拿不到。它只是「报几版」这一位，
            // gl4es 的能力上限不看它（不看 UBO 有没有，`LIBGL_VERSION` 那条例外只改字符串、
            // 会让 `GL_MAJOR_VERSION` 与 `GL_VERSION` 各说一套，所以不用它）。
            ("LIBGL_GL", "32"),
            ("LIBGL_NORMALIZE", "1"),
            ("LIBGL_MIPMAP", "3"),
            ("LIBGL_NOERROR", "1"),
            ("LIBGL_NOINTOVLHACK", "1"),
            // LWJGL 2 那一代唯一的取值通道：它的 Java 层没有 `org.lwjgl.opengl.libname` 这条属性，
            // 开 libGL 发生在原生层内部，所以给绝对路径的环境变量，自制的那颗 `liblwjgl.so` 读它。
            ("AURORA_GL_LIB", "{prefix}/lib/libGL.so.1"),
        ],
        props: &[],
        sdl_ready: false,
        desktop_gl: true, // gl4es：桌面 GL→GLES 翻译层，就是干这个的
        note: "本仓库自己从上游 gl4es 源码为 bionic 编（MIT，可随仓库分发），编法与逐颗 sha256 见 \
               `scripts/gl4es-pack.sh`，落位目录是运行层的 `renderer/lib/`。导出的只有桌面 GL 入口点：\
               没有 glX*（不需要 X），也还没有 UBO（`glBindBufferBase`），所以顶得住 1.13.2–1.21.5\
               那一代，顶不住 1.21.6 起 RenderPearl 直接用 UBO 的那一批。",
    },
    Profile {
        id: "zink",
        label: "Mesa Zink（桌面 GL→Vulkan，走 glvnd 分发）",
        gl: "libGL.so",
        egl: "libEGL.so",
        needs: &[
            "lib/libGL.so",
            "lib/libGLdispatch.so",
            "lib/libGLX.so",
            "lib/libEGL.so",
            "lib/libEGL_mesa.so",
            "lib/dri/zink_dri.so",
            "share/glvnd/egl_vendor.d/50_mesa.json",
        ],
        env: &[
            ("GALLIUM_DRIVER", "zink"),
            ("MESA_GL_VERSION_OVERRIDE", "4.6COMPAT"),
            ("MESA_GLSL_VERSION_OVERRIDE", "460"),
            ("LIBGL_DRIVERS_PATH", "{prefix}/lib/dri"),
            ("EGL_PLATFORM", "surfaceless"),
        ],
        // 不下发 `glfwstub.initEgl`：那是上游自研 glfw 垫片（重写的 `org.lwjgl.glfw` Java 实现）
        // 自己认的属性，LWJGL 官方 Java 层里没有这个键，发出去只是一条没人读的 `-D`。
        props: &[],
        sdl_ready: false,
        desktop_gl: true, // zink：glvnd + Mesa，桌面 GL 4.6 compat
        note: "对应上游的 Kopper/Zink 档；glvnd+mesa 都是 MIT，可以随本仓库分发。**要一个 \
               X11/Wayland 显示服务**（Termux:X11 那一类）：这档的窗口表面走的是 Mesa 的 \
               X11/wayland 平台，安卓 Surface 直连拿不到，没装显示服务时它只会建不出上下文。\
               装了也不等于能用——这条路的窗口在 X server 那块屏上（还要 `DISPLAY` 指向在跑的 X 服务），\
               不是我们的 Surface；测试机装了 Termux:X11，这一档在真机上一次画面都没验过。\
               窗口层仍是 GLFW，26.3+ 还要另给 bionic SDL。",
    },
    Profile {
        id: "turnip",
        label: "Mesa Zink + Turnip（高通 Adreno 的 Vulkan ICD）",
        gl: "libGL.so",
        egl: "libEGL.so",
        needs: &[
            "lib/libGL.so",
            "lib/libGLdispatch.so",
            "lib/libEGL.so",
            "lib/libEGL_mesa.so",
            "lib/dri/zink_dri.so",
            "lib/libvulkan.so",
            "lib/libvulkan_freedreno.so",
            "share/vulkan/icd.d/freedreno_icd.{abi}.json",
        ],
        env: &[
            ("GALLIUM_DRIVER", "zink"),
            ("MESA_GL_VERSION_OVERRIDE", "4.6COMPAT"),
            ("VK_ICD_FILENAMES", "{prefix}/share/vulkan/icd.d/freedreno_icd.{abi}.json"),
        ],
        props: &[],
        sdl_ready: false,
        desktop_gl: true, // turnip：zink 之上换高通 ICD，仍是桌面 GL
        note: "Turnip 是 Mesa 的一部分（MIT）。和 zink 同一道门：**要 X11/Wayland 显示服务**才建得出\
               窗口表面。清单文件名里的架构段是 `{abi}` 占位，32 位上展开成 arm；Turnip 在 32 位是否\
               可用仍未验证——上游也只给 64 位。",
    },
    Profile {
        id: "llvmpipe",
        label: "Mesa Zink + lavapipe（无 GPU 加速时的 CPU 兜底）",
        gl: "libGL.so",
        egl: "libEGL.so",
        needs: &[
            "lib/libGL.so",
            "lib/libGLdispatch.so",
            "lib/libEGL.so",
            "lib/libEGL_mesa.so",
            "lib/dri/zink_dri.so",
            "lib/libvulkan.so",
            "lib/libvulkan_lvp.so",
            "share/vulkan/icd.d/lvp_icd.{abi}.json",
        ],
        env: &[
            ("GALLIUM_DRIVER", "zink"),
            ("VK_ICD_FILENAMES", "{prefix}/share/vulkan/icd.d/lvp_icd.{abi}.json"),
        ],
        props: &[],
        sdl_ready: false,
        desktop_gl: true, // llvmpipe：软件 Mesa，给的是桌面 GL
        note: "和 zink 同一道门：**要 X11/Wayland 显示服务**。能出画面不代表能玩：软件光栅在手机上\
               只够验证渲染链通不通。",
    },
    Profile {
        id: "angle",
        label: "ANGLE（GLES-on-Vulkan，仅覆盖 opengles 绑定）",
        gl: "",
        egl: "libEGL_angle.so",
        needs: &[
            "opt/angle-android/vulkan/libEGL_angle.so",
            "opt/angle-android/vulkan/libGLESv2_angle.so",
        ],
        env: &[("DISABLE_PITCHING", "false")],
        props: &[("org.lwjgl.opengles.libname", "{prefix}/opt/angle-android/vulkan/libGLESv2_angle.so")],
        sdl_ready: false,
        desktop_gl: false, // angle：只发 GLES，MC 那代要的是桌面 GL 入口点
        note: "ANGLE 只给 GLES，MC 桌面版要的是 `org.lwjgl.opengl`（桌面 GL 入口点），\
               所以这一档单独用不起来，必须配一个 GL→GLES 翻译层（gl4es 那一类）。\
               留着是给自带渲染器和诊断用的。",
    },
    Profile {
        id: "system-gles",
        label: "系统 GLES 直通（不装翻译层）",
        gl: "",
        egl: "",
        needs: &[],
        env: &[],
        props: &[],
        sdl_ready: false,
        desktop_gl: false, // system-gles：什么都不覆盖，安卓驱动只有 ES
        note: "什么都不覆盖，让 LWJGL 自己按 `java.library.path` 找。这台机器上必然找不到\
               `libGL.so`，它的价值是让启动日志把「到底缺哪个符号」原样报出来。",
    },
];

/// 一次求解的结果：命中了哪些文件、缺哪些、该下发什么。
#[derive(Debug, Clone)]
pub struct Resolution {
    pub id: String,
    pub label: String,
    pub usable: bool,
    /// soname -> 实际绝对路径，按 `gl`、`egl`、其余命中项的顺序。
    pub found: Vec<(String, String)>,
    pub missing: Vec<String>,
    pub env: Vec<(String, String)>,
    /// 除 `org.lwjgl.librarypath` 之外要补的 JVM 系统属性（键 -> 值，不含 `-D` 前缀）。
    pub props: Vec<(String, String)>,
    pub sdl_ready: bool,
    pub desktop_gl: bool,
    pub note: String,
}

/// 运行层的候选 prefix 根目录，按优先级：我们自己的 `renderer/` → Termux 的 `$PREFIX`。
///
/// 目录形状统一按 Termux 的 `$PREFIX` 来（`lib/`、`share/`、`opt/`），这样表里的相对路径
/// 两边通用。我们自己那份排在前面是故意的：同名 `libGL.so` 谁在前面就用谁，随运行层一起
/// 分发的那份版本可控，不该被机器上任意一份 Termux mesa 顶掉。
///
/// 第二条根要说清一件事：`/data/data/com.termux/…` 是**别家应用的私有数据目录**，我们的进程
/// 以自家 uid 走进去大概率是 `EACCES`（安卓 9 起 SELinux 把应用私有目录隔开了，见
/// `android_runtime` 模块头那条同样的理由），所以「手机装了 Termux:X11 + mesa」在这张表里多半
/// 仍然显示缺项——真要吃到那份 mesa，得让它落到我们的运行层目录（和 gl4es 同一套组件包通道）。
/// 这条按已知限制记：这台机上没实测过我们的 `Path::exists()` 打到 Termux 目录的回执。
pub fn prefix_roots(store: &str, termux_prefix: Option<&str>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if !store.is_empty() {
        roots.push(PathBuf::from(store).join("renderer"));
    }
    roots.push(PathBuf::from(termux_prefix.unwrap_or(
        "/data/data/com.termux/files/usr",
    )));
    roots.dedup();
    roots
}

/// 把 `{prefix}` 换成命中的根目录；`{abi}` 换成 Termux 口径的架构名。
fn expand(template: &str, root: &Path, abi: &str) -> String {
    let text = template
        .replace("{prefix}", &root.to_string_lossy())
        .replace("{abi}", abi);
    text
}

/// 一次命中：既记下实际文件，也记住它属于哪个根目录——`{prefix}` 要展开成根目录，
/// 不是命中文件本身（写成文件路径的话 `LIBGL_DRIVERS_PATH` 会变成 `.../lib/libGL.so/lib/dri`）。
struct Hit {
    root: PathBuf,
    path: PathBuf,
}

/// 按根目录顺序找一个相对路径，返回展开 `{abi}` 之后的名字和命中项。
///
/// 展开必须在这里做一次、在环境变量模板里再做一次，两边用同一个 `abi`，否则会出现
/// 「文件认到了，VK_ICD_FILENAMES 却指向另一条不存在的路径」——那样驱动加载失败的原因
/// 在日志里完全看不出来。
fn locate(rel: &str, roots: &[PathBuf], abi: &str) -> (String, Option<Hit>) {
    let normalized = rel.replace("{abi}", abi);
    for root in roots {
        let path = root.join(&normalized);
        if path.exists() {
            return (normalized, Some(Hit { root: root.clone(), path }));
        }
    }
    (normalized, None)
}

/// 求解一档：文件在不在、路径是什么、该下发哪些属性和环境变量。
pub fn resolve(profile: &Profile, roots: &[PathBuf], abi: &str) -> Resolution {
    let mut found = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut hit_root: Option<PathBuf> = None;
    for rel in profile.needs {
        let (name, hit) = locate(rel, roots, abi);
        match hit {
            Some(h) => {
                if hit_root.is_none() {
                    hit_root = Some(h.root);
                }
            }
            None => missing.push(name),
        }
    }
    // gl / egl 单独找：`system-gles` 两格都留空，`angle` 只有 egl。
    let mut props: Vec<(String, String)> = Vec::new();
    for (property, soname) in [
        ("org.lwjgl.opengl.libname", profile.gl),
        ("org.lwjgl.egl.libname", profile.egl),
    ] {
        if soname.is_empty() {
            continue;
        }
        let (name, hit) = locate(&format!("lib/{soname}"), roots, abi);
        match hit {
            Some(h) => {
                if hit_root.is_none() {
                    hit_root = Some(h.root.clone());
                }
                found.push((soname.to_string(), h.path.to_string_lossy().to_string()));
                props.push((property.to_string(), h.path.to_string_lossy().to_string()));
            }
            None => missing.push(name),
        }
    }
    // 音频与 GL 档位正交：MC 只认 `org.lwjgl.openal.libname` 这一处，bionic 那份目前只有
    // Termux 的 openal-soft 提供（实测 soname `libopenal.so`，DT_NEEDED 里还挂着
    // `libc++_shared.so`，缺它 dlopen 直接失败）。找到就下发，找不到就不写这个属性——
    // 让 LWJGL 回落到自己的加载器，至少报错信息是它原本的，不是我们指的一条死路。
    // 它不进 `missing`：没声音是可用的降级，不该把整档判成不可用。
    if let Some(h) = locate("lib/libopenal.so", roots, abi).1 {
        if hit_root.is_none() {
            hit_root = Some(h.root.clone());
        }
        found.push(("libopenal.so".to_string(), h.path.to_string_lossy().to_string()));
        props.push((
            "org.lwjgl.openal.libname".to_string(),
            h.path.to_string_lossy().to_string(),
        ));
    }
    let root = hit_root
        .or_else(|| roots.first().cloned())
        .unwrap_or_else(|| PathBuf::from("/"));
    let env: Vec<(String, String)> = profile
        .env
        .iter()
        .map(|(key, value)| (key.to_string(), expand(value, &root, abi)))
        .collect();
    for (key, value) in profile.props {
        props.push((key.to_string(), expand(value, &root, abi)));
    }
    let usable = missing.is_empty();
    let note = if usable {
        profile.note.to_string()
    } else {
        format!(
            "{}｜缺 {} 项：{}",
            profile.note,
            missing.len(),
            missing.join("、")
        )
    };
    Resolution {
        id: profile.id.to_string(),
        label: profile.label.to_string(),
        usable,
        found,
        missing,
        env,
        props,
        sdl_ready: profile.sdl_ready,
        desktop_gl: profile.desktop_gl,
        note,
    }
}

/// 全部档位的求解结果，可用的排在前面、彼此保持表内顺序。
pub fn evaluate(roots: &[PathBuf], abi: &str) -> Vec<Resolution> {
    let mut list: Vec<Resolution> = PROFILES.iter().map(|p| resolve(p, roots, abi)).collect();
    list.sort_by_key(|item| !item.usable);
    list
}

/// 选一档：`auto` 就是「表里第一个可用且能顶住这个窗口后端的」。
///
/// 26.3+ 的 SDL 那一代没有任何一档 `sdl_ready`，所以它在 SDL 上必返回 `None`。这不是拦路环，别把它
/// 读成「进不去游戏」：test24 真机就是一个档位都没下发，游戏自己走
/// `Using graphics backend Vulkan … Adreno (TM) 840` + `Created window using SDL video driver: android`
/// 出到主菜单。原因在模块头那条天花板里——SDL 窗口层由 APK 自带的 `libSDL3.so` 顶，而这六档
/// 是 Termux 形状的 Mesa / ANGLE / gl4es 前缀，它们能给的只有**桌面 GL 入口点**，26.3+ 只在游戏退回
/// OpenGL 后端时才需要。也正因如此，SDL 这一代**不能**退而求其次去挑一档：下发
/// `org.lwjgl.egl.libname` + `EGL_PLATFORM=surfaceless` 会盖到 SDL 自己管的 EGL 上，
/// 把已经能出帧的那条路弄坏。
///
/// GLFW（1.13.2 – 26.2）和 LWJGL 2（– 1.12.2）两代都要桌面 GL，所以照常挑档；两者的区别在
/// **属性名**，见 `props_for`。
pub fn pick<'a>(list: &'a [Resolution], backend: WindowBackend, forced: &str) -> Option<&'a Resolution> {
    let needs_sdl = backend == WindowBackend::Sdl;
    if !forced.is_empty() && forced != "auto" {
        return list.iter().find(|item| item.id == forced);
    }
    list.iter()
        .filter(|item| item.usable)
        .find(|item| !needs_sdl || item.sdl_ready)
}

/// 一次求解的结果：选中的那一档（可能没有）+ 给人看的那行结论。
pub struct Selection {
    pub chosen: Option<Resolution>,
    pub line: String,
}

/// `abi` 认不出来（x86 手机）时返回 None，由调用方把「这台机器的架构没有对应预设」原样说出去，
/// 而不是拿 aarch64 的表去撞一条不存在的路径。
///
/// `forced` 是给真机 A/B 用的口子（`debug.aurora.renderer=<档位 id>`，`auto`/空 = 按表回退）。
/// 没有这条口子时表里的顺序就是唯一答案，同一台机器上换档位要重打一包，而「档位选错」和
/// 「这颗 .so 本身有问题」在真机日志里长得一模一样——test22 那轮垫片三档能一次验完，
/// 靠的就是这种现场可切的开关。
pub fn select(
    store: &str,
    abi: Option<&str>,
    backend: WindowBackend,
    forced: &str,
) -> Option<Selection> {
    let abi = abi?;
    let roots = prefix_roots(store, None);
    let list = evaluate(&roots, abi);
    let chosen = pick(&list, backend, forced).cloned();
    let line = summary(chosen.as_ref(), &list, backend);
    Some(Selection { chosen, line })
}

/// 这一代 LWJGL 真正会读的 `-D` 属性。
///
/// LWJGL 2（1.12.2 及以前）的 Java 层里根本没有 `org.lwjgl.*.libname` 这套键——实测
/// `lwjgl-2.9.1.jar` / `lwjgl-2.9.4-nightly` 两份，整 jar 里出现过的键只有
/// `org.lwjgl.librarypath`、`java.library.path`、`org.lwjgl.util.Debug`、`org.lwjgl.util.NoChecks`
/// 和 `org.lwjgl.opengl.Window.undecorated*`；`LWJGLUtil` 里那个 `libname` 是
/// `getLibraryName(String)` 的参数名（把逻辑名映射成 `liblwjgl.so` 这种文件名），不是属性键。
/// 库名是各模块自己写死的候选表（`AL.library_names = {libopenal.so, libopenal64.so}`），
/// 覆盖不了。所以这一代只滤掉两类必然无效的：`*.libname` 和 `opengl.contextAPI`（后者是
/// LWJGL 3 `Configuration` 才有的枚举开关）。剩下的原样下发——包括本仓库自己约定的
/// `AURORA_*`，它们由我们的原生层读，不看 LWJGL 版本。
pub fn props_for(backend: WindowBackend, props: &[(String, String)]) -> Vec<(String, String)> {
    if backend != WindowBackend::Lwjgl2 {
        return props.to_vec();
    }
    props
        .iter()
        .filter(|(key, _)| {
            !key.ends_with(".libname") && key != "org.lwjgl.opengl.contextAPI"
        })
        .cloned()
        .collect()
}

/// 一行给启动日志的结论。缺什么都要原样写出来——「这台机器没有 mesa」和「mesa 在但 ICD
/// 清单没落地」在真机上是两件事，糊成一句「渲染后端不可用」就白跑了。
pub fn summary(chosen: Option<&Resolution>, list: &[Resolution], backend: WindowBackend) -> String {
    match chosen {
        Some(res) => format!(
            "渲染档位 {label}｜窗口层 {window}｜属性 {props} 条、环境变量 {env} 项",
            label = res.label,
            window = backend.label(),
            props = res.props.len(),
            env = res.env.len()
        ),
        None if backend == WindowBackend::Sdl => format!(
            "SDL 这一代不用挑渲染档位：窗口层是 APK 自带的 libSDL3.so，桌面 GL 只在游戏退回 OpenGL 后端时才要（表里 {n} 档，一个都没下发：{detail}）",
            n = list.len(),
            detail = tier_detail(list),
        ),
        None => format!(
            "没有能顶住 {} 窗口层的渲染档位；探了 {} 档：{}",
            backend.label(),
            list.len(),
            tier_detail(list)
        ),
    }
}

/// 每档的缺口。写成「文件齐」而不是「缺 0 项」：上一版那句「没有能顶住 SDL 窗口层的渲染档位；
/// 探了 6 档：system-gles缺0项」自己打自己——文件齐的那一档不是缺东西，是这一代压根不看它。
fn tier_detail(list: &[Resolution]) -> String {
    list.iter()
        .map(|item| {
            if item.missing.is_empty() {
                format!("{}文件齐", item.id)
            } else {
                format!("{}缺{}项", item.id, item.missing.len())
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

/// 系统库目录，给 `java.library.path` 当追加项（`LD_LIBRARY_PATH` 在运行期改了也没用，
/// linker 早就缓存过了，见 `android_runtime` 模块头）。JVM 里 `System.loadLibrary` 只认
/// `java.library.path`，而 Mesa / ANGLE 的 `DT_NEEDED` 会回落到系统那份 `libEGL.so` /
/// `libGLESv2.so`，所以这几个目录得自己带上。
///
/// 不按 SDK 分档：目录不存在时 linker 直接跳过，多带几条没有代价，而读不到
/// `ro.build.version.sdk` 的机器反而是最需要这一条的。
pub fn system_dirs(abi: &str) -> Vec<String> {
    // 32 位机器的系统库在 /system/lib，写 lib64 等于没加。
    let libdir = if abi == "aarch64" { "lib64" } else { "lib" };
    vec![
        format!("/system/{libdir}"),
        format!("/vendor/{libdir}"),
        format!("/system/{libdir}/egl"),
    ]
}

/// `java.library.path` 要**追加**而不是替换：Termux 的 `$PREFIX/lib` 和系统目录都得在里面，
/// 覆盖写法会让 Mesa 找不到自己的 `libgallium`。
pub fn library_path(store: &str, extra: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !store.is_empty() {
        parts.push(store.to_string());
    }
    parts.extend(extra.iter().cloned());
    parts.dedup();
    parts.join(":")
}

/// classpath / 缺库清单里到底有没有 glfw 这回事。
///
/// 这一条和 `WindowBackend::from_jars` 不能合成一个判断：`from_jars` 在三个都认不出时会保守地回
/// `Glfw`（模组包自带窗口层、加载器改写清单那些形状），而闸门要拦的只有「版本 JSON 自己提了 glfw」
/// 那一种。LWJGL 2 那一代（`from_jars` 现在会认成 `Lwjgl2`）不带 glfw，拿 glfw 的门槛拦它是凭空
/// 加墙——它缺的是整颗 `liblwjgl.so`，见 `lwjgl2_gate`。
pub fn jars_reference_glfw<'a>(mut names: impl Iterator<Item = &'a str>) -> bool {
    names.any(|name| name.to_lowercase().contains("glfw"))
}

/// GLFW 那一代要的原生窗口库位置，按「先试谁」排。
///
/// 前两个是裸 soname：随 APK 装在 `nativeLibraryDir` 的那颗会被本进程的命名空间直接命中，
/// 和 `libaurora_vk_surface.so` 走的是同一条规则。后面才是绝对路径，覆盖「文件在 Termux 形状的
/// `prefix/lib` 里，但 soname 搜索到不了」的机器。`libglfw.so.3` 也列上：LWJGL 只 dlopen
/// `mapLibraryName("glfw")` 那一个名字，而按 SONAME 安装的包常常只有带版本的那颗，多试一个名字
/// 能把「文件在、名字差一点」和「真没有」区分开——这两件事在真机上是两句话，不是一句「不支持」。
pub fn glfw_candidates(natives_dir: &str, extra_dirs: &[String]) -> Vec<String> {
    lib_candidates(&["libglfw.so", "libglfw.so.3"], natives_dir, extra_dirs)
}

/// LWJGL 2 那一代要的原生层位置。名字钉死成 `liblwjgl.so`，不是 `liblwjgl64.so`——
/// 实测 `org.lwjgl.Sys.loadLibrary("lwjgl")` 的字节码：只有 `os.arch` **等于** `amd64` 或
/// `x86_64` 时才先试 `lwjgl64`，`aarch64` 走的是另一条支路（先 `liblwjgl.so`，失败了才在
/// `has64Bit()` 为真时补试一次 `lwjgl64`）；而 `Sys$1.run()` 拿到 `org.lwjgl.librarypath`
/// 之后是 `System.load(librarypath + File.separator + System.mapLibraryName("lwjgl"))`，
/// `mapLibraryName` 是 JVM 通用实现，给的就是 `liblwjgl.so`。两颗都列上是给「先出 64 位那颗」
/// 留的余量，顺序不能反：名字不对的探测会让人把成功读成失败。
pub fn lwjgl2_candidates(natives_dir: &str, extra_dirs: &[String]) -> Vec<String> {
    lib_candidates(&["liblwjgl.so", "liblwjgl64.so"], natives_dir, extra_dirs)
}

/// 裸名在前、绝对路径在后的候选表。一律用 `/` 拼：这些串最终交给的是设备侧的 dlopen 或
/// `System.load`，不是主机的 `Path`。
fn lib_candidates(names: &[&str], natives_dir: &str, extra_dirs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    for dir in std::iter::once(natives_dir).chain(extra_dirs.iter().map(|s| s.as_str())) {
        if dir.is_empty() {
            continue;
        }
        for name in names {
            let cand = format!("{dir}/{name}");
            if !out.contains(&cand) {
                out.push(cand);
            }
        }
    }
    out
}

/// 缺窗口层 / 缺桌面 GL 那一代（GLFW、LWJGL 2）的准入结论。
pub enum GlfwGate {
    /// 下发给 `org.lwjgl.glfw.libname` 的值（候选里第一个真能 dlopen 的）。
    /// LWJGL 2 那一代没有这条属性，`Ready` 里的串只用于日志：那颗文件是 LWJGL 2 自己按
    /// `org.lwjgl.librarypath` 绝对加载的。
    Ready(String),
    /// 进不去。串是给 UI 看的原话，点名查过哪些位置、还差哪几样。
    Missing(String),
}

/// LWJGL 2 那一代的**判据符号**：名字撞车不是假设，是这台机上已经存在的事实——APK 里随装的
/// `liblwjgl.so` 是 LWJGL **3** 的 core（`scripts/lwjgl-core-pack.sh`，实测 1,980 个
/// `Java_org_lwjgl*` 导出、里面一颗 `LinuxDisplay` / `GLContext` 都没有），而那一代要的窗口层
/// 是 LWJGL 2 自己那颗同名的库（`org.lwjgl.opengl.LinuxDisplay` 一个类就声明 55 个 native 方法，
/// 判据取自 `javap -p lwjgl-2.9.1.jar`）。
///
/// 所以 LWJGL 2 那道门不能只看「dlopen 得动」：P2-B 那颗自制库还没产出，光凭同名就把 LWJGL 3 的
/// core 当回执，等于把「还没做的东西」报成「已经接上」，游戏里只剩一句
/// `UnsatisfiedLinkError: org.lwjgl.opengl.LinuxDisplay.nIsXrandrSupported`。
pub const LWJGL2_MARKERS: &[&str] = &[
    "Java_org_lwjgl_opengl_LinuxDisplay_nIsXrandrSupported",
    "Java_org_lwjgl_opengl_LinuxDisplay_nLockAWT",
    "Java_org_lwjgl_opengl_GLContext_nLoadOpenGLLibrary",
];

/// 这一颗是不是 LWJGL 2 的窗口层。`has_symbol` 由调用方给（真机是 dlsym），为的是这条判断在主机上也能测。
pub fn lwjgl2_face(has_symbol: impl Fn(&str) -> bool) -> bool {
    LWJGL2_MARKERS.iter().all(|name| has_symbol(name))
}

/// GLFW 那一代要同时有**窗口层**（libglfw.so）和**桌面 GL 入口点**，缺一不可，所以分开报。
///
/// 桌面 GL 这一位是真机量出来的：这颗 GPU 的驱动在 EGL 上请求桌面 GL 3.3 core 直接回
/// `EGL_BAD_ATTRIBUTE`（test11），ANGLE 与系统 GLES 都只发 ES，补上 glfw 也照样建不出上下文。
/// 只报「缺 glfw」会让人以为丢一颗文件就通了。
pub fn glfw_gate(probed: &[(String, bool)], tier: Option<&Resolution>) -> GlfwGate {
    door_gate(
        probed,
        tier,
        "libglfw.so",
        "GLFW 那一代（1.13.2 – 26.2）",
        None,
    )
}

/// LWJGL 2 那一代（1.7.10 – 1.12.2）的同一道门，缺的两样换了名字。
///
/// 这一代的窗口层不是垫片、是整颗 `liblwjgl.so`（本仓库为 bionic 重编的 LWJGL 2 原生层），
/// 桌面 GL 还是 gl4es 那一档，只是取值通道从 `-D` 换成 `AURORA_GL_LIB`，见 `props_for`。
/// `same_name_other_face` 是「探到的那颗同名但不是 LWJGL 2」，得写进拒绝理由，不然读日志的人
/// 会以为 `liblwjgl.so` 已经在机器上了。
pub fn lwjgl2_gate(
    probed: &[(String, bool)],
    tier: Option<&Resolution>,
    same_name_other_face: bool,
) -> GlfwGate {
    let note = same_name_other_face.then_some(format!(
        "窗口层：机器上那颗同名的 `liblwjgl.so` 是 LWJGL 3 的 core，没有 LWJGL 2 的判据符号 \
         {}，这一代要的是本仓库为 bionic 重编的那一颗（P2-B，还没产出）",
        LWJGL2_MARKERS.join(" / ")
    ));
    door_gate(
        probed,
        tier,
        "liblwjgl.so",
        "LWJGL 2 那一代（1.7.10 – 1.12.2）",
        note.as_deref(),
    )
}

fn door_gate(
    probed: &[(String, bool)],
    tier: Option<&Resolution>,
    lib_name: &str,
    era: &str,
    extra: Option<&str>,
) -> GlfwGate {
    // 借用来判，别把 String 搬进元组：后面还要用 `glfw.is_none()` 决定报哪条缺口。
    let found: Option<&str> = probed.iter().find(|(_, ok)| *ok).map(|(path, _)| path.as_str());
    let desktop_gl = tier.map(|res| res.usable && res.desktop_gl).unwrap_or(false);
    if let (Some(path), true) = (found, desktop_gl) {
        return GlfwGate::Ready(path.to_string());
    }
    let mut blockers: Vec<String> = Vec::new();
    if !desktop_gl {
        blockers.push(match tier {
            None => "桌面 GL：没选出可用的渲染档位".to_string(),
            Some(res) if !res.usable => format!(
                "桌面 GL：档位 {} 缺 {} 项文件，这一档不可用",
                res.id,
                res.missing.len()
            ),
            Some(res) => format!("桌面 GL：档位 {} 只发 OpenGL ES，给不了 MC 要的桌面 GL 入口点", res.id),
        });
    }
    if found.is_none() {
        let searched = if probed.is_empty() {
            "一个位置都没探到（natives 目录是空的？）".to_string()
        } else {
            format!("{} 个位置：{}", probed.len(), probed.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join("、"))
        };
        blockers.push(format!("窗口层：没有能加载的 {lib_name}，查过 {searched}"));
    }
    let mut text = format!(
        "{era} 还差 {} 样：{}",
        blockers.len(),
        blockers.join("；")
    );
    // 补的那条不是「第 N 样」，是「为什么同名那颗不算」，所以数在句子外面。
    if let Some(extra) = extra {
        text.push('；');
        text.push_str(extra);
    }
    GlfwGate::Missing(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_prefix(root: &Path, files: &[&str]) {
        for rel in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
            std::fs::write(&path, b"ELF").expect("write");
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 断言里的路径要按和代码一样的方式拼出来：主机是 Windows 时 `Path::join` 上反斜杠、
    /// 模板里的相对路径又是正斜杠，写成字符串常量拼 `/` 测的就不是逻辑而是分隔符了。
    fn joined(root: &Path, rel: &str) -> String {
        root.join(rel).to_string_lossy().to_string()
    }

    /// 档位表里的 `{prefix}/lib/…` 是字符串拼接（设备上本来就是 `/`），`joined` 走的是 `Path::join`
    /// （主机是 Windows 时给 `\`）。比的是同一个位置，比较前把分隔符归一，否则这条断言只在
    /// Linux 上成立——那种「换台机器就红」的测试留不住。
    fn same_path(a: &str, b: &str) -> bool {
        a.replace('\\', "/") == b.replace('\\', "/")
    }

    #[test]
    fn select_puts_gl4es_first_and_honours_the_forced_id() {
        // P1-4 的两件事在同一个用例里：表序（gl4es 排第一，zink 那三档往后）和现场点名的口子
        // （`debug.aurora.renderer`，同一台机换档位不用重出包——test22 垫片三档就是这么一次验完的）。
        let store = temp("renderer-select");
        let root = store.join("renderer");
        fake_prefix(&root, &["lib/libGL.so.1"]);
        let sel = select(
            &store.to_string_lossy(),
            Some("aarch64"),
            WindowBackend::Glfw,
            "auto",
        )
        .expect("aarch64 有表");
        let chosen = sel.chosen.expect("gl4es 就位就该选出档位");
        assert_eq!(chosen.id, "gl4es");
        assert!(chosen.desktop_gl, "选中它的理由就是能给桌面 GL");
        // 强制那一档即使不可用也照原样返回：A/B 的时候「这一档在这台机器上缺什么」就是要看的东西。
        let forced = select(
            &store.to_string_lossy(),
            Some("aarch64"),
            WindowBackend::Glfw,
            "zink",
        )
        .expect("aarch64 有表");
        assert_eq!(forced.chosen.as_ref().map(|r| r.id.as_str()), Some("zink"));
        assert!(!forced.chosen.as_ref().unwrap().usable);
        std::fs::remove_dir_all(&store).ok();
    }

    #[test]
    fn zink_needs_the_mesa_vendor_dispatch_not_just_libgl() {
        let root = temp("renderer-zink");
        // 只有 glvnd、没有 mesa 的 EGL vendor 时，libGL.so 会加载成功但画不出东西——
        // 这一档必须直接判不可用，不能让用户以为是 GPU 不支持。
        fake_prefix(
            &root,
            &[
                "lib/libGL.so",
                "lib/libGLdispatch.so",
                "lib/libGLX.so",
                "lib/libEGL.so",
            ],
        );
        let profile = PROFILES.iter().find(|p| p.id == "zink").unwrap();
        let out = resolve(profile, &[root.clone()], "aarch64");
        assert!(!out.usable);
        assert!(
            out.missing
                .iter()
                .any(|m| m.ends_with("libEGL_mesa.so") && !m.contains("libGL.so")),
            "缺的应该是 mesa 那几项，实际 {:?}",
            out.missing
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// 音频与 GL 档位正交：有 bionic openal 就下发 `org.lwjgl.openal.libname`，
    /// 没有时既不写属性、也不把它算进「缺项」——没声音是可用的降级，不该拖垮整档。
    #[test]
    fn openal_is_wired_when_present_and_never_blocks_a_tier() {
        let root = temp("renderer-openal");
        fake_prefix(
            &root,
            &[
                "lib/libGL.so",
                "lib/libGLdispatch.so",
                "lib/libGLX.so",
                "lib/libEGL.so",
                "lib/libEGL_mesa.so",
                "lib/dri/zink_dri.so",
                "share/glvnd/egl_vendor.d/50_mesa.json",
            ],
        );
        let profile = PROFILES.iter().find(|p| p.id == "zink").unwrap();
        let out = resolve(profile, &[root.clone()], "aarch64");
        assert!(out.usable, "满配 zink 不该被音频缺项拖垮：{:?}", out.missing);
        assert!(
            !out.props.iter().any(|(k, _)| k == "org.lwjgl.openal.libname"),
            "没有 libopenal.so 时不能凭空指一条路径"
        );

        fake_prefix(&root, &["lib/libopenal.so"]);
        let out = resolve(profile, &[root.clone()], "aarch64");
        assert_eq!(
            out.props
                .iter()
                .find(|(k, _)| k == "org.lwjgl.openal.libname")
                .map(|(_, v)| v.as_str()),
            Some(joined(&root, "lib/libopenal.so").as_str()),
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolved_zink_points_lwjgl_at_absolute_paths() {
        let root = temp("renderer-ok");
        let all: Vec<&str> = PROFILES
            .iter()
            .find(|p| p.id == "zink")
            .unwrap()
            .needs
            .to_vec();
        fake_prefix(&root, &all);
        let profile = PROFILES.iter().find(|p| p.id == "zink").unwrap();
        let out = resolve(profile, &[root.clone()], "aarch64");
        assert!(out.usable, "缺 {:?}", out.missing);
        // JNI 那边是逐条 setProperty，所以这里要的就是键值对，不是命令行形式。
        assert_eq!(
            out.props
                .iter()
                .find(|(key, _)| key == "org.lwjgl.opengl.libname")
                .map(|(_, value)| value.clone()),
            Some(joined(&root, "lib/libGL.so"))
        );
        assert!(out
            .props
            .iter()
            .any(|(key, _)| key == "org.lwjgl.egl.libname"));
        // 属性只给绝对路径，LWJGL 才不会再按 soname 去搜一遍。
        let root_text = root.to_string_lossy().to_string();
        assert!(out
            .props
            .iter()
            .filter(|(key, _)| key.ends_with(".libname"))
            .all(|(_, value)| value.starts_with(&root_text)));
        // 属性表里不许有模板残留（`{prefix}` 没换掉就会原样下发给 JVM）。
        assert!(!out.props.iter().any(|(_, value)| value.contains('{')));
        let env = out
            .env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(env.contains("GALLIUM_DRIVER=zink"));
        assert!(env.contains("MESA_GL_VERSION_OVERRIDE=4.6COMPAT"));
        assert!(env.contains(&format!("LIBGL_DRIVERS_PATH={}/lib/dri", root.display())));
        assert!(!env.contains('{'), "占位符没替换干净：{env}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn icd_manifest_follows_the_device_abi() {
        let root = temp("renderer-icd");
        // 32 位机器上的清单名是 lvp_icd.arm.json，写死 aarch64 会让 armv7 永远报缺文件。
        fake_prefix(
            &root,
            &[
                "lib/libGL.so",
                "lib/libGLdispatch.so",
                "lib/libEGL.so",
                "lib/libEGL_mesa.so",
                "lib/dri/zink_dri.so",
                "lib/libvulkan.so",
                "lib/libvulkan_lvp.so",
                "share/vulkan/icd.d/lvp_icd.arm.json",
            ],
        );
        let profile = PROFILES.iter().find(|p| p.id == "llvmpipe").unwrap();
        let out = resolve(profile, &[root.clone()], "arm");
        assert!(out.usable, "缺 {:?}", out.missing);
        let icd = out
            .env
            .iter()
            .find(|(k, _)| k == "VK_ICD_FILENAMES")
            .map(|(_, v)| v.clone())
            .expect("llvmpipe 必须给出 ICD 清单");
        assert!(icd.ends_with("lvp_icd.arm.json"), "实际 {icd}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn nothing_is_claimed_ready_for_the_sdl_window_layer() {
        let root = temp("renderer-sdl");
        for profile in PROFILES {
            fake_prefix(
                &root,
                &profile
                    .needs
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>(),
            );
        }
        let list = evaluate(&[root.clone()], "aarch64");
        // 26.3+ 换 SDL：现在一档都顶不住，pick 必须老实返回 None，而不是退回第一个凑数。
        assert_eq!(
            pick(&list, WindowBackend::Sdl, "auto").map(|item| item.id.clone()),
            None
        );
        // GLFW 与 LWJGL 2 两代都要桌面 GL，满配时 auto 取的是表里第一个可用档 = gl4es。
        // 这一条同时钉住「gl4es 升第一档」：Mesa 那三档还要 X11/Wayland 显示服务，不该抢在前面。
        for backend in [WindowBackend::Glfw, WindowBackend::Lwjgl2] {
            assert_eq!(
                pick(&list, backend, "auto").map(|item| item.id.as_str()),
                Some("gl4es"),
                "{} 这一代该先取 gl4es",
                backend.label()
            );
        }
        // 指定 id 时哪怕不可用也返回它——用户手动选的就是要看失败原因。
        let forced = pick(&list, WindowBackend::Sdl, "angle");
        assert_eq!(forced.map(|item| item.id.as_str()), Some("angle"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn gl4es_tier_expects_exactly_the_shipped_library() {
        // 这一档的形状跟着**真编出来的产物**走，不是跟着计划走：scripts/gl4es-pack.sh 的产物只有
        // SONAME `libGL.so.1` 一颗（读的是它的 DT_NEEDED：libm / libdl / libc，没有 EGL 依赖），
        // 所以 needs 里不能有第二颗，egl 也不能填——填了就等于永远缺一项、整档判死。
        let profile = PROFILES.iter().find(|p| p.id == "gl4es").unwrap();
        assert_eq!(profile.gl, "libGL.so.1");
        assert_eq!(profile.egl, "");
        assert_eq!(profile.needs, &["lib/libGL.so.1"]);
        assert!(profile.desktop_gl);
        let root = temp("renderer-gl4es");
        fake_prefix(&root, &["lib/libGL.so.1"]);
        let out = resolve(profile, &[root.clone()], "aarch64");
        assert!(out.usable, "缺 {:?}", out.missing);
        assert_eq!(
            out.props
                .iter()
                .find(|(k, _)| k == "org.lwjgl.opengl.libname")
                .map(|(_, v)| v.as_str()),
            Some(joined(&root, "lib/libGL.so.1").as_str()),
            "GL 入口点要指到自编那颗"
        );
        assert!(
            !out.props.iter().any(|(k, _)| k == "org.lwjgl.egl.libname"),
            "gl4es 自己按名字开系统 libEGL.so，指一条它不读的路径只会把日志弄脏"
        );
        // LWJGL 2 那一代在原生层内部开 libGL，绝对路径只能走这条环境变量；{prefix} 要展开干净。
        let gl_lib = out
            .env
            .iter()
            .find(|(k, _)| k == "AURORA_GL_LIB")
            .map(|(_, v)| v.clone())
            .expect("gl4es 档必须给出 AURORA_GL_LIB");
        assert!(
            same_path(&gl_lib, &joined(&root, "lib/libGL.so.1")),
            "{gl_lib} vs {found}",
            found = joined(&root, "lib/libGL.so.1")
        );
        assert!(!gl_lib.contains('{'));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn mesa_tiers_do_not_advertise_a_window_without_a_display_server() {
        // 三档 Mesa 都只在全集齐时可用，而「齐了」不等于「建得出窗口」：note 里必须写明还要
        // X11/Wayland 显示服务，否则用户装完 Termux 的 mesa 包会以为万事俱备。
        for id in ["zink", "turnip", "llvmpipe"] {
            let profile = PROFILES.iter().find(|p| p.id == id).unwrap();
            assert!(
                profile.note.contains("X11/Wayland"),
                "{id} 的 note 没写显示服务这件事：{}",
                profile.note
            );
            assert!(
                !profile.props.iter().any(|(k, _)| *k == "glfwstub.initEgl"),
                "{id} 还在下发 glfwstub.initEgl——那是上游自研 glfw 垫片的键，LWJGL 官方 Java 层不读"
            );
        }
    }

    #[test]
    fn lwjgl2_props_are_filtered_because_that_generation_reads_none_of_them() {
        let all = vec![
            ("org.lwjgl.librarypath".to_string(), "/n".to_string()),
            ("org.lwjgl.opengl.libname".to_string(), "/r/lib/libGL.so.1".to_string()),
            ("org.lwjgl.egl.libname".to_string(), "libEGL.so".to_string()),
            ("org.lwjgl.opengl.contextAPI".to_string(), "EGL".to_string()),
            ("org.lwjgl.util.Debug".to_string(), "true".to_string()),
            ("AURORA_GL_LIB".to_string(), "/r/lib/libGL.so.1".to_string()),
        ];
        // LWJGL 3 两代原样下发。
        for backend in [WindowBackend::Glfw, WindowBackend::Sdl] {
            assert_eq!(props_for(backend, &all).len(), all.len());
        }
        let kept = props_for(WindowBackend::Lwjgl2, &all);
        let keys: Vec<&str> = kept.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            // 只剩 LWJGL 2 真读的这两条 + 我们自己的约定；`.libname` 和 `contextAPI` 那三条
            // 在 2.9.x 的整个 jar 里一个都找不到读的代码。
            vec!["org.lwjgl.librarypath", "org.lwjgl.util.Debug", "AURORA_GL_LIB"]
        );
    }

    #[test]
    fn library_path_appends_instead_of_replacing() {
        let path = library_path(
            "/data/user/0/org.example/files/android-runtime/libs",
            &[
                "/data/data/com.termux/files/usr/lib".to_string(),
                "/system/lib64".to_string(),
            ],
        );
        assert_eq!(
            path,
            "/data/user/0/org.example/files/android-runtime/libs:\
             /data/data/com.termux/files/usr/lib:/system/lib64"
        );
        // 重复项去掉，顺序保持：linker 是按顺序找第一个的。
        assert_eq!(
            library_path("/a", &["/a".to_string(), "/b".to_string()]),
            "/a:/b"
        );
        let dirs = system_dirs("aarch64");
        assert!(dirs.contains(&"/system/lib64".to_string()));
        assert!(dirs.contains(&"/system/lib64/egl".to_string()));
        // 32 位的系统库在 /system/lib，追加 lib64 等于什么都没加。
        let arm = system_dirs("arm");
        assert_eq!(
            arm,
            vec![
                "/system/lib".to_string(),
                "/vendor/lib".to_string(),
                "/system/lib/egl".to_string()
            ]
        );
        assert!(!arm.iter().any(|d| d.contains("lib64")));
    }

    #[test]
    fn store_dir_precedes_the_termux_prefix() {
        let roots = prefix_roots("/data/x/files/android-runtime", None);
        assert_eq!(roots.len(), 2);
        // 我们那份按 Termux 的 $PREFIX 形状摆放，表里的相对路径才能两边通用。
        assert_eq!(
            roots[0],
            PathBuf::from("/data/x/files/android-runtime").join("renderer"),
            "自己那份要排在 Termux 之前，否则同名 libGL.so 被机器上任意一份顶掉"
        );
        assert!(roots[1]
            .to_string_lossy()
            .ends_with("com.termux/files/usr"));
        // 没有 store 时只剩 Termux 一条，不能塞空路径进去。
        assert_eq!(prefix_roots("", Some("/prefix")).len(), 1);
        assert_eq!(
            prefix_roots("", Some("/prefix"))[0],
            PathBuf::from("/prefix")
        );
    }

    #[test]
    fn summary_says_the_sdl_generation_needs_no_tier() {
        // 空目录：什么 preset 都不成立。SDL 那一代这时**不能**报「没有能顶住窗口层的档位」——
        // test24 真机就是一个档位都没下发却出了帧，窗口层是 APK 自带的 libSDL3.so。
        let roots = vec![PathBuf::from("/nonexistent-prefix-dir-9z")];
        let list = evaluate(&roots, "aarch64");
        let line = summary(None, &list, WindowBackend::Sdl);
        assert!(line.contains("SDL"), "实际 {line}");
        assert!(line.contains("libSDL3.so"), "实际 {line}");
        assert!(line.contains(&format!("{} 档", PROFILES.len())), "实际 {line}");
        assert!(!line.contains("没有能顶住"), "SDL 那行读起来像失败：{line}");
        // 「缺 0 项」和「顶不住」挤在一句话里是自己打自己，文件齐的要写成文件齐。
        assert!(line.contains("system-gles文件齐"), "实际 {line}");
        assert!(!line.contains("缺0项"), "实际 {line}");
        // GLFW 那侧 system-gles 什么都不缺，永远可用——它的价值是让游戏自己报缺哪个符号。
        let glfw = pick(&list, WindowBackend::Glfw, "auto").expect("system-gles 应该总是可用");
        assert_eq!(glfw.id, "system-gles");
        // 给用户看的那行用中文名，不用内部 id——它会直接出现在实例日志和发布说明里。
        assert!(summary(Some(glfw), &list, WindowBackend::Glfw).contains("系统 GLES"));
        // GLFW 那一代没档可用是真的进不去（桌面 GL 建不出上下文，test11 的 EGL_BAD_ATTRIBUTE），
        // 所以那侧保留「没有能顶住」的写法。
        assert!(summary(None, &[], WindowBackend::Glfw).contains("没有能顶住"));
    }

    #[test]
    fn window_layer_comes_from_the_version_jar_list() {
        // 三个窗口层各对应一段实测版本 JSON 的模块清单——这是三家上游共同的停步点，
        // 判错方向就会把「窗口后端换家」误诊成「GPU 不行」。
        assert_eq!(
            WindowBackend::from_jars(["/jars/lwjgl-sdl-3.4.3-mojang.jar"].into_iter()),
            WindowBackend::Sdl
        );
        assert_eq!(
            WindowBackend::from_jars(
                ["/jars/lwjgl-glfw-3.4.1.jar", "org.lwjgl:lwjgl:3.4.1"].into_iter()
            ),
            WindowBackend::Glfw
        );
        // 1.7.10 / 1.12.2 的 JSON 里是 org.lwjgl.lwjgl:lwjgl:2.x（外加 lwjgl-platform 的分平台
        // natives），既不提 glfw 也不提 sdl：这一代要的是自制 liblwjgl.so，不是窗口层垫片。
        assert_eq!(
            WindowBackend::from_jars(
                [
                    "org.lwjgl.lwjgl:lwjgl:2.9.1",
                    "org.lwjgl.lwjgl:lwjgl_util:2.9.1",
                    "org.lwjgl.lwjgl:lwjgl-platform:2.9.1:natives-linux",
                ]
                .into_iter()
            ),
            WindowBackend::Lwjgl2
        );
        assert_eq!(
            WindowBackend::from_jars(["/repo/org/lwjgl/lwjgl/lwjgl/2.9.4-nightly-20150209/lwjgl-2.9.4-nightly-20150209.jar"].into_iter()),
            WindowBackend::Lwjgl2
        );
        // 模块名不能顶替核心名：lwjgl-glfw-3.1.6 里那段 "lwjgl-" 后面跟的是 `glfw`，读不出大版本。
        assert_eq!(lwjgl_core_major("lwjgl-glfw-3.1.6.jar"), None);
        assert_eq!(lwjgl_core_major("lwjgl_util-2.9.1.jar"), None);
        assert_eq!(lwjgl_core_major("lwjgl-3.4.3-mojang.jar"), Some(3));
        assert_eq!(lwjgl_core_major("org.lwjgl.lwjgl:lwjgl:2.9.1"), Some(2));
        // 仓库目录里 `…/lwjgl/2.9.1/lwjgl-2.9.1.jar` 那种路径，剥掉目录段之后仍然认得出。
        assert_eq!(
            lwjgl_core_major("C:/libs/org/lwjgl/lwjgl/2.9.1/lwjgl-2.9.1.jar"),
            Some(2)
        );
        // 1.12.2 同时带 2.9.4 与 2.9.2 两份核心，认出的仍然是 LWJGL 2 那一代。
        assert_eq!(
            WindowBackend::from_jars(
                [
                    "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209",
                    "org.lwjgl.lwjgl:lwjgl:2.9.2-nightly-20140822",
                ]
                .into_iter()
            ),
            WindowBackend::Lwjgl2
        );
        // 两个都认不出（自带窗口层的加载器）时按 GLFW 处理，那是覆盖面更广的一档。
        assert_eq!(WindowBackend::from_jars(["asm-commons.jar"].into_iter()), WindowBackend::Glfw);
        assert_eq!(WindowBackend::Sdl.label(), "SDL");
        assert_eq!(WindowBackend::Lwjgl2.label(), "LWJGL 2");
    }

    fn tier(id: &str, usable: bool, desktop_gl: bool) -> Resolution {
        Resolution {
            id: id.to_string(),
            label: id.to_string(),
            usable,
            found: Vec::new(),
            missing: Vec::new(),
            env: Vec::new(),
            props: Vec::new(),
            sdl_ready: false,
            desktop_gl,
            note: String::new(),
        }
    }

    #[test]
    fn glfw_candidates_try_the_sonames_before_any_path() {
        let list = glfw_candidates("/data/local/tmp/natives", &["/prefix/lib".to_string(), "/system/lib64".to_string()]);
        // 裸 soname 排最前：装在 nativeLibraryDir 的那颗只有走这个名字才和 Java 侧用的是同一份实例。
        assert_eq!(&list[..2], ["libglfw.so", "libglfw.so.3"]);
        assert!(list.iter().any(|p| p == "/prefix/lib/libglfw.so"));
        assert!(list.iter().any(|p| p == "/system/lib64/libglfw.so.3"));
        let empty = glfw_candidates("", &["".to_string(), "/a".to_string()]);
        // 空目录要跳过：拼出 "/libglfw.so" 这种「根目录刚好有颗 glfw」的假候选最难查。
        assert!(
            !empty.iter().any(|p| p == "/libglfw.so" || p == "/libglfw.so.3"),
            "空目录拼出的「根目录里刚好有颗 glfw」不该进表：{empty:?}"
        );
        assert_eq!(empty.len(), 4, "裸名两颗 + /a 两颗：{empty:?}");
        // 这些串是设备侧 dlopen 吃的，必须始终是 `/`，不能跟着主机分隔符走。
        assert!(list.iter().all(|p| !p.contains('\\')));
    }

    #[test]
    fn glfw_gate_needs_both_the_window_layer_and_desktop_gl() {
        let probed = vec![
            ("libglfw.so".to_string(), false),
            ("/prefix/lib/libglfw.so".to_string(), true),
        ];
        // 两样都有才放行，属性值是真正 dlopen 到的那一个（不是候选里第一个）。
        match glfw_gate(&probed, Some(&tier("zink", true, true))) {
            GlfwGate::Ready(path) => assert_eq!(path, "/prefix/lib/libglfw.so"),
            GlfwGate::Missing(why) => panic!("zink + 探到的 glfw 应该放行，实际：{why}"),
        }
        // 有 glfw 但档位只发 GLES：拦，而且要说清楚拦的是桌面 GL，不是 glfw。
        let why = match glfw_gate(&probed, Some(&tier("angle", true, false))) {
            GlfwGate::Ready(_) => panic!("ANGLE 只发 GLES，不该放行"),
            GlfwGate::Missing(why) => why,
        };
        assert!(why.contains("只发 OpenGL ES"), "{why}");
        assert!(
            !why.contains("没有能加载的 libglfw.so"),
            "glfw 已经探到了，不该再报缺它：{why}"
        );
        // 两样都缺时要一条不漏地列出来——「还差几样」是真机上决定下一步装什么的信息。
        let both = match glfw_gate(&[("libglfw.so".to_string(), false)], Some(&tier("system-gles", true, false))) {
            GlfwGate::Ready(_) => panic!("两颗都没有，不该放行"),
            GlfwGate::Missing(why) => why,
        };
        assert!(both.contains("还差 2 样"), "{both}");
        assert!(both.contains("libglfw.so"), "{both}");
        // 没选出档位（x86 机器 / 一档都不完整）也是拦，不是拿 nil 当可用。
        assert!(matches!(glfw_gate(&probed, None), GlfwGate::Missing(_)));
        assert!(matches!(glfw_gate(&probed, Some(&tier("zink", false, true))), GlfwGate::Missing(_)));
    }

    #[test]
    fn glfw_gate_lists_every_path_it_probed() {
        // 拒绝的措辞必须把查过的位置原样吐出来：真机上「文件明明在」和「根本没装」是两件事。
        let probed: Vec<(String, bool)> = glfw_candidates("/n", &["/p/lib".to_string()])
            .into_iter()
            .map(|p| (p, false))
            .collect();
        let why = match glfw_gate(&probed, Some(&tier("zink", true, true))) {
            GlfwGate::Ready(_) => panic!("一颗都没开起来不该放行"),
            GlfwGate::Missing(why) => why,
        };
        assert!(why.contains(&format!("{} 个位置", probed.len())), "{why}");
        for (path, _) in &probed {
            assert!(why.contains(path.as_str()), "缺了 {path}：{why}");
        }
        // 候选表是空的（natives 目录没传进来）也要说人话，别写「查过 ：」这种断句。
        let none = match glfw_gate(&[], Some(&tier("zink", true, true))) {
            GlfwGate::Missing(why) => why,
            GlfwGate::Ready(_) => panic!("没探过任何东西"),
        };
        assert!(none.contains("一个位置都没探到"), "{none}");
    }

    #[test]
    fn lwjgl2_generation_is_not_held_to_the_glfw_door() {
        assert!(jars_reference_glfw(["lwjgl-glfw-3.4.3-mojang.jar", "lwjgl-3.4.3.jar"].into_iter()));
        // LWJGL 2 那一代自带窗口层，没有 glfw 这一说；拿这一代的门槛拦它是凭空加墙。
        assert!(!jars_reference_glfw(["lwjgl-2.9.4-nightly-20150209.jar", "asm-commons.jar"].into_iter()));
        assert!(!jars_reference_glfw(std::iter::empty()));
        // 但它有自己的门：整颗 liblwjgl.so（本仓库重编的 LWJGL 2 原生层），缺了要当场说，
        // 不能让 26.4.1 形状的九库预检去报「缺 libSDL3.so」——那是把没做的事说成做错的事。
        let names = [
            "org.lwjgl.lwjgl:lwjgl:2.9.1",
            "org.lwjgl.lwjgl:lwjgl-platform:2.9.1:natives-linux",
        ];
        assert_eq!(WindowBackend::from_jars(names.into_iter()), WindowBackend::Lwjgl2);
        assert!(!jars_reference_glfw(names.into_iter()));
    }

    #[test]
    fn lwjgl2_door_names_the_shim_and_the_translation_layer() {
        // 名字钉死 liblwjgl.so（不带 64）：理由写在 `lwjgl2_candidates` 的注释里，判据是
        // org.lwjgl.Sys 的字节码，不是猜的。
        let list = lwjgl2_candidates("/data/x/natives/1.7.10", &["/system/lib64".to_string()]);
        assert_eq!(&list[..2], ["liblwjgl.so", "liblwjgl64.so"]);
        assert!(list.contains(&"/data/x/natives/1.7.10/liblwjgl.so".to_string()));
        assert!(list.iter().all(|p| !p.contains('\\')));
        // 两样缺一不可：垫片在、桌面 GL 没有（system-gles 只发 ES）→ 拦，并且两条都列出来。
        let probed = vec![("/data/x/natives/1.7.10/liblwjgl.so".to_string(), true)];
        let why = match lwjgl2_gate(&probed, Some(&tier("system-gles", true, false)), false) {
            GlfwGate::Ready(_) => panic!("只有 ES 入口点，1.7.10 建不出上下文"),
            GlfwGate::Missing(why) => why,
        };
        assert!(why.contains("LWJGL 2 那一代（1.7.10 – 1.12.2）"), "{why}");
        assert!(why.contains("还差 1 样"), "{why}");
        // 同名那颗不是这一代的窗口层（APK 里随装的 liblwjgl.so 是 LWJGL 3 的 core）：要多说一句
        // 「机器上有同名但不是它」，否则读日志的人会以为文件已经在手机上了。
        let why = match lwjgl2_gate(&[("liblwjgl.so".to_string(), false)], Some(&tier("gl4es", true, true)), true) {
            GlfwGate::Ready(_) => panic!("一颗都没开起来不该放行"),
            GlfwGate::Missing(why) => why,
        };
        assert!(why.contains("liblwjgl.so"), "{why}");
        assert!(!why.contains("libglfw.so"), "{why}");
        assert!(why.contains("LWJGL 3 的 core"), "{why}");
        for marker in LWJGL2_MARKERS {
            assert!(why.contains(marker), "拒绝理由里没列判据符号 {marker}：{why}");
        }
        // 那句补充不算「样」：缺口只有窗口层一样，多说的一行是解释。
        assert!(why.contains("还差 1 样"), "{why}");
        assert_eq!(why.matches("还差").count(), 1, "{why}");
        // 两样都有才放行。
        assert!(matches!(
            lwjgl2_gate(&probed, Some(&tier("gl4es", true, true)), false),
            GlfwGate::Ready(_)
        ));
    }

    #[test]
    fn lwjgl2_face_needs_every_marker_not_just_the_file_name() {
        // LWJGL 3 的 core 里这三颗都查不到（实测 1,980 个 Java_org_lwjgl* 导出中没有
        // LinuxDisplay / GLContext），所以「有符号」不能只满足一颗，否则名字相近的库会蒙过去。
        let markers: Vec<&str> = LWJGL2_MARKERS.to_vec();
        assert!(lwjgl2_face(|_| true), "标记表本身不该自相矛盾");
        for drop in 0..markers.len() {
            let hit = |name: &str| markers.iter().enumerate().any(|(i, m)| *m == name && i != drop);
            assert!(!lwjgl2_face(hit), "少一颗 {} 就该判不是 LWJGL 2 的窗口层", markers[drop]);
        }
        assert!(!lwjgl2_face(|_| false));
        assert!(!markers.is_empty());
        // 判据符号取自 javap 的真实方法名，写错一个字节这条门就永远返回 false。
        for m in &markers {
            assert!(m.starts_with("Java_org_lwjgl_opengl_"), "{m} 不是 LWJGL 2 的 JNI 命名");
        }
    }

    #[test]
    fn only_the_translating_tiers_claim_desktop_gl() {
        // 桌面 GL 这一位是档位的固有属性，写错就等于把「进不去」报成「进得去」。
        let gl = |id: &str| PROFILES.iter().find(|p| p.id == id).unwrap().desktop_gl;
        for id in ["zink", "turnip", "llvmpipe", "gl4es"] {
            assert!(gl(id), "{id} 该有桌面 GL");
        }
        for id in ["angle", "system-gles"] {
            assert!(!gl(id), "{id} 只发 GLES，不该声称有桌面 GL");
        }
    }
}
