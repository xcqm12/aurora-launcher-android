//! 通用进程内启动机器：真 classpath → URLClassLoader → 反射 `main`，跑在 EGL 已 current 的
//! Surface 线程上。
//!
//! 这一版不分版本、不装游戏：它只回答「这台机器上，从我们自己的进程走到 Minecraft 的
//! `main` 还差哪几步」，并把第一次真实报错原样读回来。所以每个阶段都单独记账，
//! 失败了也保留前面已经过的阶段——`UnsupportedClassVersionError` 和「classpath 根本不全」
//! 是两条完全不同的路，混成一句「启动失败」就白跑了。
//!
//! 线程模型是硬约束：LWJGL 的 EGL 后端要求上下文与调用线程同生共死，而 Surface 到手时
//! `android_gl` 已经在那条线程上 `eglMakeCurrent` 成功过。所以任务不自己起线程，
//! 而是排进 `android_gl::boot_on_surface`，由渲染线程在拿到上下文之后调用。
//! 代价是 `main` 同步跑在那条线程上：游戏真跑起来时这一页会一直占着，退出只能杀进程。

use serde::Serialize;

/// 一次尝试的结果。`ok` 只代表「已排上队」，Java 侧各阶段的结论写在渲染探测那行里。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BootAttempt {
    pub ok: bool,
    pub stage: String,
    pub message: String,
    pub detail: String,
    pub running_java: String,
    pub plan: Option<crate::launch::AndroidPlan>,
}

/// 上一次 Surface 线程跑出来的 Java 侧结论。命令是异步返回的（排队 → Surface → 反射调用），
/// 前端拿不到返回值，只能事后读这条。
#[cfg(target_os = "android")]
static RESULT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// 结论落盘的位置。`main` 跑起来之后游戏一退出，`System.exit` 会把整个启动器进程一起带走
/// ——这是进程内起 JVM 的固有代价——内存里那条 RESULT 也就跟着没了，下次打开启动器只能显示
/// 「没有结论」。所以除了内存，还写进运行层目录，重开进程后读得回来。
#[cfg(target_os = "android")]
fn result_file(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    crate::android_runtime::runtime_root(app)
        .ok()
        .map(|root| root.join("boot-result.txt"))
}

#[cfg(target_os = "android")]
fn set_result(text: &str, file: Option<&std::path::Path>) {
    *RESULT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = text.to_string();
    // release 包不可调试，logcat 是唯一能当场看到结论的地方；落盘那份是给下一次进程看的。
    println!("[aurora-boot] 游戏线程结论：{text}");
    if let Some(path) = file {
        let _ = std::fs::write(path, text.as_bytes());
    }
}

#[cfg(target_os = "android")]
pub(crate) fn last_result(app: &tauri::AppHandle) -> String {
    let mem = RESULT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if !mem.is_empty() {
        return mem;
    }
    match result_file(app) {
        Some(path) => std::fs::read_to_string(path).unwrap_or_default(),
        None => String::new(),
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn last_result(_app: &tauri::AppHandle) -> String {
    String::new()
}

/// 入口：先出计划，再起 JVM，最后把反射调用交给 Surface 线程。
/// 桌面端不排队（那边是子进程管线），只把计划带回去。
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
pub(crate) fn attempt(
    app: &tauri::AppHandle,
    ctx: &crate::launch::LaunchContext,
) -> BootAttempt {
    let mut out = BootAttempt::default();
    #[cfg(target_os = "android")]
    set_result("", result_file(app).as_deref());
    out.stage = "计划".into();
    let plan = match crate::launch::plan_android(ctx) {
        Ok(plan) => plan,
        Err(error) => {
            out.message = error;
            return out;
        }
    };
    let mut classpath = Vec::with_capacity(plan.classpath.len() + 1);
    if !plan.client_jar.is_empty() {
        classpath.push(plan.client_jar.clone());
    }
    classpath.extend(plan.classpath.iter().cloned());
    out.detail = plan.notes.join(" ");
    out.plan = Some(plan.clone());
    if classpath.is_empty() {
        out.stage = "classpath".into();
        out.message = format!(
            "版本 {} 的 jar 一个都不在磁盘上（缺 {} 个库）。这个实例还没装完，先去「安装包」页面安装游戏版本或加载器。",
            plan.version_id,
            plan.missing.len()
        );
        return out;
    }
    #[cfg(not(target_os = "android"))]
    {
        out.stage = "平台".into();
        out.message = format!(
            "计划已算出：{} 个 jar、mainClass {}、要求 Java {}。桌面端走子进程管线，进程内启动链只在安卓上有效。",
            classpath.len(),
            plan.main_class,
            plan.required_java
        );
        out
    }
    #[cfg(target_os = "android")]
    boot_android(app, plan, classpath, out)
}

/// 无窗口地在本进程 JVM 里跑一个 Java `main`，只给「装加载器」这一步用。
///
/// 为什么需要它：官方 Forge / NeoForge 安装器要生成的那颗 patched jar（`*-client.jar`）
/// 镜像上下载不到，只能由安装器 profile 里的 processor 现算。而手机里没有可执行的
/// `java`，`Command::new(java)` 这条路天生走不通，所以把 processor 的 main 直接搬进
/// 我们已经跑通的进程内 JVM——`boot_body` 本来就是「classpath + 主类 + 参数」的通用机器，
/// 这里只是把它的调用方从游戏换成安装工具。
///
/// 不走 `boot_on_sdl`：这些工具只读写文件，不碰 EGL/窗口，占着 SDL 线程反而会把
/// 界面卡住几十秒。也不调安装器自己的 `SimpleInstaller.main`——它在收尾时 `System.exit`
/// （1.20.1 那颗 jar 反编译里有两处），进程内 JVM 一 exit 整个启动器就跟着没了。
#[cfg(target_os = "android")]
pub(crate) fn run_java_headless(
    app: &tauri::AppHandle,
    required_java: u32,
    classpath: &[String],
    main_class: &str,
    args: &[String],
    sys_props: &[(String, String)],
) -> Result<String, String> {
    let java_home = crate::android_runtime::installed_java_home(app, required_java)?;
    let home = java_home.display().to_string();
    // 刻意不压 -Xmx：一个进程只能有一个 JVM，谁先建起来谁的堆就一路用到底。
    // 安装完在同一进程里点「启动」是常态，这里写成 1024m 会把游戏也圈进 1 GB。
    let mut extra = vec!["-Djava.awt.headless=true".to_string()];
    extra.extend(
        sys_props
            .iter()
            .map(|(key, value)| format!("-D{key}={value}")),
    );
    let vm = crate::android_runtime::ensure_jvm(&java_home, &crate::android_runtime::default_opts(&home, &extra))?;
    // Java 侧的属性在 `boot_body` 里逐条 setProperty；headless 这条已经在 VM 参数里了，
    // 这里再发一次是给它兜底（`java.awt.headless` 是懒读的）。
    let mut props: Vec<(String, String)> = sys_props.to_vec();
    props.push(("java.awt.headless".to_string(), "true".to_string()));
    println!(
        "[aurora-boot] 安装工具启动：{main_class}（{} 个 jar，{} 个参数）",
        classpath.len(),
        args.len()
    );
    let text = boot_body(vm, classpath, main_class, args, &props);
    println!("[aurora-boot] 安装工具回执：{text}");
    // ⑥ 那一步「正常返回但挂着异常」也算失败：main 没抛不代表活儿干完了。
    if text.contains('✗') || text.contains("挂着异常") {
        return Err(text);
    }
    Ok(text)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn run_java_headless(
    _app: &tauri::AppHandle,
    _required_java: u32,
    _classpath: &[String],
    _main_class: &str,
    _args: &[String],
    _sys_props: &[(String, String)],
) -> Result<String, String> {
    Err("桌面端有可执行的 java，不走进程内这条路".to_string())
}

#[cfg(target_os = "android")]
fn boot_android(
    app: &tauri::AppHandle,
    plan: crate::launch::AndroidPlan,
    classpath: Vec<String>,
    mut out: BootAttempt,
) -> BootAttempt {
    out.stage = "运行层".into();
    // 版本要求决定用哪一份自带运行层：26.4.1 要 Java 25，老版本要 21，两份可以并存。
    let java_home = match crate::android_runtime::installed_java_home(app, plan.required_java) {
        Ok(path) => path,
        Err(error) => {
            out.message = error;
            return out;
        }
    };
    // 渲染档位。只碰文件系统，而且必须赶在起 JVM 之前——Mesa 那些变量是它自己初始化时才
    // getenv 的，等 Java 侧跑起来再设就晚了。（`LD_LIBRARY_PATH` 更特殊：linker 在进程启动时
    // 就缓存过了，运行期改了没用，所以库的位置只能走 `-D` 属性，见 android_runtime 模块头。）
    let abi = crate::android_runtime::abi_key();
    // 三张原生层表（预检名单 / 随 APK 复制清单 / `org.lwjgl.*.libname` 属性）都从版本 JSON 的
    // 模块清单推，不再按 26.4.1 写死。输入用 classpath + 待补库坐标两处，理由见 `NativeFace`。
    let face_names: Vec<&str> = classpath
        .iter()
        .map(|path| path.as_str())
        .chain(plan.missing_natives.iter().map(|coord| coord.as_str()))
        .collect();
    let backend = crate::android_renderer::WindowBackend::from_jars(face_names.iter().copied());
    let face = crate::launch::android_native_face(backend, face_names.iter().copied());
    // LWJGL 2 那一代（1.12 及以前）自带窗口层、压根不提 glfw，`from_jars` 的保守默认也会把它算成
    // GLFW，所以闸门另认一次「版本自己有没有说要 glfw」——没说的不拦。
    let glfw_named = crate::android_renderer::jars_reference_glfw(face_names.iter().copied());
    // 26.3 起版本 JSON 用 `org.lwjgl:lwjgl-sdl` 顶掉了 glfw（边界是 26.2 → 26.3，不是先前记的
    // 「26.4 起」；六份 piston-meta JSON 的核对见 `android_renderer` 模块头），窗口层只能交给
    // SDL：那条线程由官方 Java 胶水起（见 `android_sdl` 模块头），游戏跑在 SDLThread 上，
    // EGL 归 SDL 管。
    let uses_sdl = matches!(backend, crate::android_renderer::WindowBackend::Sdl);
    // 基板是 SDL 的那两代都要排在 SDLThread 上：26.3+ 是 Java 侧直接调 lwjgl-sdl；
    // 1.13.2 – 26.2 那一代调的是 `glfwCreateWindow`，而我们的 `libglfw.so`
    // （`scripts/glfw-pack.sh`：上游 GLFW 3.5.1 + 一个 SDL3 平台后端）内部还是走同一份
    // `libSDL3.so`、同一个 `SdlMinecraftActivity` 交出的 Surface。Surface 和 JavaVM 只有在
    // SDL 那条 Java 胶水的线上才齐，所以这一代也不能落在自绘 EGL 的 SurfaceView 档上
    // （那是 `android_gl` 那块试验田，两条并存会各开一份上下文）。
    // LWJGL 2 那一代（1.12.2 及以前）还没有自制的窗口层产物，仍走 Surface 档。
    let sdl_substrate = matches!(
        backend,
        crate::android_renderer::WindowBackend::Sdl | crate::android_renderer::WindowBackend::Glfw
    );
    // 档位可以现场点名（和 `debug.aurora.vksurf` 同一套手法）：A/B 两个渲染层时不必为对照重出包。
    let forced = crate::debug_prop("debug.aurora.renderer");
    let renderer = match (crate::android_runtime::runtime_root(app), abi) {
        (Ok(root), Some(abi)) => {
            crate::android_renderer::select(&root.to_string_lossy(), Some(abi), backend, &forced)
        }
        _ => None,
    };
    let chosen = renderer.as_ref().and_then(|item| item.chosen.as_ref());
    let mut extra_dirs: Vec<String> = abi.map(crate::android_renderer::system_dirs).unwrap_or_default();
    if let Some(res) = chosen {
        for (key, value) in &res.env {
            crate::android_runtime::set_env(key, value);
        }
        // 命中的 .so 所在目录（Termux 形状下的 `<prefix>/lib`）要进 java.library.path：
        // Mesa 的兄弟依赖（libgallium-*.so 那一堆）是靠 linker 在同一个目录里找的。
        for (_, path) in &res.found {
            if let Some(dir) = std::path::Path::new(path).parent() {
                extra_dirs.push(dir.to_string_lossy().to_string());
            }
        }
    }
    // ② 的属性清单在这里算好：纯字符串逻辑，主机上就能测；JNI 那侧只逐条 setProperty。
    let mut sys_props: Vec<(String, String)> = Vec::new();
    // 26.3 及以前那一代（版本 JSON 里是 `org.lwjgl:lwjgl-glfw`）在这里收口：Java 侧的
    // `org.lwjgl.glfw.GLFW` 建窗口前一定要 dlopen 到一颗 glfw，而建完上下文还要**桌面 GL** 的入口点
    // ——这颗 GPU 在 EGL 上请求桌面 GL 3.3 core 是直接 `EGL_BAD_ATTRIBUTE` 的（test11 真机原文），
    // ANGLE 与系统 GLES 都只发 ES。两样缺任一样，原先的现场都是游戏自己那份看不懂的
    // `UnsatisfiedLinkError` 崩溃报告，所以起 JVM 之前先把「查过哪些位置、还差哪几样」说出去。
    // 探到窗口层时下发的是**真正 dlopen 成功的那个名字**，不是候选表里的第一个；属性吃绝对路径
    // （jar 里的 `org.lwjgl.glfw.libname` 默认值才是裸名 `glfw`）。
    // LWJGL 2 那一代没有这条属性——那颗 `liblwjgl.so` 由 LWJGL 2 自己按 `org.lwjgl.librarypath`
    // 绝对加载（实测 `org.lwjgl.Sys$1.run()`），这里只把它探到的来路写进日志。
    let lwjgl2_door = matches!(backend, crate::android_renderer::WindowBackend::Lwjgl2);
    if !uses_sdl && (glfw_named || lwjgl2_door) {
        let candidates = if lwjgl2_door {
            crate::android_renderer::lwjgl2_candidates(&plan.natives_dir, &extra_dirs)
        } else {
            crate::android_renderer::glfw_candidates(&plan.natives_dir, &extra_dirs)
        };
        let mut probed: Vec<(String, bool)> = Vec::new();
        // LWJGL 2 那一代多一道判据：APK 里随装的 `liblwjgl.so` 是 LWJGL 3 的 core，和那一代要的
        // 窗口层同名（见 `android_renderer::LWJGL2_MARKERS`），光 dlopen 成功就当回执的话，
        // 报出去的是「窗口层已就位」，游戏里剩一句没人看得懂的 UnsatisfiedLinkError。
        let mut same_name_other_face = false;
        for cand in candidates {
            let handle = match crate::android_runtime::open_lib(std::path::Path::new(&cand)) {
                Ok(handle) => handle,
                Err(_) => {
                    probed.push((cand, false));
                    continue;
                }
            };
            let ok = !lwjgl2_door
                || crate::android_renderer::lwjgl2_face(|name| {
                    crate::android_runtime::lib_has_symbol(handle, name)
                });
            if !ok {
                same_name_other_face = true;
            }
            probed.push((cand, ok));
        }
        let gate = if lwjgl2_door {
            crate::android_renderer::lwjgl2_gate(&probed, chosen, same_name_other_face)
        } else {
            crate::android_renderer::glfw_gate(&probed, chosen)
        };
        match gate {
            crate::android_renderer::GlfwGate::Ready(path) => {
                if lwjgl2_door {
                    out.detail = format!("{} 窗口层 {path}", out.detail);
                } else {
                    sys_props.push(("org.lwjgl.glfw.libname".to_string(), path));
                }
            }
            crate::android_renderer::GlfwGate::Missing(reason) => {
                out.stage = "窗口层".into();
                out.message = reason;
                // 探表那行一起带上：「哪一档缺几项文件」决定了用户下一步该装哪个组件包。
                if let Some(item) = renderer.as_ref() {
                    out.detail = format!("{} {}", out.detail, item.line);
                }
                return out;
            }
        }
    }
    // MC 26.4.1 实际带的 lwjgl-3.4.3-mojang.jar 里 `SharedLibraryLoader` 和
    // `org.lwjgl.librarypath` 都还在，所以搜索目录这条不能省；渲染档位给的是绝对路径的
    // `org.lwjgl.*.libname`，它盖在搜索之上，两条一起下发才对得上「有 preset 用 preset、
    // 没 preset 至少把找不到哪个符号报清楚」。
    sys_props.push((
        "org.lwjgl.librarypath".to_string(),
        plan.natives_dir.clone(),
    ));
    sys_props.push((
        "java.library.path".to_string(),
        crate::android_renderer::library_path(&plan.natives_dir, &extra_dirs),
    ));
    sys_props.push(("org.lwjgl.util.Debug".to_string(), "true".to_string()));
    // 内存分配器钉成 libc 那套。真机 26.4.1 上，MC 走到 `STBImage.<clinit>` → `LibSTB.<clinit>`
    // 时要分配器，LWJGL 3.4.3 的默认顺序是 mimalloc → rpmalloc → jemalloc，三个 jar 都在
    // classpath 上（Mojang 带着），于是选中 jemalloc 并去 dlopen `libjemalloc.so`——上游
    // LWJGL 在 Maven Central 没有 android 分类器，Mojang 只发 glibc 版，这颗根本不存在，
    // 报的是 `UnsatisfiedLinkError: Failed to locate library: libjemalloc.so`，栈顶写着
    // 「Loading library STB」，看上去像 stb 那颗的问题。`MemoryManage.getInstance` 里
    // `"system".equals(allocator)` 这条支路直接返回 `StdlibAllocator`，用的是 `liblwjgl.so`
    // 已经带上的 `MemoryAccessJNI.malloc/free`，不需要任何额外原生库。
    sys_props.push(("org.lwjgl.system.allocator".to_string(), "system".to_string()));
    // OpenGL 的「上下文管理 API」要显式指到 EGL。真机 26.4.1 上 MC 走到
    // `NativeLibrariesBootstrap.loadOpenGL` → `org.lwjgl.opengl.GL.<clinit>` → `GL.create()`，
    // 三条支路全空，报 `IllegalStateException: There is no OpenGL context management API available.`；
    // DebugLoader 打出来的是逐颗 `not found`：`libGLX.so.0`/`libGL.so.1`/`libGL.so`（桌面 GL，
    // 安卓没有）、`libEGL.so.1`（**安卓这颗叫 `libEGL.so`，没有 `.1` 后缀**）、`libOSMesa.so.*`。
    // 根因是 LWJGL 3.4.3 的 `Platform` 枚举只有 FREEBSD/LINUX/MACOSX/WINDOWS，安卓被当成 LINUX，
    // 于是 `Configuration.EGL_LIBRARY_NAME_DEFAULTS()` 给的是桌面发行版的 `libEGL.so.1`。
    // `contextAPI=EGL` 让 `create()` 第一步就走 `loadEGL()`（否则先白试三颗桌面 GL），
    // `org.lwjgl.egl.libname` 给出真实名字；这颗是 NDK 公开库，`loadNativeFromSystem`
    // 用 dlopen 按名字取，不需要我们带文件。两个属性都是懒读（`GL.<clinit>` 里才第一次
    // `get()`），所以走 `sys_props` 的 `System.setProperty` 来得及，不必塞进 JVM 创建参数。
    //
    // 这两条只在 SDL 那一代（26.3+）成立，别的世代不能一套下发到底：`contextAPI` 是
    // `Configuration.OPENGL_CONTEXT_API`，取的是 `Platform.EGL` 枚举，而 `lwjgl-egl` 这个模块
    // 是 3.3.x 才进版本 JSON 的——1.13.2 的 JSON 里没有它，那一代的 `GL.create()` 读到 EGL
    // 之后没有对应的原生层可加载；LWJGL 2 更是连这套键都不认（见 `props_for`）。所以按
    // `NativeFace::egl_props` 走，判据是「窗口层是 SDL」或「版本清单里真的带了 lwjgl-egl」。
    if face.egl_props {
        sys_props.push(("org.lwjgl.opengl.contextAPI".to_string(), "EGL".to_string()));
        sys_props.push(("org.lwjgl.egl.libname".to_string(), "libEGL.so".to_string()));
    }
    // 工作目录只能走 JVM 创建参数。log4j2.xml 里那个 `logs/latest.log` 是相对路径，而 Linux 上
    // `java.io.UnixFileSystem` 把 `user.dir` 收在构造期读到的 `private final String userDir`
    // （`StaticProperty.userDir()`）里，起完 JVM 再 `System.setProperty("user.dir", …)` 改不动
    // 解析结果——只有建 VM 时的 `-D` 压得住。真机上进程的工作目录是 `/`，所以刷了一屏
    // `Could not create directory /logs` → RollingRandomAccessFileAppender 建不出来 →
    // `Unable to locate appender "File"`。取 MC 自己那对 `--gameDir`，和桌面端「启动器 cd
    // 到游戏目录再 spawn」是同一个语义。
    // 注意 `ensure_jvm` 只建一次：若这一轮之前自检已经把 JVM 起起来了，这条 `-D` 就进不去，
    // 日志还是会往 `/logs` 去——那是自检路径的既有代价，不影响启动本身。
    let mut vm_opts: Vec<String> = Vec::new();
    // 加载器（Fabric Knot / Forge 系）在版本 JSON `arguments.jvm` 里要的参数排在最前。
    // `default_opts` 是把 `extra_opts` 接在自己那串之后的，而 HotSpot 对重复的 `-D`/`-X`
    // 取后者，所以放前面 = 下面那几条自己的注入仍然压得住加载器。
    // 打这一行是为了留回执：`ignore_unrecognized = 1` 会把认不下的参数静默吞掉，
    // 只有先证明它们进了 `JavaVMOption`，崩溃才排得掉「根本没传进去」这一种解释。
    if !plan.jvm_args.is_empty() {
        println!(
            "[aurora-boot] 加载器 JVM 参数 {} 条：{}",
            plan.jvm_args.len(),
            plan.jvm_args.join(" | ")
        );
        let (kept, translated) = module_property_opts(&plan.jvm_args);
        if !translated.is_empty() {
            println!(
                "[aurora-boot] 模块参数改写 {} 条：{}",
                translated.len(),
                translated.join(" | ")
            );
        }
        vm_opts.extend(translated);
        vm_opts.extend(kept);
    }
    let game_dir = plan
        .game_args
        .iter()
        .position(|arg| arg == "--gameDir")
        .and_then(|idx| plan.game_args.get(idx + 1))
        .cloned();
    if let Some(dir) = &game_dir {
        vm_opts.push(format!("-Duser.dir={dir}"));
    }
    // HotSpot 的崩溃报告默认落在**进程 CWD**，而安卓 app 的 CWD 是 `/`，写不进去。test14 的现场
    // 就是这个：`Reloading ResourceManager` 之后 signal 11，logcat 里只有 libsigchain 那六行
    // 「reverting to SIG_DFL」和两条 `#03 pc 00286f2c (+0)`（帧落在无名映射里），HotSpot 一句
    // 话都没有——不是它没跑，是它那份东西没有能落盘的地方。指到实例自己的 `<game>/tmp`，
    // 下一轮启动开头再把它转进 logcat（release 包不可调试、adb 也进不来 app 数据目录）。
    vm_opts.push(format!("-XX:ErrorFile={}/hs_err_pid%p.log", plan.tmp_dir));
    // 别用 posix_spawn 起子进程。JNA 在 `Looking for library 'flite'` 那段引导里会
    // `Runtime.exec`（给解出来的 dispatch 库补可执行位），而安卓的 `posix_spawn` 是 vfork 语义：
    // 子进程在 exec 之前把 SIGSEGV 设成默认动作，改的是**父进程**这张表。之后一发本来 HotSpot
    // 会自己改 pc 修掉的轮询缺页就没人接，libsigchain 只能打 `reverting to SIG_DFL handler
    // for signal 11`，进程死在 signal 11——「一开 JIT 就死」六轮都是这一件事。
    // 真 fork 出来的子进程改处置碰不到父进程。同一台机同一份包、看守线程关掉的对照轮：
    //   属性 `[空]`（posix_spawn）→ `Setting SIGSEGV to SIG_DFL` 出现，JIT 轮 60s 内死 6 次；
    //   属性 `-Djdk.lang.Process.launchMechanism=FORK` → reset=0、dead=0，走到 `mixed mode`。
    // `aurora-sigwatch`（android_crash_witness.rs）是第二道：真被改回去也按装机那份守回来。
    #[cfg(target_os = "android")]
    vm_opts.push("-Djdk.lang.Process.launchMechanism=FORK".to_string());
    // test18 起的参数注入口。放在这里而不是文件里，理由有两层：一是建 VM 之前就定死的东西
    // `System.setProperty` 补不上（`-Xint` 这类只能进 `JavaVMOption`）；二是外部数据目录
    // app 自己读不到（`shell:ext_data_rw 660`，test17 实测），而属性口已经跑通。
    // 一轮只塞一个变量，例如 `setprop debug.aurora.jvmopts -Xint`；`none` 是「什么都不注入」的
    // 哨兵，现在和内置默认是同一件事，留着是因为旧轮次的对照表都写着它。
    //
    // 一段历史，别删：0.7.5.4 及之前属性为空时内置的是 `-Xint`，因为 round E（属性清空、目击者
    // 已修好）实测能走到 `Setting user: Player` → `Created window using SDL video driver:
    // android` → `Reloading ResourceManager`，然后 `Zygote: Process N exited due to signal 11`，
    // 一屏画面都没有；round F 单变量换 `-XX:TieredStopAtLevel=1`（回执 `mixed mode`，说明 C1
    // 真开着）22 次同样的段错误，round G 换 `-XX:-UseCompressedOops` 照样段错误。当时唯一验证过
    // 能出帧的只剩 `-Xint`（test18/test19 第一帧真的上屏），于是把它当成出厂档——慢，但不给崩溃循环。
    // 上面那条 `launchMechanism=FORK` 加 `aurora-sigwatch` 才是治它，所以内置默认换回分层编译。
    #[cfg(target_os = "android")]
    {
        let injected = crate::debug_prop("debug.aurora.jvmopts");
        let (opts, source) = jit_options(&injected);
        for opt in opts.split_whitespace() {
            vm_opts.push(opt.to_string());
        }
        println!(
            "[aurora-boot] JVM 档位：[{}] 来源={source}",
            if opts.is_empty() { "空（VM 默认分层编译）" } else { opts }
        );
    }
    // 模块注入口令。这一行是 Forge 那道的凭据：`--add-modules` 在进程内 JVM 里不是选项而是
    // property（`jdk.module.addmods.N`），所以真机上必须看到这行才算下发过。
    #[cfg(target_os = "android")]
    {
        let addmods = crate::android_runtime::addmods_opts();
        println!(
            "[aurora-boot] 模块注入：{}",
            if addmods.is_empty() {
                "关（对照轮，debug.aurora.addmods=none）".to_string()
            } else {
                addmods.join(" ")
            }
        );
    }
    // 低负载 options.txt。必须写在建 VM 之前：《Minecraft》是在 `Options` 构造完之后
    // `load()` 读这份文件的，起进程再改就没机会了。手机端「装完就卡」有一半是这份默认值造成的
    // ——桌面那套 renderDistance 12 + 华丽云 + AO，在带 ANGLE 的手机上直接掉到个位数帧。
    #[cfg(target_os = "android")]
    if let Some(dir) = &game_dir {
        match apply_lowload_options(dir) {
            Ok(changed) => {
                if changed.is_empty() {
                    println!("[aurora-boot] 低负载预设：options.txt 里这些键都已有值，一个字没改");
                } else {
                    println!(
                        "[aurora-boot] 低负载预设写入 {} 项：{}",
                        changed.len(),
                        changed.join(" ")
                    );
                }
            }
            Err(error) => println!("[aurora-boot] 低负载预设没写成：{error}"),
        }
    }
    // JNA 要把自带的 `libjnidispatch.so` 解到一个可写目录，取的是 `java.io.tmpdir`。那颗
    // Termux JVM 的默认值是 `/data/data/com.termux/files/usr/tmp`，机上没装 Termux 时这个
    // 目录不存在，真机原样报 `JNA temporary directory '…' does not exist`，MC 的 crash
    // report 直接写「Description: Loading JNA」然后进程死。指回实例自己的目录并当场建出来，
    // `jna.tmpdir` 一起钉住，免得 JNA 自己探测又挑回那个不存在的路径。
    if let Err(error) = std::fs::create_dir_all(&plan.tmp_dir) {
        out.detail = format!("{} JVM 临时目录建不出来：{error}", out.detail);
    }
    sys_props.push(("java.io.tmpdir".to_string(), plan.tmp_dir.clone()));
    sys_props.push(("jna.tmpdir".to_string(), plan.tmp_dir.clone()));
    // 但把 tmpdir 钉对只是让 JNA 能解文件，解出来的还是 glibc 那颗，dlopen 照样死。JNA 找
    // 原生层的顺序是 `jna.boot.library.path`（逐目录 `System.load(绝对路径)`）→ 系统路径 →
    // 从 classpath 抽 jar 里那份，所以把 natives 目录喂给第一条就能盖住后面两条：
    // 预取那步已经往那儿放了一颗 JNA 官方 aar 里的 bionic `libjnidispatch.so`。走绝对路径
    // 而不是 `System.loadLibrary` 也是必要的——JNA 的类挂在我们自己造的 URLClassLoader 上，
    // 那个加载器没有 nativeLibraryDirectories，loadLibrary 只会去找 `/system/lib64`。
    sys_props.push((
        "jna.boot.library.path".to_string(),
        plan.natives_dir.clone(),
    ));
    // `jna.boot.library.path` 只管 JNA 自己那颗 `libjnidispatch.so`；应用层按名字加载的库
    // （MC 的 text2speech 就是 `NativeLibrary.getInstance("flite")`）看的是
    // `jna.library.path`。不钉这一条，JNA 在系统路径里找不到时会退到 `ldconfig -p` 那条兜底
    // 搜索，而那条搜索在真机上把宿主进程撞成了 SIGSEGV（test13：最后一行 Java 输出是
    // `Looking for library 'flite'`，narrator 的两条日志一行都没有，进程 signal 11 死）。
    // 指到 natives 目录，flite 那两颗桩就在里面，第一次 dlopen 即命中。
    sys_props.push((
        "jna.library.path".to_string(),
        plan.natives_dir.clone(),
    ));
    // 放不到就让它干脆地失败：`jna.noclasspath` 关掉「从 jar 抽内置 so」这条退路，
    // 否则报出来的又是那句误导性的 `library "libc.so.6" not found`（抽的是 glibc 那颗）。
    // `jna.debug_load` 把 JNA 逐目录查找的过程写进日志，真机上这是唯一能看清它去了哪的通道。
    sys_props.push(("jna.noclasspath".to_string(), "true".to_string()));
    sys_props.push(("jna.debug_load".to_string(), "true".to_string()));
    if let Some(res) = chosen {
        // 档位给的那批 `-D` 要按世代过一遍：gl4es 档的 `AURORA_GL_LIB` 和 `LIBGL_*` 两类都留得下，
        // 但 LWJGL 2 那一代不读任何 `org.lwjgl.*.libname`，给它等于凭空造出一条「看着像接上了」的属性。
        sys_props.extend(crate::android_renderer::props_for(backend, &res.props));
    }
    let renderer_note = match &renderer {
        Some(item) => format!("；{}", item.line),
        None => "；本机架构不是 aarch64/arm，没有对应的渲染预设".to_string(),
    };
    // 命中那一档的来路和缺项进 detail（实例日志），不挤进度卡片那行：上游用这档能到哪个版本、
    // 这档在这台机器上差什么，是要留着回看的东西。
    if let Some(res) = chosen {
        out.detail = format!(
            "{} 渲染档位 {label}：{note}",
            out.detail,
            label = res.label,
            note = res.note
        );
    }
    if let Err(error) = crate::launch::unpack_android_natives(&plan, &|_| {}) {
        out.detail = format!("{} natives 解压失败：{error}", out.detail);
    }
    // LWJGL 核心那四颗 `liblwjgl.so` / `liblwjgl_opengl.so` / `liblwjgl_stb.so` /
    // `liblwjgl_vma.so` 都是我们自己从上游源码为 bionic 编的（LWJGL 3.4.3 是 BSD-3-Clause；
    // 编法与哈希见 `scripts/lwjgl-core-pack.sh` 与 `scripts/vma-pack.sh`），随 APK 一起装。
    // 另外两颗 `libflite.so` / `libflite_cmu_us_kal16.so` 是**桩**，不是上游 flite：MC 26.4 的
    // text2speech 在 `os.name=Linux` 上必走 flite，机上没有那颗时 JNA 的兜底搜索会把进程撞成
    // SIGSEGV（test13）。桩让第一次 dlopen 就成功，MC 于是走它自己写好的 Java 兜底换成
    // NarratorDummy。编法见 `scripts/flite-stub-pack.sh`。
    // LWJGL 找它们只看
    // `org.lwjgl.librarypath` 和 `java.library.path`，这两条的头一项都是 natives 目录，
    // 所以复制进 natives 目录就命中——真机原样报的是 `Failed to locate library: liblwjgl.so`，
    // 栈顶在 `org.lwjgl.system.Library.loadSystem`。放在 natives 解压之后：解压会往同一个目录
    // 写同名文件，我们这颗要压它一头。两条来路（真目录 / 还在 APK 里）都走，结果无论成败都写进
    // detail，不再静默跳过——上一次真机就是因为 `!/` 那条路径 `is_file()` 为假而什么都没做。
    // 上一版只取 maps 里第一条 `.apk` 映射，结果在这台 HyperOS 上撞进了 WebView 的包——
    // 内核打的是 fd 对应的文件，本进程那颗 `.so` 在 maps 里就是裸 `base.apk`，没有 `!/lib/…` 尾巴。
    // 所以来路按本包名排到最前，逐个试到真的解出这一颗为止，并把试过的数量写进 detail。
    //
    // `libSDL3.so` 从这份复制清单里拿掉了，而且**旧实例里的那颗要删掉**：窗口层换到 SDL 之后，
    // 那颗只能有「随 APK 装的这一份」，实例目录里留一份同名文件，LWJGL 就会 dlopen 出第二个
    // SDL3 实例（详见 `launch.rs` 的 `LWJGL_LIB_PROPS`）。test9 的实例目录里已经躺了一颗。
    //
    // 这一张名单现在由 `NativeFace::bundled` 按版本 JSON 推：1.13.2 没有 vma，1.7.10 连 LWJGL 3
    // 都不带（那份清单是空的——它的窗口层来自组件包，不随 APK 装，见 `android_renderer::lwjgl2_gate`），
    // 硬编码六颗等于给老版本报「已放好」然后再让它撞一个完全不同的坑。
    let stale_sdl = std::path::Path::new(&plan.natives_dir).join("libSDL3.so");
    if stale_sdl.is_file() {
        out.detail = match std::fs::remove_file(&stale_sdl) {
            Ok(()) => format!("{} 已删掉实例目录里旧的 libSDL3.so（窗口层用 APK 那一份）", out.detail),
            Err(error) => format!("{} 实例目录里的旧 libSDL3.so 删不掉：{error}", out.detail),
        };
    }
    // core 组件包（`launch::prefetch_android_lwjgl_core`）落的正是这同一个 natives 目录，而这一段
    // 跑在它后面。版本对得上的那三颗不能再让 APK 里的 3.4.3 压一头——那样的症状是「明明下过包，
    // 真机还是 `UnsatisfiedLinkError: org.lwjgl.system.JNI.invokeCCCV`」，最难查。判据和下载那一步
    // 同源：看 stamp 在不在、manifest 里每颗文件在不在、大小对不对。
    let core_from_component = crate::launch::android_lwjgl_core_ready(
        std::path::Path::new(&plan.natives_dir),
        abi_dir_for_this_process(),
        &face.core_version,
    );
    let bundled: Vec<&'static str> = face
        .bundled
        .iter()
        .copied()
        .filter(|name| {
            !(core_from_component
                && crate::launch::LWJGL_CORE_COMPONENT_LIBS.contains(name))
        })
        .collect();
    if core_from_component {
        out.detail = format!(
            "{} core 三颗用 LWJGL {} 组件包那一份（APK 那份是按 {} 编的，跨小版本的 JNI 符号面对不上）",
            out.detail, face.core_version, crate::launch::BUNDLED_LWJGL_CORE
        );
    }
    match bundled_sources() {
        Err(reason) => out.detail = format!("{reason}；{detail}", reason = reason, detail = out.detail),
        Ok(sources) => {
            for name in bundled.iter().copied() {
                let mut placed = None;
                let mut trouble = String::new();
                for source in &sources {
                    match install_bundled_library(source, std::path::Path::new(&plan.natives_dir), name)
                    {
                        Ok(Some(path)) => {
                            placed = Some(path);
                            break;
                        }
                        Ok(None) => {}
                        Err(error) => trouble = format!("{trouble} {error}"),
                    }
                }
                out.detail = match placed {
                    Some(path) => format!("{} 已放好 {path}", out.detail),
                    None => format!(
                        "{} 试了 {} 个来路都没能放下 {name}{trouble}",
                        out.detail,
                        sources.len(),
                        trouble = if trouble.is_empty() {
                            String::new()
                        } else {
                            format!("：{trouble}")
                        }
                    ),
                };
            }
        }
    }
    // JNA 那颗就位没有，是要留在日志里的结论：缺了它，MC 在 `NativeLibrariesBootstrap`
    // 第一步就判死，报出来的只是 `dlopen failed: library "libc.so.6" not found`。
    let jna_so = std::path::Path::new(&plan.natives_dir).join("libjnidispatch.so");
    out.detail = match std::fs::metadata(&jna_so) {
        Ok(meta) => format!(
            "{} JNA 原生层就位 {} B → {jna_so}",
            out.detail,
            meta.len(),
            jna_so = jna_so.display()
        ),
        Err(_) if face.precheck.contains(&"libjnidispatch.so") => format!(
            "{} natives 目录里没有 libjnidispatch.so，MC 会在加载 JNA 那步判死（下不到 jna 的 Android aar）",
            out.detail
        ),
        // 这一代没点名 JNA（1.7.10 不带它；更老的世代只在 oshi 那条路上碰，MC 自己 catch 得住），
        // 说「会判死」就是把没做的事说成做错的事。
        Err(_) => out.detail,
    };
    // 六颗实体库的绝对路径属性。放在这里而不是上面的属性块里：那条只讲「去哪找」，这几条讲的是
    // 「已经落到了哪」，必须等 natives 解压、APK 里那几颗复制好、组件包取完之后再算，
    // 而且要跳过磁盘上不存在的那些——`Library.loadSystem` 的 METHOD 1 收到绝对路径就只认绝对
    // 路径，指向不存在的文件比不下发更难查。`org.lwjgl.util.DebugLoader=true` 是同一条规则里
    // 要求一起给的：真机上它是唯一能看到 LWJGL 逐条 loader 决策的通道。
    //
    // 只下发这一代认得的键（`NativeFace::libname_keys`）：1.13.2 不带 freetype/shaderc/spvc，
    // 给一条指向不存在文件的绝对路径，`Library.loadSystem` 的 METHOD 1 会不回退地撞成
    // `UnsatisfiedLinkError`；LWJGL 2 那一代一个键都不认，这里只剩 `DebugLoader` 一条。
    sys_props.extend(crate::launch::lwjgl_lib_props(
        &plan.natives_dir,
        &face.libname_keys,
    ));
    // Vulkan 这条属性不在 `lwjgl_lib_props` 里：那一张表讲的是「natives 目录里我们自己的那颗」，
    // 而 vulkan 要用的是**系统**那颗 loader。为什么值得单列：MC 26.4 的 renderpearl 先试 Vulkan
    // （`Minecraft.java:522`）再试 OpenGL（`:525`），而 OpenGL 那半在真机上必死——
    // `GlBackend.createWindow` 逐条 `SDL_GL_SetAttribute` 要的是 17/18 = 3/3（桌面 GL 3.3）、
    // 20 = 1（`SDL_GL_CONTEXT_PROFILE_CORE`）、19 = 2（FORWARD_COMPATIBLE），SDL 的 EGL 侧因此
    // 带着 `EGL_OPENGL_BIT` 去 `eglChooseConfig`，安卓驱动只发布 ES 那几位，当场
    // `EGL_BAD_ATTRIBUTE`（test11 真机原文）。所以第一帧只能走 Vulkan。
    // `VulkanBackend.loadLibrary` 的字节码是：`VK.getFunctionProvider()` 不抛 →
    // 把 `provider.getPath()` 原样交给 `SDL_Vulkan_LoadLibrary` → 再比对
    // `SDL_Vulkan_GetVkGetInstanceProcAddr`。整条链只卡一件事：LWJGL 能不能 dlopen 到 loader。
    //
    // 首选我们自己那颗垫片 `libaurora_vk_surface.so`（随 APK 装在 nativeLibraryDir，源码见
    // `scripts/vk-surface-pack.sh`）。它 dlopen 真 loader 并原样转发一切，只在
    // `vkGetPhysicalDeviceSurfaceCapabilities{,2}KHR` 上把「竖直面板 + 90°/270° 预旋转」改写成
    // 桌面那个形状（横屏尺寸 + IDENTITY）。改这一步的理由和现场数据都写在那颗脚本的抬头里。
    // 属性给 soname 而不是绝对路径：这样 LWJGL 与 `SDL_Vulkan_LoadLibrary` 两条路都走本进程命名
    // 空间的 soname 搜索，命中的是同一份已装上的实例（同 `libSDL3.so` 那条规则），而 MC 转手给
    // SDL 的 `provider.getPath()` 也还是这个名字，两边拿到的 `vkGetInstanceProcAddr` 是同一个地址。
    //
    // 开不了就退回系统 loader 的绝对路径，行为与 test20 一致：LWJGL 3.4.3 的 `VK` 在 LINUX 分支
    // （它没有 ANDROID，把安卓当 LINUX）默认名写死成 `libvulkan.so.1`，而安卓的公开名没有 `.1`。
    // 仍然遵守「只对能加载的名字下发」——`Library.loadSystem` 的绝对路径分支不回退，
    // 指一颗开不了的比不下发更难查。
    let shim = std::path::Path::new("libaurora_vk_surface.so");
    if crate::android_runtime::open_lib(shim).is_ok() {
        sys_props.push(("org.lwjgl.vulkan.libname".to_string(), "libaurora_vk_surface.so".to_string()));
    } else {
        for cand in ["/system/lib64/libvulkan.so", "/system/lib/libvulkan.so"] {
            let path = std::path::Path::new(cand);
            if path.is_file() && crate::android_runtime::open_lib(path).is_ok() {
                sys_props.push(("org.lwjgl.vulkan.libname".to_string(), cand.to_string()));
                break;
            }
        }
    }
    // 这一代点名的那几颗逐个 dlopen（名单来自版本 JSON，见 `NativeFace::precheck`；26.4.1 是十颗），
    // 缺哪颗当场说哪颗。这一步必须在起 JVM 之前：MC 的七个 loader 里六个
    // 致命（只有 tryLoadingVulkan 自己 catch Throwable），少一颗的现场是一份看不懂的游戏崩溃报告，
    // 而原因其实是启动器给的包不完整。绝对路径 dlopen **不会**带上同目录的兄弟依赖：bionic
    // 解析 DT_NEEDED 只看命名空间的搜索路径和「已经装上的库」，所以 `preflight_native_libs`
    // 先把整目录按不动点过一遍挂进全局组，再逐颗验那十颗。
    // libffi 的闭包内存必须落在「能 mmap 出 PROT_EXEC 的文件」上：`src/closures.c` 的查找顺序是
    // `LIBFFI_TMPDIR` → `TMPDIR` → /tmp → /var/tmp → /dev/shm → HOME，而 bionic 上 /tmp 不存在、
    // TMPDIR 又可能指着没建过的 Termux 目录（JNA 那步就是栽在同一件事上，见上面的 tmpdir）。
    // 钉到 natives 目录的理由不是「这里能写」，而是「这一轮已经证明这里能执行」——同一批文件里
    // 的 .so 刚刚被链接器映射成代码段（`preflight_native_libs` 逐个 dlopen 过），
    // 同一套挂载属性自然也能让 libffi 映射它的 trampoline。
    crate::android_runtime::set_env("LIBFFI_TMPDIR", &plan.natives_dir);
    match preflight_native_libs(&plan.natives_dir, &face.precheck) {
        Ok(note) => out.detail = format!("{} {note}", out.detail),
        Err(error) => {
            out.stage = "原生层".into();
            out.message = error;
            return out;
        }
    }
    // 上一轮 HotSpot 落的那份崩溃报告先转进 logcat，再起 JVM：一个进程只有一份 hs_err 的机会，
    // 崩掉之后我们自己也跟着没了，只能靠下一轮回头读。
    dump_crash_reports(&plan.tmp_dir);
    // JVM 只能有一个：自检起过就直接复用，没起过就在这条线程建好，
    // Surface 线程只负责 attach 之后跑 Java。
    let vm = match crate::android_runtime::ensure_jvm(&java_home, &vm_opts) {
        Ok(vm) => vm,
        Err(error) => {
            out.stage = "JVM".into();
            out.message = error;
            return out;
        }
    };
    out.running_java = crate::android_runtime::property(vm, "java.version");
    // `java.vm.info` 是「注入的参数到底生效没有」最省事的回执：`-Xint` 会让它从 `mixed mode`
    // 变成解释模式，而 `ignore_unrecognized = 1` 意味着认不下的参数是**静默丢弃**的，
    // 不打这一行就只能靠崩溃与否反推 `setprop` 有没有真的进到 `JavaVMOption`。
    #[cfg(target_os = "android")]
    println!(
        "[aurora-boot] 运行时回执：java.vm.info={} name={}",
        crate::android_runtime::property(vm, "java.vm.info"),
        crate::android_runtime::property(vm, "java.vm.name")
    );
    // test16：崩溃现场只能自己取。装在被调走的上一行之后 —— HotSpot 的 `set_signal_handlers()`
    // 就在 `JNI_CreateJavaVM` 里，装晚了才能把「它到底装没装」这件事从 old action 里读出来
    // （test15 已证明 `ErrorFile` 这条路是死的：两轮崩溃后目录里没有 hs_err，而 stderr 转发是通的）。
    // 处理函数只观察、不改结局，见 `src/android_crash_witness.rs` 的三条约束。
    let witness_note = crate::android_crash_witness::install();
    println!("[aurora-boot] 崩溃目击者：{witness_note}");
    // 版本要求对运行时：这一步就能预感到结果，比事后猜强。看的是**实际在跑的那个 JVM**，
    // 不是磁盘上选中的目录——一个进程只能有一个 JVM，先前点过「自检」的话这里复用的就是它。
    let java_note = match crate::android_runtime::java_major_of(&out.running_java) {
        Some(running) if running < plan.required_java => format!(
            "；运行时 Java {running} 低于版本要求的 {plan_java}，主类大概率报 UnsupportedClassVersionError。\
             已经装了 {plan_java} 也换不上：一个进程只能起一个 JVM，要把启动器从最近任务里划掉重开",
            plan_java = plan.required_java
        ),
        Some(_) => format!("；运行时满足版本要求的 Java {}", plan.required_java),
        None => String::new(),
    };
    let main_class = plan.main_class.clone();
    let args = plan.game_args.clone();
    let result_path = result_file(app);
    out.stage = "已排队".into();
    out.message = format!(
        "已排队：classpath {} 条（缺 {} 个库）、游戏参数 {} 个、mainClass {}{}{}。{}就绪后自动执行，分阶段结论几秒后写进这个实例的日志。",
        classpath.len(),
        plan.missing.len(),
        args.len(),
        main_class,
        java_note,
        renderer_note,
        if sdl_substrate { "SDL 窗口 " } else { "Surface " }
    );
    let job = move || {
        let text = boot_body(vm, &classpath, &main_class, &args, &sys_props);
        set_result(&text, result_path.as_deref());
        text
    };
    // 两条基板各走各的线程：SDL 那一代（含走 SDL 后端的 glfw 那代）排在 SDLThread 上，
    // 只有还没有自制窗口层的 LWJGL 2 那一代排在自绘 EGL 的 Surface 线程上。
    let queued = if sdl_substrate {
        crate::android_sdl::boot_on_sdl(job)
    } else {
        crate::android_gl::boot_on_surface(job)
    };
    match queued {
        Ok(text) => {
            out.ok = true;
            out.detail = format!("{} {text}", out.detail);
        }
        Err(error) => {
            out.stage = if sdl_substrate { "SDL" } else { "Surface" }.into();
            out.message = format!(
                "起不来{}页：{error}",
                if sdl_substrate { " SDL 窗口 " } else { " Surface " }
            );
        }
    }
    out
}

/// Surface 线程上的正事。返回一串「阶段 → 阶段 → 结论」，任何一步失败都带上已经走过的路。
#[cfg(target_os = "android")]
fn boot_body(
    vm: &jni::JavaVM,
    classpath: &[String],
    main_class: &str,
    args: &[String],
    sys_props: &[(String, String)],
) -> String {
    use jni::objects::{JObject, JValue};

    let mut steps: Vec<String> = Vec::new();
    let mut env = match vm.attach_current_thread() {
        Ok(guard) => guard,
        Err(error) => return format!("①附加线程 ✗ {error}"),
    };
    // 成功也要留一行：Surface 线程能 attach 是「main 跑在 EGL current 的线程上」这个前提本身。
    steps.push("①附加线程 ✓".to_string());

    // ② 系统属性。清单在 boot_android 里算好（渲染档位、java.library.path 的追加项都在那边），
    // 这里只逐条下发；`java.library.path` 是启动时快照下来的，改它只为照顾自己读属性的库，
    // dlopen 走的是 linker 和 `org.lwjgl.*.libname`。
    let mut props = String::new();
    for (key, value) in sys_props {
        match set_property(&mut env, key, value) {
            Ok(()) => props.push_str(&format!("{key}✓ ")),
            Err(error) => props.push_str(&format!("{key}✗（{error}） ")),
        }
    }
    steps.push(format!("②属性 {props}"));

    // ③ URLClassLoader：把真 jar 挂成一个加载器。JVM 已经跑起来了（自检用过同一个实例），
    // 所以 -cp 这条路是走不通的，只能自己造加载器。
    let loader = match build_loader(&mut env, classpath) {
        Ok(loader) => loader,
        Err(error) => {
            steps.push(format!("③类加载器 ✗ {error}"));
            return steps.join(" → ");
        }
    };
    steps.push(format!("③类加载器 ✓ {} 个 jar", classpath.len()));

    // ③.5 JPMS 普查。Forge / NeoForge 的 securejarhandler 在 `UnionFileSystem` 静态块里
    // `Class.forName("jdk.nio.zipfs.ZipPath")`，真机抛 CNFE；而 `--add-modules=jdk.zipfs`
    // 当场不致命（不存在的模块是启动期 fatal 的），说明「模块在不在镜像里」与
    // 「这个加载器看不看得见」是两件事。这一段只量证据，不改变启动结果。
    steps.push(jpms_census(&mut env, &loader));

    // ④ Class.forName(mainClass, false, loader)。initialize=false：先把「类在不在」和
    // 「静态块跑不跑得起来」分开，后者是下一步 main 里的事。
    let name = match env.new_string(main_class) {
        Ok(value) => value,
        Err(error) => {
            steps.push(format!("④主类 ✗ 类名转字符串失败：{error}"));
            return steps.join(" → ");
        }
    };
    let class = match env.call_static_method(
        "java/lang/Class",
        "forName",
        "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
        &[(&name).into(), JValue::Bool(0), (&loader).into()],
    ) {
        Ok(value) => match value.l() {
            Ok(obj) if !obj.is_null() => obj,
            _ => {
                let (chain, frames) = take_throwable(&mut env);
                steps.push(format!("④主类 ✗ {chain}"));
                if !frames.is_empty() {
                    steps.push(format!("堆栈 {frames}"));
                }
                return steps.join(" → ");
            }
        },
        Err(_) => {
            let (chain, frames) = take_throwable(&mut env);
            steps.push(format!("④主类 ✗ {chain}"));
            if !frames.is_empty() {
                steps.push(format!("堆栈 {frames}"));
            }
            return steps.join(" → ");
        }
    };
    // 谁加载的：确认这个类真的来自我们的 jar，而不是父加载器里的同名残留。
    let ours = match env
        .call_method(&class, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
        .and_then(|value| value.l())
    {
        Ok(found) => env.is_same_object(&found, &loader).unwrap_or(false),
        Err(_) => false,
    };
    let _ = crate::handoff::take_exception(&mut env);
    steps.push(format!("④主类 {} ✓（我们的加载器：{ours}）", if ours { "命中" } else { "另有其人" }));

    // ⑤ getMethod("main", String.class)。
    let method = match find_main(&mut env, &class) {
        Ok(method) => method,
        Err(error) => {
            steps.push(format!("⑤main 方法 ✗ {error}"));
            return steps.join(" → ");
        }
    };
    steps.push("⑤main 方法 ✓".to_string());

    // ⑤.5 挂 TCCL，必须在 `main.invoke` 之前——Forge 是在 main 里面读它的。
    // `debug.aurora.tccl=0` 是这轮的对照哨兵（和 addmods/sigwatch 一个套路），
    // 不改代码就能在同一次安装里 A/B 出这一发到底是不是决定性的。
    #[cfg(target_os = "android")]
    {
        let prop = crate::debug_prop("debug.aurora.tccl");
        let off = prop == "0" || prop == "none";
        let note = if off {
            "关（对照轮 debug.aurora.tccl=0）".to_string()
        } else {
            set_context_loader(&mut env, &loader)
        };
        println!("[aurora-boot] TCCL：{note}");
        steps.push(format!("⑤.5 TCCL {note}"));
    }

    // ⑥ main.invoke(null, String[])。静态初始化和整场游戏都发生在这一句里。
    let argv = match env.new_object_array(args.len() as i32, "java/lang/String", JObject::null()) {
        Ok(array) => array,
        Err(error) => {
            steps.push(format!("⑥调用 ✗ 造参数数组失败：{error}"));
            return steps.join(" → ");
        }
    };
    for (index, arg) in args.iter().enumerate() {
        let value = match env.new_string(arg) {
            Ok(value) => value,
            Err(error) => {
                steps.push(format!("⑥调用 ✗ 参数转字符串失败：{error}"));
                return steps.join(" → ");
            }
        };
        if let Err(error) = env.set_object_array_element(&argv, index as i32, &value) {
            steps.push(format!("⑥调用 ✗ 写参数数组失败：{error}"));
            return steps.join(" → ");
        }
    }
    let null = JObject::null();
    // `invoke(Object obj, Object... args)` 是变长参数：第二个 JNI 实参必须是 **Object[]**，
    // 里面放那一个 String[]。直接把 String[] 当 varargs 传进去，Java 会把它摊成 20 个实参，
    // 报 IllegalArgumentException: wrong number of arguments: 20 expected: 1。
    let holder = match env.new_object_array(1, "java/lang/Object", JObject::null()) {
        Ok(array) => array,
        Err(error) => {
            steps.push(format!("⑥调用 ✗ 造 Object[] 失败：{error}"));
            return steps.join(" → ");
        }
    };
    if let Err(error) = env.set_object_array_element(&holder, 0, &argv) {
        steps.push(format!("⑥调用 ✗ 装参数数组失败：{error}"));
        return steps.join(" → ");
    }
    match env.call_method(
        &method,
        "invoke",
        "(Ljava/lang/Object;[Ljava/lang/Object;)Ljava/lang/Object;",
        &[JValue::Object(&null), JValue::Object(holder.as_ref())],
    ) {
        Ok(_) => {
            let (chain, _) = take_throwable(&mut env);
            steps.push(if chain.is_empty() {
                "⑥调用 ✓ main 正常返回（游戏自己退出了）".to_string()
            } else {
                format!("⑥调用 ✓ 但挂着异常：{chain}")
            });
        }
        Err(_) => {
            let (chain, frames) = take_throwable(&mut env);
            steps.push(format!("⑥调用 ✗ {chain}"));
            if !frames.is_empty() {
                steps.push(format!("堆栈 {frames}"));
            }
        }
    }
    let _ = crate::handoff::take_exception(&mut env);
    steps.join(" → ")
}

#[cfg(target_os = "android")]
fn set_property(env: &mut jni::JNIEnv, key: &str, value: &str) -> Result<(), String> {
    let name = env.new_string(key).map_err(|error| error.to_string())?;
    let body = env.new_string(value).map_err(|error| error.to_string())?;
    match env.call_static_method(
        "java/lang/System",
        "setProperty",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        &[(&name).into(), (&body).into()],
    ) {
        Ok(_) => {
            let _ = crate::handoff::take_exception(env);
            Ok(())
        }
        Err(_) => Err(take_throwable(env).0),
    }
}

/// `new URLClassLoader(new URL[]{ file:///… })`，逐个 jar 走 `File.toURI().toURL()`。
/// 不直接拼 `file://` 字符串：那条路会把路径里的 `%` 当转义解，实例名一旦带中文或空格
/// 就可能加载到别的文件，而报错只说「找不到类」。
#[cfg(target_os = "android")]
fn build_loader<'a>(
    env: &mut jni::JNIEnv<'a>,
    classpath: &[String],
) -> Result<jni::objects::JObject<'a>, String> {
    use jni::objects::JObject;

    let urls = env
        .new_object_array(classpath.len() as i32, "java/net/URL", JObject::null())
        .map_err(|error| format!("建 URL[] 失败：{error}"))?;
    // 每条 jar 借 3 个局部引用（File / URI / URL）。ART 的局部引用表是按需增长的链表，
    // 60 多个 jar 也就 200 来个；而 PushLocalFrame 在安卓上直接返回 ENOSYS，用不了。
    for (index, path) in classpath.iter().enumerate() {
        let text = env
            .new_string(path)
            .map_err(|error| format!("路径转字符串失败：{error}"))?;
        let file = env
            .new_object("java/io/File", "(Ljava/lang/String;)V", &[(&text).into()])
            .map_err(|error| format!("new File 失败：{error}"))?;
        let uri = env
            .call_method(&file, "toURI", "()Ljava/net/URI;", &[])
            .and_then(|value| value.l())
            .map_err(|error| format!("File.toURI 失败：{error}"))?;
        let url = env
            .call_method(&uri, "toURL", "()Ljava/net/URL;", &[])
            .and_then(|value| value.l())
            .map_err(|error| format!("URI.toURL 失败：{error}"))?;
        env.set_object_array_element(&urls, index as i32, &url)
            .map_err(|error| format!("写 URL[] 失败：{error}"))?;
    }
    // 用静态工厂而不是构造器：构造器在 Java 21+ 被标了 deprecated-for-removal，
    // newInstance 还稳。父加载器取默认的系统加载器（java.* 与 JDK 模块在那边）。
    // 返回描述符必须是 URLClassLoader 而不是 ClassLoader：这条工厂方法是协变返回，
    // libcore 与 JDK 都这么声明，写 ClassLoader 的话 ART 直接 NoSuchMethodError。
    let loader = env
        .call_static_method(
            "java/net/URLClassLoader",
            "newInstance",
            "([Ljava/net/URL;)Ljava/net/URLClassLoader;",
            &[(&urls).into()],
        )
        .and_then(|value| value.l())
        .map_err(|error| format!("URLClassLoader.newInstance 失败：{error}"))?;
    if loader.is_null() {
        let (chain, _) = take_throwable(env);
        return Err(if chain.is_empty() {
            "newInstance 返回 null".to_string()
        } else {
            chain
        });
    }
    Ok(loader)
}

/// ③.5 JPMS 普查：**只读反射，不改启动结果**。要分清两件被混在一起说的事——
/// 「`jdk.zipfs` 这个模块在不在 boot 层」和「我们的加载器看不看得见 `jdk.nio.zipfs.ZipPath`」。
/// `--add-modules` 是启动器（`libjli`）解析的选项，`JNI_CreateJavaVM` 只吃 JVM 级选项，而我们这里
/// `ignore_unrecognized = 1`，所以那两轮注入的 `--add-modules=jdk.zipfs` 很可能被静默丢掉过。
/// 四种加载器逐个 `Class.forName` + boot 层名单，一次把这两种可能分开。
#[cfg(target_os = "android")]
fn jpms_census<'a>(env: &mut jni::JNIEnv<'a>, loader: &jni::objects::JObject<'a>) -> String {
    use jni::objects::JValue;

    // 内部名是 `java/lang/ModuleLayer`（`Module` 才在 `java.lang.module` 包里）。上一版把两个
    // 包名混着写，反射先抛 NoClassDefFoundError，普查一行都没打出来。
    let boot = match env
        .call_static_method(
            "java/lang/ModuleLayer",
            "boot",
            "()Ljava/lang/ModuleLayer;",
            &[],
        )
        .and_then(|value| value.l())
    {
        Ok(value) => value,
        Err(_) => {
            let (chain, _) = take_throwable(env);
            let _ = env.exception_clear();
            let line = format!("取不到 boot 层（{chain}）");
            println!("[aurora-boot] JPMS 普查：{line}");
            return format!("③.5 JPMS ✗ {line}");
        }
    };
    if boot.is_null() {
        return "③.5 JPMS ✗ boot 层为 null".to_string();
    }
    let mut notes: Vec<String> = Vec::new();

    // boot 层里模块的总数，以及名字含 "zip" 的那几个（`jdk.zipfs` 在不在，这一句就够）。
    let mut zip_names: Vec<String> = Vec::new();
    let total = match env
        .call_method(&boot, "modules", "()Ljava/util/Set;", &[])
        .and_then(|value| value.l())
    {
        Ok(set) if !set.is_null() => {
            let size = env
                .call_method(&set, "size", "()I", &[])
                .and_then(|value| value.i())
                .unwrap_or(-1);
            let _ = env.exception_clear();
            if let Ok(iter) = env
                .call_method(&set, "iterator", "()Ljava/util/Iterator;", &[])
                .and_then(|value| value.l())
            {
                for _ in 0..size.max(0) {
                    let more = env
                        .call_method(&iter, "hasNext", "()Z", &[])
                        .and_then(|value| value.z())
                        .unwrap_or(false);
                    let _ = env.exception_clear();
                    if !more {
                        break;
                    }
                    let module = match env
                        .call_method(&iter, "next", "()Ljava/lang/Object;", &[])
                        .and_then(|value| value.l())
                    {
                        Ok(value) => value,
                        Err(_) => {
                            let _ = env.exception_clear();
                            break;
                        }
                    };
                    let name = env
                        .call_method(&module, "getName", "()Ljava/lang/String;", &[])
                        .and_then(|value| value.l())
                        .ok()
                        .map(|value| string_of(env, &value));
                    let _ = env.exception_clear();
                    if let Some(name) = name {
                        if name.contains("zip") {
                            zip_names.push(name);
                        }
                    }
                }
            }
            size
        }
        _ => {
            let _ = env.exception_clear();
            -1
        }
    };
    notes.push(format!("boot 层模块 {total} 个，含 zip 的 [{}]", zip_names.join(", ")));

    // 同一个类名在四种加载器下的可见性：boot（parent 传 null）、platform、system、我们的 loader。
    let class_name = match env.new_string("jdk.nio.zipfs.ZipPath") {
        Ok(value) => value,
        Err(_) => return "③.5 JPMS ✗ 类名转字符串失败".to_string(),
    };
    for (label, candidate) in visible_loaders(env, loader) {
        let seen = env.call_static_method(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
            &[(&class_name).into(), JValue::Bool(0), (&candidate).into()],
        );
        let mut failed = matches!(&seen, Err(_));
        if let Ok(value) = seen {
            match value.l() {
                Ok(obj) if !obj.is_null() => {}
                _ => failed = true,
            }
        }
        if failed {
            let (chain, _) = take_throwable(env);
            notes.push(format!(
                "{label}✗{}",
                if chain.is_empty() {
                    String::new()
                } else {
                    format!("（{}）", chain.chars().take(120).collect::<String>())
                }
            ));
        } else {
            notes.push(format!("{label}✓"));
        }
    }
    let line = notes.join(" / ");
    println!("[aurora-boot] JPMS 普查：{line}");
    format!("③.5 JPMS {line}")
}

/// 把当前线程的 context class loader 换成我们造的加载器，返回一句能进 logcat 的回执。
///
/// 这一句不是「保险」，是 Forge 26.4 能不能起来的分水岭：它的模块层是用 TCCL 当父加载器建的
/// （`Bootstrap.bootstrapMain`：`var cl = Thread.currentThread().getContextClassLoader();`
/// 然后 `ModuleLayer.boot().defineModulesWithOneLoader(cfg, cl)`，Bootstrap.java:112/121；
/// 同文件 :163 的注释直接写了「用当前加载器当父，不然就会拿到 bootstrap 加载器」）。
/// 桌面线的主线程 TCCL 天生是 `AppClassLoader`，父链平台层齐全，所以没人踩过；我们这条
/// `SDL_main` 是 `AttachCurrentThread` 出来的原生线程，TCCL 是空的，于是层的
/// `jdk.internal.loader.Loader.parent == null`，只能看 boot 层——`Loader.loadClass:510`
/// 就在那儿抛 `ClassNotFoundException: jdk.nio.zipfs.ZipPath`（securejarhandler
/// `ZipUtils.<clinit>`，2027-01-02 真机 22 帧栈第 1/6 帧）。
#[cfg(target_os = "android")]
fn set_context_loader(env: &mut jni::JNIEnv, loader: &jni::objects::JObject) -> String {
    let thread = match env
        .call_static_method("java/lang/Thread", "currentThread", "()Ljava/lang/Thread;", &[])
        .and_then(|value| value.l())
    {
        Ok(value) => value,
        Err(error) => return format!("✗ 取不到当前线程：{error}"),
    };
    let previous = env
        .call_method(
            &thread,
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l());
    // 读之前那次取值本身可能带个异常上来（Android 的 main 线程有时被 policy 拦），清掉再说。
    let _ = crate::handoff::take_exception(env);
    let before = match previous {
        Ok(value) if !value.is_null() => "原有加载器",
        Ok(_) => "空",
        Err(_) => "读不到",
    };
    if let Err(error) = env.call_method(
        &thread,
        "setContextClassLoader",
        "(Ljava/lang/ClassLoader;)V",
        &[loader.into()],
    ) {
        return format!("✗ {before} → 挂不上：{error}");
    }
    let current = env
        .call_method(
            &thread,
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l());
    let _ = crate::handoff::take_exception(env);
    match current {
        Ok(value) if !value.is_null() && env.is_same_object(&value, loader).unwrap_or(false) => {
            format!("✓ {before} → 我们的加载器")
        }
        Ok(value) if value.is_null() => "✗ 设完读回来还是空（setContextClassLoader 被吞了）".into(),
        Ok(_) => "✗ 设完读回来是别人".into(),
        Err(_) => "✗ 设完读不回来".into(),
    }
}

/// 每条通道自己的索引计数从 0 起，`ModuleBootstrap` 是按 `.0/.1/…` 读到空为止的。
const MODULE_INDEXED: &[(&str, &str)] = &[
    ("add-modules", "jdk.module.addmods."),
    ("add-exports", "jdk.module.addexports."),
    ("add-opens", "jdk.module.addopens."),
    ("add-reads", "jdk.module.addreads."),
    ("patch-module", "jdk.module.patch."),
    ("enable-native-access", "jdk.module.enable.native.access."),
];

/// 只有一条、不带索引的通道。
const MODULE_SINGLE: &[(&str, &str)] = &[
    ("limit-modules", "jdk.module.limitmods"),
    ("illegal-native-access", "jdk.module.illegal.native.access"),
];

/// 我们不走的路：`--module-path` / `--module` 会让 VM 自己建模块层并接管入口，
/// 而这条启动机器是「`-cp` 换成 URLClassLoader + 反射 main」（见 `classpath_loader`）。
/// 真遇到这两个就必须换方案，所以只报警、不假装翻过。
const MODULE_UNSUPPORTED: &[&str] = &["module-path", "upgrade-module-path", "module"];

/// 把版本 JSON 里的模块系统选项翻成 `ModuleBootstrap` 真正读的 system property。
///
/// 平时这一步是启动器 `libjli` 做的：它把 `--add-exports=m/p=target` 记成
/// `-Djdk.module.addexports.N=m/p=target` 再交给 `JNI_CreateJavaVM`（`ModuleBootstrap`
/// 读这些前缀的位置：`addModules()` 645、`decode("jdk.module.addreads.")` 688、
/// `jdk.module.addexports.` 726、`jdk.module.addopens.` 734、
/// `jdk.module.enable.native.access.` 862、`jdk.module.patch.` 635）。我们是直接 dlopen
/// `libjvm.so` 调 `JNI_CreateJavaVM`，中间没有 `libjli`，所以不翻 = 一个字都没下发；
/// 而且它不会报错——`-XX:+IgnoreUnrecognizedVMOptions` 把这些认不下的写法静默吞掉，
/// VM 照常用默认模块图起来。2027-01-02 那轮 `jdk.nio.zipfs.ZipPath` 的 CNFE 就卡在这。
///
/// 返回 `(原样保留的, 翻出来的 -D)`。翻译掉的原始写法不再重复下发。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn module_property_opts(args: &[String]) -> (Vec<String>, Vec<String>) {
    let mut kept: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut index = [0usize; 6];
    let mut cursor = 0usize;
    while cursor < args.len() {
        let arg = args[cursor].trim();
        let body = arg.trim_start_matches('-');
        // `--add-exports=m/p=target` 和 `--add-exports m/p=target` 两种写法版本 JSON 里都有。
        let (flag, value) = match body.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => {
                let next = args.get(cursor + 1).cloned();
                match next {
                    Some(value) if !value.starts_with('-') => (body, Some(value)),
                    _ => (body, None),
                }
            }
        };
        if let Some(position) = MODULE_INDEXED.iter().position(|(name, _)| *name == flag) {
            match value {
                Some(value) => {
                    out.push(format!(
                        "-D{}{}={}",
                        MODULE_INDEXED[position].1,
                        index[position],
                        value
                    ));
                    index[position] += 1;
                    cursor += if arg.contains('=') { 1 } else { 2 };
                    continue;
                }
                // 值缺失（下一条又是选项）：原样留着，让下一段日志看见它没被吃掉。
                None => {
                    kept.push(arg.to_string());
                    cursor += 1;
                    continue;
                }
            }
        }
        if let Some((_, prop)) = MODULE_SINGLE.iter().find(|(name, _)| *name == flag) {
            if let Some(value) = value {
                out.push(format!("-D{prop}={value}"));
                cursor += if arg.contains('=') { 1 } else { 2 };
                continue;
            }
        }
        if MODULE_UNSUPPORTED.contains(&flag) {
            println!(
                "[aurora-boot] 提示：版本 JSON 要 `{}`，这条进程内启动机器没实现（我们走 URLClassLoader + 反射 main），已原样下发。",
                arg
            );
        }
        kept.push(args[cursor].clone());
        cursor += 1;
    }
    (kept, out)
}

/// 普查要试的四种加载器。`getPlatformClassLoader` / `getSystemClassLoader` 取不到时用 null 占位，
/// 描述符里的 ClassLoader 参数允许 null（= boot 加载器）。
#[cfg(target_os = "android")]
fn visible_loaders<'a>(
    env: &mut jni::JNIEnv<'a>,
    ours: &jni::objects::JObject<'a>,
) -> Vec<(&'a str, jni::objects::JObject<'a>)> {
    use jni::objects::JObject;

    let mut out: Vec<(&str, JObject)> = Vec::new();
    out.push(("boot ", JObject::null()));
    out.push((
        "platform ",
        env.call_static_method(
            "java/lang/ClassLoader",
            "getPlatformClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l())
        .unwrap_or_else(|_| {
            let _ = env.exception_clear();
            JObject::null()
        }),
    ));
    out.push((
        "system ",
        env.call_static_method(
            "java/lang/ClassLoader",
            "getSystemClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|value| value.l())
        .unwrap_or_else(|_| {
            let _ = env.exception_clear();
            JObject::null()
        }),
    ));
    // 同一个对象再拿一个句柄（不是新建局部引用），只是为了让四种加载器在同一个 Vec 里同构。
    out.push(("我们的 ", unsafe { JObject::from_raw(ours.as_raw()) }));
    out
}

/// JString → Rust String，取不到给空串（普查里它只用于比对与打印，不该让任何一步失败）。
#[cfg(target_os = "android")]
fn string_of(env: &mut jni::JNIEnv, value: &jni::objects::JObject) -> String {
    let as_string: &jni::objects::JString = value.into();
    env.get_string(as_string)
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(target_os = "android")]
fn find_main<'a>(
    env: &mut jni::JNIEnv<'a>,
    class: &jni::objects::JObject<'_>,
) -> Result<jni::objects::JObject<'a>, String> {
    use jni::objects::JObject;

    // 要找的是 `main(String[])`，所以参数类型数组里放的是 **String[].class**，描述符写成
    // `[Ljava/lang/String;`（FindClass 认数组描述符）。放 String.class 的话 ART/JDK 都只会
    // 报 NoSuchMethodException: main(java.lang.String)，看着像游戏没有 main，其实是我们查错了。
    let args_class = env
        .find_class("[Ljava/lang/String;")
        .map_err(|error| format!("找不到 String[].class：{error}"))?;
    let params = env
        .new_object_array(1, "java/lang/Class", JObject::null())
        .map_err(|error| format!("建 Class[] 失败：{error}"))?;
    env.set_object_array_element(&params, 0, &args_class)
        .map_err(|error| format!("写 Class[] 失败：{error}"))?;
    let name = env
        .new_string("main")
        .map_err(|error| format!("方法名转字符串失败：{error}"))?;
    let method = env
        .call_method(
            class,
            "getMethod",
            "(Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;",
            &[(&name).into(), (&params).into()],
        )
        .and_then(|value| value.l())
        .map_err(|_| take_throwable(env).0)?;
    if method.is_null() {
        let (chain, _) = take_throwable(env);
        return Err(if chain.is_empty() {
            "getMethod 返回 null".to_string()
        } else {
            chain
        });
    }
    Ok(method)
}

/// 取走挂着的异常，返回「cause 链」和「最深那一环的栈帧（逐帧另起行打印，回执里只留前三帧）」。
/// 反射调用套的是 InvocationTargetException，它的 toString 只有类名，真错在 cause 上；
/// LWJGL 的加载失败又要再多剥一层（ExceptionInInitializerError → UnsatisfiedLinkError）。
#[cfg(target_os = "android")]
fn take_throwable(env: &mut jni::JNIEnv) -> (String, String) {
    use jni::objects::JObject;

    let thrown = match env.exception_occurred() {
        Ok(value) => value,
        Err(_) => return (String::new(), String::new()),
    };
    if thrown.is_null() {
        let _ = env.exception_clear();
        return (String::new(), String::new());
    }
    let _ = env.exception_clear();
    let mut chain: Vec<String> = Vec::new();
    let mut frames = String::new();
    let mut cursor = JObject::from(thrown);
    // 8 环，不是 4：2027-01-02 那轮链正好是 `InvocationTargetException ← InvocationTargetException
    // ← ExceptionInInitializerError ← RuntimeException: ClassNotFoundException`，四层封套把真正的
    // 根因（`ClassNotFoundException` 自己）挤出了窗口，于是 `getStackTrace` 一次都没调用，
    // 「谁触发了那个静态块」这条最该看的线索等于没测。
    for _ in 0..8 {
        chain.push(throwable_text(env, &cursor));
        let cause = env
            .call_method(&cursor, "getCause", "()Ljava/lang/Throwable;", &[])
            .and_then(|value| value.l())
            .unwrap_or_else(|_| JObject::null());
        let _ = env.exception_clear();
        if cause.is_null() {
            frames = throwable_frames(env, &cursor);
            break;
        }
        cursor = cause;
    }
    if frames.is_empty() {
        // 窗口用完还没到根因：至少把最后一环的帧打出来，别整轮白跑。
        frames = throwable_frames(env, &cursor);
    }
    (chain.join(" ← "), frames)
}

#[cfg(target_os = "android")]
fn throwable_text(env: &mut jni::JNIEnv, throwable: &jni::objects::JObject) -> String {
    let value = env
        .call_method(throwable, "toString", "()Ljava/lang/String;", &[])
        .and_then(|value| value.l());
    let text = match value {
        Ok(obj) if !obj.is_null() => {
            let as_string: &jni::objects::JString = (&obj).into();
            env.get_string(as_string)
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default()
        }
        _ => String::new(),
    };
    let _ = env.exception_clear();
    text
}

/// 栈帧取最深那一环：**逐帧另起行打印**，回执里只留前三帧 + 总深度。
/// 为什么不再把一长串帧塞进同一行：logcat 单行约 4 KB 就截，而真正该改代码的是
/// `Caused by` 之后第 2～6 帧（静态块的那个调用方），它们排在「④主类 ✗ … → 堆栈 …」
/// 这行的末尾，5 帧 + 截断的组合正好把最有用的那几条吃掉。2027-01-02 那轮
/// `jdk.nio.zipfs.ZipPath` 的 CNFE 就是这么看不见调用方的。
#[cfg(target_os = "android")]
fn throwable_frames(env: &mut jni::JNIEnv, throwable: &jni::objects::JObject) -> String {
    use jni::objects::JObjectArray;

    let array = match env
        .call_method(
            throwable,
            "getStackTrace",
            "()[Ljava/lang/StackTraceElement;",
            &[],
        )
        .and_then(|value| value.l())
    {
        Ok(value) => value,
        Err(_) => {
            let _ = env.exception_clear();
            return String::new();
        }
    };
    let array: &JObjectArray = (&array).into();
    let total = env.get_array_length(array).unwrap_or(0).max(0);
    let limit = total.min(16);
    let mut out: Vec<String> = Vec::with_capacity(limit as usize);
    for index in 0..limit {
        if let Ok(element) = env.get_object_array_element(array, index) {
            let text = throwable_text(env, &element);
            println!("[aurora-boot] 堆栈 {}/{} {text}", index + 1, total);
            out.push(text);
        }
    }
    let _ = env.exception_clear();
    if out.is_empty() {
        return String::new();
    }
    let head: Vec<&str> = out.iter().take(3).map(String::as_str).collect();
    format!("[共 {total} 帧] {}", head.join(" · "))
}

/// 随 APK 装的那两颗原生库（`liblwjgl.so` / `libSDL3.so`）从哪儿取。
///
/// 装一次路径变一次（`/data/app/~~随机=com.aurora.launcher-随机/…`），从包名拼不出来；最稳的
/// 事实是 `libaurora_launcher_lib.so` 一定已经映射进本进程，于是从 `/proc/self/maps` 读它的路径。
/// 但 AGP 8 默认 `extractNativeLibs=false`——包里 `.so` 是 STORED 的，maps 里写的是
/// `<base.apk>!/lib/<abi>/xxx.so`，`/data/app/…/lib/arm64` 下只有指向这个内嵌路径的符号链接，
/// 而 `!/` 只有 linker 认识，`Path::is_file()` 对它恒为 false。真机上 LWJGL 报
/// `liblwjgl.so not found in org.lwjgl.librarypath=…` 就是这么来的：复制那一步静默没做。
/// 所以这种形态要回到 APK 这份 zip 里把 `.so` 解出来。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
enum BundledSource {
    /// 传统形态（`extractNativeLibs=true`）：真目录，直接复制。
    Dir(std::path::PathBuf),
    /// 库还在 APK 里：按 zip 条目 `lib/<abi_dir>/<name>` 解出来。
    Apk {
        path: std::path::PathBuf,
        abi_dir: String,
    },
}

impl BundledSource {
    /// 写进日志的来路，一句话说清「从哪个文件的哪个目录取的」。
    fn label(&self) -> String {
        match self {
            BundledSource::Dir(dir) => dir.display().to_string(),
            BundledSource::Apk { path, abi_dir } => format!("{}!/{abi_dir}", path.display()),
        }
    }
}

/// 取 maps 一行的路径字段。格式是 `起-止 权限 偏移 设备 inode 路径`，路径本身可能含空格，
/// 所以按前五个字段切、剩下的整段当路径；文件被换掉过（覆盖安装后老进程还在跑）会多一个
/// ` (deleted)` 尾巴。匿名映射没有第六段，返回 None。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn map_path(line: &str) -> Option<&str> {
    let rest = line.splitn(6, char::is_whitespace).nth(5)?;
    let rest = rest.trim().trim_end_matches(" (deleted)").trim_end();
    (!rest.is_empty() && rest.starts_with('/')).then_some(rest)
}

/// 本进程自己的 `.so` 在 maps 里的映射路径。`read_to_string` 会因为一个非 UTF-8 字节整体失败，
/// `/proc` 又什么都可能混进来，所以按字节读再 lossy；读不到就把 OS 错误原样带出去，不再静默 None。
#[cfg(target_os = "android")]
fn self_maps() -> Result<String, String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open("/proc/self/maps").map_err(|e| format!("打开 /proc/self/maps 失败：{e}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("读 /proc/self/maps 失败：{e}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// 把上一轮 HotSpot 写的 `hs_err_pid*.log` 逐行转进 logcat，读完删掉。
///
/// 为什么走这条路：release 包不可调试（`run-as` 直接报 `package not debuggable`），adb 也进不了
/// `/data/user/0/…`，而进程是 signal 11 死的——我们自己那行代码不会再有机会执行。HotSpot 那份报告
/// 是当场唯一能把「signal 11」落到具体哪颗 `.so` 哪个符号的证据：libsigchain 自己打出来的两条栈
/// 只给到 `#03 pc 00286f2c (+0)`，帧落在它认不出的映射里，连库名都没有。
/// 头 160 行覆盖 `# Problematic frame` 到 `Native frames:` 整段；剩下的只在出现帧行时补打，
/// 免得几百行 `Memory:`/`VM Arguments` 把 logcat 冲掉。
#[cfg(target_os = "android")]
fn dump_crash_reports(dir: &str) {
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(name) => name.to_string(),
                None => continue,
            };
            if name.starts_with("hs_err_pid") && name.ends_with(".log") {
                found.push(path);
            }
        }
    }
    if found.is_empty() {
        println!("[aurora-boot] 崩溃报告：{dir} 下没有 hs_err_pid*.log（上一轮没崩，或 HotSpot 的处理器没跑）");
        return;
    }
    found.sort();
    for path in found {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        println!(
            "[aurora-boot] 崩溃报告 {}：{} B / {} 行",
            path.display(),
            text.len(),
            text.lines().count()
        );
        for line in text.lines().take(160) {
            println!("[aurora-boot] hs_err| {line}");
        }
        for line in text.lines().skip(160) {
            let frame = line.starts_with("V ")
                || line.starts_with("C ")
                || line.starts_with("j ")
                || line.starts_with("J ")
                || line.contains("Native frames")
                || line.contains("Problematic");
            if frame {
                println!("[aurora-boot] hs_err+ {line}");
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// 起 JVM 之前把十颗库逐个 dlopen 一遍。成功返回一句可以写进日志的结论，失败返回的就是要显示给
/// 用户的那句话——「包不完整：缺 libshaderc.so」，带 linker 原话。
///
/// 为什么值得自己先 dlopen 一次：MC 那边七个 loader 有六个致命，缺库的现场是一份只有
/// `Failed to locate library: libopenal.so` 的 crash report，看不出是我们没给还是给了但 linker 不收。
/// 而 `open_lib` 走的是绝对路径，linker 会顺带把传递依赖一起解析——但只解析「已经在内存里或
/// 在命名空间搜索路径上」的那些，所以「libfreetype 在但 libpng16 没落位」这种也算在这一步里
/// 露出来，代价是要先把包内的依赖顺序自己解决（见下）。
///
/// 拿到的句柄故意不 dlclose：这些库 JVM 起来之后本来就要用，同一个进程里同一颗再开一次是
/// refcount +1；反过来若真去 close，反而可能把已经映射的符号表拆了。
#[cfg(target_os = "android")]
fn preflight_native_libs(natives_dir: &str, names: &[&str]) -> Result<String, String> {
    let dir = std::path::Path::new(natives_dir);
    // 先把整包过一遍，让被依赖的那颗先进全局组。bionic 解析 DT_NEEDED 时只看命名空间的
    // 搜索路径和「已经装上的库」，不会去看调用方那颗 `.so` 旁边的目录，所以真机上第一轮
    // 报的就是 `libopenal.so … library "libc++_shared.so" not found`——两颗明明在同一目录。
    // 依赖图不硬编码（各 ABI 的包内容会变），改成不动点迭代：一轮装不进的，下一轮可能就进了。
    let mut pending: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("读不了 {natives_dir}：{e}"))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(".so")))
        .collect();
    pending.sort();
    let mut loaded = 0usize;
    let mut errs: Vec<(String, String)> = Vec::new();
    loop {
        let mut still = Vec::new();
        let mut progress = false;
        for path in pending.drain(..) {
            match crate::android_runtime::open_lib(&path) {
                Ok(_) => {
                    loaded += 1;
                    progress = true;
                }
                Err(detail) => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("?")
                        .to_string();
                    errs.push((name, detail));
                    still.push(path);
                }
            }
        }
        pending = still;
        if pending.is_empty() || !progress {
            break;
        }
    }
    let mut sizes = Vec::new();
    for name in names {
        // SDL 那颗按 soname 验，不拼实例目录：它只随 APK 装在 nativeLibraryDir，由
        // `SDLActivity` 用 `System.loadLibrary` 装上，LWJGL 那边也必须落到同一份实例上
        // （理由见 `launch.rs` 里 `LWJGL_LIB_PROPS` 的注释）。这里能按名字 dlopen 到，
        // 就说明本进程命名空间的搜索路径里有它，MC 那条 `loadNativeFromSystem("libSDL3.so")`
        // 走的是同一条路。
        let by_name = *name == "libSDL3.so";
        let path = if by_name {
            std::path::PathBuf::from(name)
        } else {
            dir.join(name)
        };
        if !by_name && !path.is_file() {
            return Err(format!("包不完整：缺 {name}（{natives_dir} 里没有这颗）"));
        }
        if let Err(detail) = crate::android_runtime::open_lib(&path) {
            // 报最后一轮的错：第一轮那条常常只是「依赖还没进全局组」，最后一轮才是真根因。
            let root = errs
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .map(|(_, d)| d.clone())
                .unwrap_or(detail);
            return Err(format!("包不完整：{name} 加载失败（{root}）"));
        }
        sizes.push(format!(
            "{name} {}",
            if by_name {
                "按名命中".to_string()
            } else {
                path.metadata().map(|m| m.len()).unwrap_or(0).to_string()
            }
        ));
    }
    Ok(format!(
        "原生层装入 {loaded} 颗、{} 颗致命库可加载：{}",
        names.len(),
        sizes.join(" ")
    ))
}

/// 从 maps 里列出随包原生库的可能来路，按可信度排序，交给调用方逐个试。
///
/// maps 里这一行的写法不止一种：linker 认 `!/lib/<abi>/xxx.so`，但内核打的是 fd 对应的文件，
/// 这台 HyperOS 只给裸 `/data/app/~~…/base.apk`。裸形态下没法从路径区分是哪一颗 `.so`，
/// 所以只能按「本进程的包名」排优先级——maps 里第一条 `.apk` 很可能是 WebView 的包。
#[cfg(target_os = "android")]
fn bundled_sources() -> Result<Vec<BundledSource>, String> {
    let maps = self_maps()?;
    let lines = maps.lines().count();
    let pkg = process_package();
    let mut ours: Vec<BundledSource> = Vec::new();
    let mut others: Vec<BundledSource> = Vec::new();
    let mut sample = String::new();
    for line in maps.lines() {
        // 一条都没认出来时，真机上最想知道的就是我们那颗到底怎么写在 maps 里。
        if sample.is_empty() && line.contains("aurora") {
            sample = line.trim().chars().take(180).collect();
        }
        let Some(path) = map_path(line) else { continue };
        let (apk, entry) = match path.split_once("!/") {
            Some((apk, entry)) => (apk, Some(entry)),
            // extractNativeLibs=true 的老形态：maps 里就是真目录下的 `.so`，直接拿它的父目录。
            None if path.ends_with(".so") && path.contains("aurora_launcher_lib") => {
                let dir = std::path::Path::new(path)
                    .parent()
                    .filter(|p| p.file_name().is_some())
                    .map(|p| BundledSource::Dir(p.to_path_buf()));
                match dir {
                    Some(source) => push_candidate(source, &pkg, &mut ours, &mut others),
                    None => continue,
                };
                continue;
            }
            None if path.ends_with(".apk") && path.starts_with("/data/app/") => (path, None),
            _ => continue,
        };
        let source = match entry {
            Some(entry) => apk_source(apk, entry),
            None => Some(BundledSource::Apk {
                path: std::path::PathBuf::from(apk),
                abi_dir: abi_dir_for_this_process().to_string(),
            }),
        };
        if let Some(source) = source {
            push_candidate(source, &pkg, &mut ours, &mut others);
        }
    }
    let mut out = std::mem::take(&mut ours);
    out.append(&mut others);
    out.truncate(4);
    if out.is_empty() {
        return Err(format!(
            "{lines} 行 maps 里既没有 `!/lib/…` 内嵌映射，也没有 /data/app 下的 .apk 映射（样例「{}」）",
            if sample.is_empty() { "无" } else { sample.as_str() }
        ));
    }
    Ok(out)
}

/// 按「本包优先、其余兜底」把一条来路放进对应桶，同一条只留一次。
#[cfg(target_os = "android")]
fn push_candidate(
    source: BundledSource,
    pkg: &str,
    ours: &mut Vec<BundledSource>,
    others: &mut Vec<BundledSource>,
) {
    let label = source.label();
    // 本进程那颗的映射一定来自本包目录；包名对得上的排前面，其余留作兜底。
    let ours_hit = label.contains("aurora_launcher_lib") || (!pkg.is_empty() && label.contains(pkg));
    let bucket = if ours_hit { ours } else { others };
    if !bucket.iter().any(|seen| seen.label() == label) {
        bucket.push(source);
    }
}

/// 本进程包名，用来在 maps 的裸 `base.apk` 里认出我们自己那份。带 `:service` 后缀的进程名要切掉。
#[cfg(target_os = "android")]
fn process_package() -> String {
    let raw = match std::fs::read("/proc/self/cmdline") {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => return String::new(),
    };
    raw.split('\0')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// 这一档 APK 用的原生库目录名，跟指针宽度一致（32 位那条线是 armeabi-v7a）。APK 里读 `!/lib/…`
/// 和 JNA aar 里的 `jni/…` 用的是同一套 ABI 名，所以预取那步在主机上也要能编，不加 cfg。
pub(crate) fn abi_dir_for_this_process() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "arm64-v8a"
    } else {
        "armeabi-v7a"
    }
}

/// `base.apk` + `lib/arm64-v8a/xxx.so` 这样一段内嵌路径拆成 APK 与 ABI 目录。条目不是
/// `lib/<abi>/` 形态（比如 resources.arsc 那种直接映射）就不算来路。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn apk_source(apk: &str, entry: &str) -> Option<BundledSource> {
    let mut parts = entry.split('/');
    if parts.next() != Some("lib") {
        return None;
    }
    let abi_dir = parts.next().filter(|abi| !abi.is_empty() && parts.next().is_some())?;
    Some(BundledSource::Apk {
        path: std::path::PathBuf::from(apk),
        abi_dir: abi_dir.to_string(),
    })
}

/// 把随 APK 装的原生库放进 natives 目录。源里没有这一颗返回 `Ok(None)`（那一档没编，不是错误）；
/// 大小一致就不重写，避免每次启动都刷一遍。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn install_bundled_library(
    source: &BundledSource,
    natives_dir: &std::path::Path,
    name: &str,
) -> Result<Option<String>, String> {
    std::fs::create_dir_all(natives_dir).map_err(|e| format!("创建 natives 目录失败：{e}"))?;
    let dst = natives_dir.join(name);
    match source {
        BundledSource::Dir(dir) => {
            let src = dir.join(name);
            if !src.is_file() {
                return Ok(None);
            }
            let len = std::fs::metadata(&src).map_err(|e| e.to_string())?.len();
            if std::fs::metadata(&dst).map(|m| m.len() == len).unwrap_or(false) {
                return Ok(Some(dst.display().to_string()));
            }
            std::fs::copy(&src, &dst).map_err(|e| format!("复制 {name} 失败：{e}"))?;
            Ok(Some(dst.display().to_string()))
        }
        BundledSource::Apk { path, abi_dir } => {
            let file = std::fs::File::open(path)
                .map_err(|e| format!("打开 APK {} 失败：{e}", path.display()))?;
            let mut archive =
                zip::ZipArchive::new(file).map_err(|e| format!("APK 读成 zip 失败：{e}"))?;
            let entry = format!("lib/{abi_dir}/{name}");
            let mut src = match archive.by_name(&entry) {
                Ok(item) => item,
                Err(zip::result::ZipError::FileNotFound) => return Ok(None),
                Err(error) => return Err(format!("读 {entry} 失败：{error}")),
            };
            let len = src.size();
            if std::fs::metadata(&dst).map(|m| m.len() == len).unwrap_or(false) {
                return Ok(Some(dst.display().to_string()));
            }
            let mut out = std::fs::File::create(&dst)
                .map_err(|e| format!("建 {} 失败：{e}", dst.display()))?;
            std::io::copy(&mut src, &mut out).map_err(|e| format!("解出 {name} 失败：{e}"))?;
            Ok(Some(dst.display().to_string()))
        }
    }
}

/// 安卓首启写进 `options.txt` 的低负载预设。每一项都是 26.4 的真键名与真取值格式，
/// 从 `client-26.4.1.jar` 的 `net/minecraft/client/Options.class` 里核出来的，不是照抄旧版：
///
/// * 行式是 `键:值`，读侧 `OPTION_SPLITTER = Splitter.on(':').limit(2)`（`bipush 58` = `':'`），
///   写侧的值走 `OptionInstance.codec().encodeStart(JsonOps.INSTANCE, get())`，所以布尔就是
///   `true`/`false`、浮点就是 `0.5` 这种 JSON 数字。
/// * 枚举取的是各自 codec 里的序列化名，不是枚举常量名：`CloudStatus.OFF` 的名字字面量就是
///   `false`（`FAST`→`fast`、`FANCY`→`true`），`GraphicsPreset.FAST`→`fast`，
///   `InactivityFpsLimit` 两个值是 `minimized`/`afk`（默认 `AFK`）。
/// * `particles` 用的是 `ParticleStatus.LEGACY_CODEC`（构造点 `getstatic LEGACY_CODEC`），
///   即按 `id` 存，`MINIMAL.id == 2`。
///
/// 为什么是这几项：`inactivityFpsLimit` 的默认值 `afk` 会让《Minecraft》在 60 秒没有输入时把帧率
/// 上限压到 `min(framerateLimit, 30)`、600 秒压到 10（`FramerateLimitTracker.getFramerateLimit`
/// 的 tableswitch），手机上「盯着屏幕看两秒就变幻灯片」就是这一条；改成 `minimized` 只保留
/// 窗口最小化时的节流。其余几项是纯填充率与区块开销。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const LOWLOAD_OPTIONS: &[(&str, &str)] = &[
    ("renderDistance", "2"),
    ("simulationDistance", "2"),
    ("graphicsPreset", "fast"),
    ("cloudStatus", "false"),
    ("ambientOcclusion", "false"),
    ("entityShadows", "false"),
    ("vignette", "false"),
    ("improvedFog", "false"),
    ("improvedTransparency", "false"),
    ("cutoutLeaves", "false"),
    ("mipmapLevels", "0"),
    ("maxAnisotropyBit", "0"),
    ("biomeBlendRadius", "0"),
    ("menuBackgroundBlurriness", "0"),
    ("screenEffectScale", "0.0"),
    ("fovEffectScale", "0.0"),
    ("entityDistanceScaling", "0.5"),
    ("particles", "2"),
    ("inactivityFpsLimit", "minimized"),
    ("enableVsync", "false"),
];

/// 没属性时给手机端的 JIT 档。空串 = 什么都不塞，走 HotSpot 默认的分层编译。
///
/// 0.7.5.4 及之前这里是 `-Xint`，因为 round E/F/G 三轮里「任何开 JIT 的组合」都在建窗口之后真
/// 段错误，只有解释执行出过帧。根因不在 JIT，在我们的运行环境丢信号处置：JNA 找 `flite` 那次
/// `Runtime.exec` 走 `libandroid-spawn.so`（bionic 的 posix_spawn 是 vfork 语义），exec 之前把
/// **父进程**的 SIGSEGV 处置打回 `SIG_DFL`，于是连 HotSpot 本来会自己改 pc 修掉的轮询缺页都没人接。
/// 两处修好之后 JIT 是真能跑的，同一台机同一份包：`interpreted mode` 的 F3 是 3 fps /
/// Server 100.9ms，`mixed mode` 是 65/59/64/60 fps / Server 6.2/6.6/5.5/7.0ms。
/// 解释执行仍然能用 `debug.aurora.jvmopts=-Xint` 拿回来（对照轮要留着）。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const ANDROID_JIT_DEFAULT: &str = "";

/// 属性值 → （真正注入的参数串, 来源标签）。抽出来是因为建 VM 那段整块是 `cfg(android)`，
/// 在宿主机上根本编译不到；判断逻辑本身跟平台无关，就该能在宿主机上测。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn jit_options(property: &str) -> (&str, &'static str) {
    match property {
        "" => (ANDROID_JIT_DEFAULT, "内置默认"),
        "none" => ("", "属性=none"),
        other => (other, "属性"),
    }
}

/// 把预设并进已有的 `options.txt` 文本，返回（新文件内容, 这次真正新增或改动的 `键:值`）。
///
/// `override_existing` 为真时替换预设里那些键的旧行；为假时**只补文件里没有的键**，已有的行
/// 原样留着——玩家在游戏内视频设置里动过的东西不该每次启动都被抹平。原有行序与 `dataVersion`
/// 那一行都不动，预设项追加在文件末尾；读侧是 `Splitter.on(':').limit(2)`，追加的行照旧生效。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn merge_lowload_options(existing: Option<&str>, override_existing: bool) -> (String, Vec<String>) {
    let mut kept: Vec<String> = Vec::new();
    let mut seen: Vec<&'static str> = Vec::new();
    let mut changed: Vec<String> = Vec::new();
    if let Some(text) = existing {
        for line in text.lines() {
            let key = line.split(':').next().unwrap_or("");
            let Some((name, value)) = LOWLOAD_OPTIONS.iter().find(|(k, _)| *k == key) else {
                kept.push(line.to_string());
                continue;
            };
            if seen.contains(name) {
                // 旧文件里同一个键写了两遍，只认第一条；留着两行会互相覆盖。
                continue;
            }
            seen.push(name);
            let wanted = format!("{name}:{value}");
            if override_existing && line != wanted {
                changed.push(wanted.clone());
                kept.push(wanted);
            } else {
                kept.push(line.to_string());
            }
        }
    }
    for (key, value) in LOWLOAD_OPTIONS {
        if seen.contains(key) {
            continue;
        }
        let wanted = format!("{key}:{value}");
        kept.push(wanted.clone());
        changed.push(wanted);
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    (out, changed)
}

/// 落盘。标记文件 `<game>/aurora-lowload.stamp` 决定这份预设是「本机第一次应用」还是「已经
/// 应用过、之后交给玩家」，所以覆盖只发生一次，玩家后续在游戏里的改动不会被反复抹掉。
/// `debug.aurora.lowload` 是测试口：`0` 整个跳过，`force` 每次启动都覆盖（A/B 用）。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn apply_lowload_options(game_dir: &str) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    let mode = crate::debug_prop("debug.aurora.lowload");
    #[cfg(not(target_os = "android"))]
    let mode = String::new();
    lowload_apply(game_dir, &mode)
}

/// 真正干活的那一层。`mode` 单独收成参数，是因为上面那段读属性整个是 `cfg(android)`，
/// 宿主机上永远走不到——而 `force` / `restore` 这两档恰恰是帧率对照要用的，必须能测。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn lowload_apply(game_dir: &str, mode: &str) -> Result<Vec<String>, String> {
    if mode == "0" {
        return Ok(Vec::new());
    }
    let path = std::path::Path::new(game_dir).join("options.txt");
    let stamp = std::path::Path::new(game_dir).join("aurora-lowload.stamp");
    let bak = std::path::Path::new(game_dir).join("options.txt.aurora-bak");
    if mode == "restore" {
        // 预设动的是玩家自己的文件，就得留一条放回原样的路。帧率 A/B 的「关」那一侧也只能靠它：
        // 这份文件在 app 内部目录，adb 读不到（`shell:ext_data_rw 660`，test17 实测）。
        return match std::fs::read_to_string(&bak) {
            Ok(text) => {
                std::fs::write(&path, &text)
                    .map_err(|e| format!("写 {} 失败：{e}", path.display()))?;
                let _ = std::fs::remove_file(&stamp);
                Ok(vec!["restore:玩家原件已放回".to_string()])
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(format!("没有 {}，没有可放回的原件", bak.display()))
            }
            Err(error) => Err(format!("读 {} 失败：{error}", bak.display())),
        };
    }
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("读 {} 失败：{error}", path.display()));
            }
            None
        }
    };
    let first_apply = !stamp.exists();
    let force = mode == "force";
    let override_existing = force || first_apply || existing.is_none();
    let (text, changed) = merge_lowload_options(existing.as_deref(), override_existing);
    if changed.is_empty() && !override_existing {
        return Ok(changed);
    }
    if let Some(text) = &existing {
        if !bak.exists() {
            // 只在第一次动这份文件之前存一份原件，之后不再覆盖——否则「放回原样」放回去的
            // 会是上一轮已经改过的版本。
            let _ = std::fs::write(&bak, text);
        }
    }
    std::fs::write(&path, &text).map_err(|e| format!("写 {} 失败：{e}", path.display()))?;
    if !stamp.exists() {
        // 标记内容就是这份预设本身，出问题的时候在日志之外还有一份能对着看的原件。
        let _ = std::fs::write(&stamp, format!("{}\n", LOWLOAD_OPTIONS
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join("\n")));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::{
        apk_source, apply_lowload_options, install_bundled_library, jit_options, lowload_apply,
        map_path, merge_lowload_options, module_property_opts, BundledSource,
        ANDROID_JIT_DEFAULT, LOWLOAD_OPTIONS,
    };
    use std::fs;
    use std::io::Write;
    use std::path::Path;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    #[test]
    fn bundled_library_lands_in_natives_and_refreshes_when_size_differs() {
        let root = temp("bundled");
        let lib = root.join("lib");
        let natives = root.join("natives").join("26.4.1");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("liblwjgl.so"), b"ELF").unwrap();
        let source = BundledSource::Dir(lib.clone());

        let dst = install_bundled_library(&source, &natives, "liblwjgl.so")
            .unwrap()
            .expect("源在就该给出落点");
        assert!(Path::new(&dst).is_file());
        assert!(dst.ends_with("liblwjgl.so"));
        // 换过一颗之后必须重刷，不能让旧的那颗留在机上继续顶着头一项搜索路径。
        fs::write(lib.join("liblwjgl.so"), b"ELF-longer").unwrap();
        install_bundled_library(&source, &natives, "liblwjgl.so").unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"ELF-longer");
        // 这一档没编时是 None，不是错误。
        assert!(install_bundled_library(&source, &natives, "libSDL3.so")
            .unwrap()
            .is_none());
        let _ = fs::remove_dir_all(&root);
    }

    /// `extractNativeLibs=false` 的形态：库只在 APK 这份 zip 里，`lib/<abi>/` 下是死链。
    /// 真机走的就是这一条，所以它必须自己能把 `.so` 解出来。
    #[test]
    fn bundled_library_is_unpacked_from_the_apk_when_not_extracted() {
        let root = temp("bundled-apk");
        let apk = root.join("base.apk");
        let natives = root.join("natives").join("26.4.1");
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&apk).unwrap());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, body) in [
                ("lib/arm64-v8a/liblwjgl.so", b"ELF-lwjgl".as_slice()),
                ("lib/arm64-v8a/libSDL3.so", b"ELF-sdl".as_slice()),
                ("lib/armeabi-v7a/liblwjgl.so", b"ELF-v7".as_slice()),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(body).unwrap();
            }
            zip.finish().unwrap();
        }
        let source = BundledSource::Apk {
            path: apk.clone(),
            abi_dir: "arm64-v8a".to_string(),
        };
        let dst = install_bundled_library(&source, &natives, "liblwjgl.so")
            .unwrap()
            .expect("APK 里有就该解出来");
        assert_eq!(fs::read(&dst).unwrap(), b"ELF-lwjgl");
        assert!(install_bundled_library(&source, &natives, "libSDL3.so")
            .unwrap()
            .is_some());
        // 只有别的 ABI 有这颗时仍然是 None，不是错误。
        assert!(install_bundled_library(
            &BundledSource::Apk {
                path: apk,
                abi_dir: "x86_64".to_string(),
            },
            &natives,
            "liblwjgl.so"
        )
        .unwrap()
        .is_none());
        let _ = fs::remove_dir_all(&root);
    }

    /// maps 那一行的路径字段不能按「最后一个空白段」取：` (deleted)` 会把尾巴换成
    /// `deleted)`，含空格的路径会被切两半，这两种写法真机都出现过。
    #[test]
    fn map_path_takes_the_sixth_field_whole() {
        let apk = "/data/app/~~n8QfQ=com.aurora.launcher-Ka9x=/base.apk";
        assert_eq!(
            map_path(&format!(
                "7800000000-7800100000 r--p 00000000 fe:12 12345 {apk}!/lib/arm64-v8a/libaurora_launcher_lib.so"
            )),
            Some(&format!("{apk}!/lib/arm64-v8a/libaurora_launcher_lib.so")[..])
        );
        // 覆盖安装之后老映射带 (deleted)。
        assert_eq!(
            map_path(&format!(
                "7800000000-7800100000 r--p 00000000 fe:12 12345 {apk}!/lib/arm64-v8a/libaurora_launcher_lib.so (deleted)"
            )),
            Some(&format!("{apk}!/lib/arm64-v8a/libaurora_launcher_lib.so")[..])
        );
        // 匿名映射没有路径段，别把 inode 当成路径。
        assert_eq!(map_path("7800000000-7800100000 ---p 00000000 fe:12 12345"), None);
        assert_eq!(
            map_path("7c00000000-7c00100000 r-xp 00000000 fe:12 9 /data/app/x-y/lib/arm64/libaurora_launcher_lib.so"),
            Some("/data/app/x-y/lib/arm64/libaurora_launcher_lib.so")
        );
    }

    /// 内嵌条目只有 `lib/<abi>/<name>` 这一种形态算来路，`resources.arsc` 那种直接映射不算。
    #[test]
    fn apk_source_needs_a_lib_shaped_entry() {
        let source = apk_source("/data/app/x/base.apk", "lib/arm64-v8a/libaurora_launcher_lib.so")
            .expect("lib/<abi>/<name> 是来路");
        assert_eq!(source.label(), "/data/app/x/base.apk!/arm64-v8a");
        assert!(apk_source("/data/app/x/base.apk", "resources.arsc").is_none());
        assert!(apk_source("/data/app/x/base.apk", "lib/libaurora_launcher_lib.so").is_none());
    }

    /// 没有 options.txt 时（全新实例），预设就是整份文件，每一项都得落进去。
    #[test]
    fn lowload_preset_fills_a_missing_file() {
        let (text, changed) = merge_lowload_options(None, true);
        assert_eq!(changed.len(), LOWLOAD_OPTIONS.len());
        for (key, value) in LOWLOAD_OPTIONS {
            assert!(
                text.contains(&format!("{key}:{value}\n")),
                "{key}:{value} 没写进去"
            );
        }
        assert!(text.ends_with('\n'), "每行都得有自己的换行，末行也不能缺");
    }

    /// 已经有文件、且不是第一次应用时：玩家设过的值一个字都不许改，缺的键才补。
    #[test]
    fn lowload_preset_keeps_what_the_player_set() {
        let (text, changed) =
            merge_lowload_options(Some("dataVersion:4440\nrenderDistance:16\nlang:zh_cn\n"), false);
        assert!(text.starts_with("dataVersion:4440\n"), "{text}");
        assert!(text.contains("renderDistance:16\n"), "玩家设过的不能动");
        assert!(text.contains("lang:zh_cn\n"), "非预设项原样保留");
        assert!(text.contains("simulationDistance:2\n"), "缺的键要补上");
        assert_eq!(
            text.lines().filter(|l| l.starts_with("renderDistance:")).count(),
            1
        );
        assert!(!changed.iter().any(|l| l.starts_with("renderDistance:")));
    }

    /// 覆盖模式只动预设里的键，重复行收敛成一份，别的键连值带序都不变。
    #[test]
    fn lowload_preset_override_replaces_only_preset_keys() {
        let (text, changed) = merge_lowload_options(
            Some("dataVersion:4440\nrenderDistance:12\nlang:zh_cn\nrenderDistance:8\n"),
            true,
        );
        assert!(text.contains("renderDistance:2\n"));
        assert_eq!(
            text.lines().filter(|l| l.starts_with("renderDistance:")).count(),
            1,
            "{text}"
        );
        assert!(text.contains("lang:zh_cn\n"));
        assert!(changed.iter().any(|l| l == "renderDistance:2"));
    }

    /// 落盘那套状态机：没标记 = 覆盖一次并留下标记；有了标记 = 只补空缺，玩家改回去的值不再被抹平。
    #[test]
    fn lowload_applies_once_then_leaves_the_file_alone() {
        let dir = temp("lowload");
        let game = dir.to_string_lossy().to_string();
        let first = apply_lowload_options(&game).expect("全新目录要写整份预设");
        assert_eq!(first.len(), LOWLOAD_OPTIONS.len());
        let text = fs::read_to_string(dir.join("options.txt")).expect("文件落在磁盘上");
        assert!(text.contains("inactivityFpsLimit:minimized\n"));
        assert!(dir.join("aurora-lowload.stamp").exists(), "标记要落下");

        // 玩家在游戏里把视野调回 12 并另存了一份（只剩两行，其余键由预设补齐）。
        fs::write(dir.join("options.txt"), "dataVersion:4440\nrenderDistance:12\n")
            .expect("改写玩家版本");
        let second = apply_lowload_options(&game).expect("第二轮");
        assert!(
            !second.iter().any(|l| l.starts_with("renderDistance:")),
            "覆盖只能发生一次"
        );
        let again = fs::read_to_string(dir.join("options.txt")).expect("文件还在");
        assert!(again.contains("renderDistance:12\n"), "玩家的值留着");
        assert!(again.contains("particles:2\n"), "缺的键补上");
    }

    #[test]
    fn lowload_backup_and_restore_round_trip() {
        let dir = temp("lowload-rt");
        let game = dir.join("g");
        fs::create_dir_all(&game).expect("建游戏目录");
        let original = "dataVersion:4440\nrenderDistance:12\ncloudStatus:true\n";
        fs::write(game.join("options.txt"), original).expect("写玩家原件");
        // 第一次上 force：预设盖过去，同时留一份只写一次的原件备份。
        let changed = lowload_apply(&game.to_string_lossy(), "force").expect("force 一轮");
        assert!(changed.iter().any(|l| l == "renderDistance:2"), "该报告盖掉的行");
        let now = fs::read_to_string(game.join("options.txt")).expect("文件还在");
        assert!(now.contains("renderDistance:2\n"), "预设生效");
        assert_eq!(
            fs::read_to_string(game.join("options.txt.aurora-bak")).expect("备份在"),
            original,
            "备份必须是玩家原件，不是上一轮的产物"
        );
        // 再 force 一次，备份不许被覆盖——否则「放回原样」放回去的是改过的。
        fs::write(game.join("options.txt"), "dataVersion:4440\nrenderDistance:8\n")
            .expect("改写");
        let _ = lowload_apply(&game.to_string_lossy(), "force").expect("第二轮 force");
        assert_eq!(
            fs::read_to_string(game.join("options.txt.aurora-bak")).expect("备份还在"),
            original,
            "第二次动文件时不能再覆盖备份"
        );
        // restore 放回原件并清掉 stamp，这样下一轮正常启动又会按「只补缺」重来一次。
        let back = lowload_apply(&game.to_string_lossy(), "restore").expect("restore");
        assert_eq!(back, vec!["restore:玩家原件已放回".to_string()]);
        assert_eq!(
            fs::read_to_string(game.join("options.txt")).expect("文件还在"),
            original,
            "帧率对照的「关」那一侧要靠这条回到桌面默认值"
        );
        assert!(!game.join("aurora-lowload.stamp").exists(), "stamp 要一起清掉");
        // 没有备份时 restore 必须说实话，不能假装放回了。
        fs::remove_file(game.join("options.txt.aurora-bak")).expect("删备份");
        let err = lowload_apply(&game.to_string_lossy(), "restore").expect_err("无备份应报错");
        assert!(err.contains("options.txt.aurora-bak"), "报错要说清楚缺什么：{err}");
    }

    #[test]
    fn jit_default_covers_an_empty_property() {
        // 新装机没有属性，这一条决定它是 3 fps 还是 60 fps：内置默认必须是「什么都不注入」，
        // 也就是 HotSpot 默认的分层编译。`-Xint` 只在根因（posix_spawn 打回 SIG_DFL）没修掉的
        // 年代才是能玩的那一档，现在它退成对照轮专用的哨兵。
        assert_eq!(ANDROID_JIT_DEFAULT, "", "内置默认档要落在分层编译上，不是 -Xint");
        assert_eq!(
            jit_options(""),
            (ANDROID_JIT_DEFAULT, "内置默认"),
            "属性为空时必须落到内置默认档"
        );
        // 反过来也要能真的清空，以及能把解释执行拿回来做对照。
        assert_eq!(jit_options("none"), ("", "属性=none"));
        assert_eq!(jit_options("-Xint"), ("-Xint", "属性"));
        assert_eq!(
            jit_options("-XX:TieredStopAtLevel=1 -XX:-UseCompressedOops"),
            ("-XX:TieredStopAtLevel=1 -XX:-UseCompressedOops", "属性")
        );
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn module_flags_become_the_properties_modulebootstrap_reads() {
        // 这几条是 Forge/NeoForge 版本 JSON 里最常见的写法。不翻就等于没下发：
        // `-XX:+IgnoreUnrecognizedVMOptions` 会把它们静默吞掉（见函数注释）。
        // `android_jvm_args` 一般已经把「开关 + 值」两条折成 `--flag=值`（launch.rs:1959），
        // 这里仍两种都认，漏一条就是静默丢参数，不会再退回「查不出来为何没生效」那种局面。
        let (kept, out) = module_property_opts(&argv(&[
            "--add-modules=jdk.zipfs",
            "--add-exports=java.base/jdk.internal.misc=ALL-UNNAMED",
            "--enable-native-access=ALL-UNNAMED",
            "--add-opens",
            "java.base/java.lang=ALL-UNNAMED",
            "-Dfrobnicate=1",
            "--module-path=/tmp/mp",
        ]));
        assert_eq!(
            out,
            argv(&[
                "-Djdk.module.addmods.0=jdk.zipfs",
                "-Djdk.module.addexports.0=java.base/jdk.internal.misc=ALL-UNNAMED",
                "-Djdk.module.enable.native.access.0=ALL-UNNAMED",
                "-Djdk.module.addopens.0=java.base/java.lang=ALL-UNNAMED",
            ]),
            "翻出来的必须是 libjli 自己会写的那几个前缀"
        );
        assert_eq!(
            kept,
            argv(&["-Dfrobnicate=1", "--module-path=/tmp/mp"]),
            "非模块选项原样留着，不走我们这条的 `--module-path` 也只是报警不吃掉"
        );
    }

    #[test]
    fn repeated_module_flags_get_increasing_indexes() {
        // `ModuleBootstrap` 是按 `.0/.1/…` 读到空为止的，索引重复 = 后面那条覆盖前面那条。
        let (kept, out) = module_property_opts(&argv(&[
            "--add-modules=jdk.zipfs",
            "--add-modules=jdk.nio.zipfs",
            "--add-exports=a/b=t",
            "--add-exports=c/d=t",
            "--limit-modules=java.base",
        ]));
        assert_eq!(
            out,
            argv(&[
                "-Djdk.module.addmods.0=jdk.zipfs",
                "-Djdk.module.addmods.1=jdk.nio.zipfs",
                "-Djdk.module.addexports.0=a/b=t",
                "-Djdk.module.addexports.1=c/d=t",
                "-Djdk.module.limitmods=java.base",
            ]),
            "每条通道自己计数，不带索引的那条只有一份"
        );
        assert!(kept.is_empty(), "翻干净了就不该再往 JVM 塞原始写法：{kept:?}");
        // 开关后面紧跟别的开关时不能把下一条当成值吞掉（版本 JSON 里 `--add-opens` 落单过）。
        let (kept, out) = module_property_opts(&argv(&["--add-opens", "-Xcheck:jni"]));
        assert!(out.is_empty(), "没有值就不该凭空造一条属性：{out:?}");
        assert_eq!(kept, argv(&["--add-opens", "-Xcheck:jni"]));
    }
}
