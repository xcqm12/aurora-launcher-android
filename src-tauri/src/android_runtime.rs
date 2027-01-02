//! 安卓自带运行层：把重打包的 Android JRE 下到应用私有目录，然后在**本进程内** dlopen
//! `libjvm.so` 起 JVM——不 exec，也不靠 `LD_LIBRARY_PATH`。
//!
//! 为什么走进程内：Android 9 起应用私有目录被 SELinux/W^X 拦住，`exec` 自家目录里的
//! `bin/java` 大概率失败（`device.rs` 的 exec 探针就是在量这件事）。而 `dlopen` +
//! `JNI_CreateJavaVM` 只要求 linker 允许从数据目录加载共享库，跟能不能 exec 是两条独立判定。
//!
//! 依赖能自己找到兄弟目录，是因为包内每个 `.so` 的 `DT_RUNPATH` 在打包时就被原地改写成
//! `$ORIGIN` 相对路径（`C:\aurora-android\jre-pack.py`）；否则就得在运行期往
//! `/proc/self/environ` 里覆写 `LD_LIBRARY_PATH`，那是 linker 启动时已经缓存过的值，
//! 运行期 `setenv` 对它无效。
//!
//! 包来源：Termux 的 openjdk-21 + 依赖 deb 重打包（源码是 TUNA 仓库），产物放在我们的
//! 分发站上；分发站取不到时退到 GitHub Release 同名资产。真正的兜底是重新跑一次打包脚本，
//! 不是在手机上解 deb——那需要 xz 解码器，为一条备用路径引入跨 ABI 的 C 构建不值得。

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tauri::Manager;

/// 索引的三个来源，按可用性排序：分发站优先，其次 GitHub 仓库里的同一份副本，最后 Gitee
/// （国内直连 raw.githubusercontent 经常不通，Gitee 原文件可达）。索引里的 `base` 只用来说明
/// 来源，实际候选 URL 由 `zip_urls` 拼，避免索引被改坏时连兜底一起失效。
///
/// 仓库副本指的是拆仓后的安卓独立仓 `aurora-launcher-android`，分支 `main`：2027-01-01 之前
/// 那是桌面仓里的一条同名分支，拆仓时分支删了、名字挪去做了仓库名，所以这两条兜底从拆仓那天起
/// 就必 404（分发站是第一条，所以装机一直没受影响，受影响的只是「分发站挂了」那种场景）。
const INDEX_SOURCES: &[&str] = &[
    "https://aurora.qlm.org.cn/download/runtimes/android/aurora-android-jre-index.json",
    concat!(
        "https://raw.githubusercontent.com/xcqm12/aurora-launcher-android/main/",
        "server/distribution-site/download/runtimes/android/aurora-android-jre-index.json"
    ),
    concat!(
        "https://gitee.com/xcqmtd/aurora-launcher-android/raw/main/",
        "server/distribution-site/download/runtimes/android/aurora-android-jre-index.json"
    ),
];

/// 堆的两端夹住：低于 256 MiB 连原版都起不来，高于 1536 MiB 只是从 native 那边抢内存。
const HEAP_MIN_MIB: u64 = 256;
const HEAP_MAX_MIB: u64 = 1536;
/// native 侧的下限：GL4ES/ANGLE 的上下文、纹理、区块网格上传缓冲都记在这本账上，
/// 堆开太大换不来帧率，只会让 OOM killer 先杀进程（报出来还像"堆不够"）。
const NATIVE_MIN_MIB: u64 = 512;

/// 一个进程内的内存分配结果。64 位上三块加起来等于机身可见内存；32 位上地址空间先
/// 见底，所以会留一段谁都拿不到的余量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MemPlan {
    heap_mib: u64,
    native_mib: u64,
    reserve_mib: u64,
}

#[derive(Deserialize)]
struct IndexFile {
    #[serde(default)]
    base: String,
    #[serde(default)]
    entries: Vec<IndexEntry>,
}

#[derive(Deserialize, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    abi: String,
    java: u32,
    #[serde(default)]
    java_version: String,
    zip: String,
    bytes: u64,
    #[allow(dead_code)]
    sha256: String,
    sha512: String,
    files: u32,
}

/// 安装状态，也是前端那一行文案的数据源。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub android: bool,
    pub abi: String,
    /// 该机型有没有对应的运行层包（目前 aarch64 / arm）。
    pub supported: bool,
    pub installed: bool,
    pub dir: String,
    pub java_version: String,
    /// 盘上现存的自带运行层大版本，升序。不止一个时按版本要求各取各的。
    pub javas: Vec<u32>,
    pub bytes: u64,
    pub files: u32,
    pub message: String,
}

/// 进程内起 JVM 的结果。字段按"哪一步先失败"排列，方便真机一眼看出卡在哪。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootReport {
    pub ok: bool,
    pub abi: String,
    pub java_home: String,
    /// dlopen libjvm.so 的结论（失败时带 dlerror 原文）。
    pub dlopen_detail: String,
    /// JNI_CreateJavaVM 的返回码说明。
    pub create_detail: String,
    pub java_version: String,
    pub java_home_prop: String,
    pub os_arch: String,
    pub max_memory_mib: u64,
    /// 分配给 JVM 堆的预算（`-Xmx` 按它下发）。与 `max_memory_mib` 不一致时说明
    /// ROM/内核另外压了上限，那才是真机上的有效值。
    pub heap_budget_mib: u64,
    /// 同一进程里留给 native 的预算：GL4ES/ANGLE 上下文、纹理、区块网格缓冲。
    pub native_budget_mib: u64,
    /// 系统与 App 自身（WebView、ART、运行层 .so）预留。
    pub reserve_budget_mib: u64,
    pub processors: u32,
    /// 跑一段最小 Java 代码（ArrayList 增查）的结论。
    pub smoke_detail: String,
    pub message: String,
}

/// 与 `device.rs` / `compat.rs` 同一套说法，但这里要的是 Termux 的包架构名。
pub(crate) fn abi_key() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("aarch64"),
        "arm" => Some("arm"),
        _ => None,
    }
}

/// 运行层根目录。用 data 目录而不是 cache：56 MiB 的 JRE 放进 cache 会被系统按空间回收，
/// 起一次游戏少一次运行层是最难排查的那种故障。
pub(crate) fn runtime_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("android-runtime"))
}

fn marker_path(root: &Path) -> PathBuf {
    root.join("aurora-installed.json")
}

fn install_dir(root: &Path, entry: &IndexEntry) -> PathBuf {
    root.join(format!("jre{}-{}", entry.java, entry.abi))
}

/// 按版本要求挑一条索引记录。
///
/// 为什么不再无脑取最大：索引里从现在起同时有 Java 21 和 25（MC 26.4.1 要 25，老版本要 21），
/// 取最大等于把每台机器都推到最新那条——而一个进程只能有一个 JVM，装错版本不是「重下一个」
/// 能补救的，得先杀掉启动器。`required == 0` 才是原来的「有最新的就下最新的」。
fn pick_entry_for(index: &IndexFile, abi: &str, required: u32) -> Option<IndexEntry> {
    let same_abi: Vec<&IndexEntry> = index
        .entries
        .iter()
        .filter(|entry| entry.abi == abi)
        .collect();
    if required > 0 {
        if let Some(ok) = same_abi
            .iter()
            .filter(|entry| entry.java >= required)
            .min_by_key(|entry| entry.java)
        {
            // 够用的里面取最小的：新 JDK 对老游戏没有增益，只会多占一份 data 分区。
            return Some((*ok).clone());
        }
    }
    same_abi
        .into_iter()
        .max_by_key(|entry| entry.java)
        .cloned()
}

async fn fetch_index(app: &tauri::AppHandle) -> Result<IndexFile, String> {
    let client = crate::http_client(app)?;
    let mut last = String::from("没有任何候选地址");
    for url in INDEX_SOURCES {
        match client.get(*url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<IndexFile>().await {
                Ok(index) => return Ok(index),
                Err(error) => last = format!("索引解析失败：{error}"),
            },
            Ok(resp) => last = format!("索引返回 {}", resp.status()),
            Err(error) => last = format!("索引请求失败：{error}"),
        }
    }
    Err(last)
}

fn zip_urls(entry: &IndexEntry, base: &str, version: &str) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(pos) = base.rfind('/') {
        urls.push(format!("{}{}", &base[..=pos], entry.zip));
    }
    urls.push(format!(
        "https://aurora.qlm.org.cn/download/runtimes/android/{}",
        entry.zip
    ));
    // zip 本体不进仓（最大的 64 MB，仓里只有索引 JSON），所以以前那两条 raw 仓库副本
    // 从一开始就取不到东西，这里不再摆着——多一条必 404 的候选只会把慢源的超时
    // 拖成「所有下载源都失败」。真正兜底的是 release 资产。
    //
    // 安卓线单独发 tag（`android-*`），挂在拆仓后的安卓独立仓；不蹭桌面的 `v*`：后者一推就触发
    // 桌面 CI，会把同一批 Release 里的桌面包重新构建一遍。`v*` 仍留在后面兜底，
    // 0.7.5.4 及以前的 Java 21 运行层包确实挂在桌面仓的 v tag 上（本机 gh api 实查）。
    urls.push(format!(
        "https://github.com/xcqm12/aurora-launcher-android/releases/download/android-{version}/{}",
        entry.zip
    ));
    urls.push(format!(
        "https://github.com/xcqm12/aurora-launcher/releases/download/v{version}/{}",
        entry.zip
    ));
    urls.dedup();
    urls
}

/// 解 zip。手写循环而不用 `ZipArchive::extract`，是因为这里要自己决定拒绝哪些条目：
/// 运行层包来自我们自己的流水线，但下载链路（镜像/CDN）不该被当成可信来源。
fn unpack(zip_path: &Path, dest: &Path) -> Result<u32, String> {
    let file = fs::File::open(zip_path).map_err(|error| error.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    fs::create_dir_all(dest).map_err(|error| error.to_string())?;
    let mut count = 0u32;
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).map_err(|error| error.to_string())?;
        let name = member.name().to_string();
        if name.is_empty() || name.starts_with('/') || name.contains("..\\") {
            return Err(format!("包里有条目路径不安全：{name}"));
        }
        let mut out = dest.to_path_buf();
        for part in name.split('/') {
            match part {
                "" | "." => continue,
                ".." => return Err(format!("包里有条目想跑出解包目录：{name}")),
                other => out.push(other),
            }
        }
        if member.is_dir() {
            fs::create_dir_all(&out).map_err(|error| error.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        // 先写 .tmp 再改名：解到一半被杀进程时不会留下一个"看起来装好了"的半截库。
        let tmp = out.with_file_name(format!("{}.tmp", file_name_of(&out)));
        {
            let mut sink = fs::File::create(&tmp).map_err(|error| error.to_string())?;
            io::copy(&mut member, &mut sink).map_err(|error| error.to_string())?;
        }
        fs::rename(&tmp, &out).map_err(|error| error.to_string())?;
        count += 1;
    }
    Ok(count)
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "aurora".to_string())
}

/// `libjvm.so` 相对 `java_home` 的候选位置，按优先级排好，第一个存在的就是要 dlopen 的那个。
///
/// 两代包两种布局：Termux 重打包的 17 / 21 / 25 是 `lib/server/`；Java 8 那批上游安卓移植
/// 产物保留 vendor 的 `lib/<OS_ARCH>/{server,client}/`（32 位只有 client VM）。Java 8 刻意
/// 不拍平成 Termux 的形状：JDK 8 的 HotSpot 用 `os::get_library_location()` 从 libjvm.so
/// 自己所在的路径反推 `java.home`，再按 `<java.home>/lib/<OS_ARCH>/` 去找 `libjava.so`、
/// `libverify.so` 这些启动期原生库——目录挪平确实少改一处 App 代码，但换来的是只在真机上
/// 暴露的「JVM 起来了、启动期原生库少一半」。
const JVM_LIB_CANDIDATES: &[&str] = &[
    "lib/server/libjvm.so",
    "lib/aarch64/server/libjvm.so",
    "lib/aarch64/client/libjvm.so",
    "lib/aarch32/client/libjvm.so",
    "lib/aarch32/server/libjvm.so",
];

/// 原生库所在的目录候选（`libjava.so` / `libz.so` 都在这些里面）。
const NATIVE_DIRS: &[&str] = &["lib", "lib/aarch64", "lib/aarch32"];

/// 上面每层还要多看的子目录：JDK 8 把 `libjli.so` 放在 `lib/<OS_ARCH>/jli/`、`libjvm.so`
/// 放在 `lib/<OS_ARCH>/{server,client}/`，而 Termux 那代是 `lib/` 与 `lib/server/`。
const NATIVE_SUBDIRS: &[&str] = &["", "jli", "server", "client"];

/// JDK 8 的 boot class path 只有 `rt.jar`（没有 jimage），少了它 JVM 能起来但一个类都加载不了。
const BOOT_JARS: &[&str] = &["lib/rt.jar"];

/// 按候选顺序找第一个真实存在的文件；全都没有时返回 `None`，由调用方把查过的位置报出去。
fn find_first(java_home: &Path, candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(|rel| java_home.join(rel))
        .find(|path| path.is_file())
}

fn jvm_lib(java_home: &Path) -> Option<PathBuf> {
    find_first(java_home, JVM_LIB_CANDIDATES)
}

/// 在某档 JDK 里找一个原生库，返回它真正所在的目录（用来拼 `LD_LIBRARY_PATH`）。
fn native_dir(java_home: &Path, file_name: &str) -> Option<PathBuf> {
    NATIVE_DIRS
        .iter()
        .flat_map(|dir| NATIVE_SUBDIRS.iter().map(move |sub| (dir, sub)))
        .map(|(dir, sub)| java_home.join(dir).join(sub))
        .filter(|dir| dir.join(file_name).is_file())
        .next()
}

/// 报错时把「原生库到底查过哪些地方」摊成一行人读得懂的清单。
fn native_probe_note(file_name: &str) -> String {
    let mut out = Vec::new();
    for dir in NATIVE_DIRS {
        for sub in NATIVE_SUBDIRS {
            out.push(if sub.is_empty() {
                format!("{dir}/{file_name}")
            } else {
                format!("{dir}/{sub}/{file_name}")
            });
        }
    }
    out.join(", ")
}

/// 把候选列表写成给人看的一行，报错时要能自证「查过哪些地方」。
fn joined(candidates: &[&str]) -> String {
    candidates.join(", ")
}

/// 装完必须核对关键文件：链接期少一个 `.so` 是自检里最难读的那种失败，
/// 不如在安装阶段就报"包不完整"。
fn verify_layout(dir: &Path) -> Result<(), String> {
    let java_home = dir.join("java");
    if !java_home.join("release").is_file() {
        return Err("解包后缺少 java/release".to_string());
    }
    if jvm_lib(&java_home).is_none() {
        return Err(format!(
            "解包后找不到 libjvm.so（查过：{}）",
            joined(JVM_LIB_CANDIDATES)
        ));
    }
    for name in ["libjava.so", "libjli.so"] {
        if native_dir(&java_home, name).is_none() {
            return Err(format!(
                "解包后缺少 {name}（查过：{}）",
                native_probe_note(name)
            ));
        }
    }
    // Termux 那代的依赖库单独收在 `libs/`（libc++ / libandroid-spawn / libz），Java 8 那代
    // 只依赖 bionic 自带的 libc/libm/libdl，所以这一项按「包里有 `libs/` 才要求」判。
    let libs = dir.join("libs");
    if libs.is_dir() {
        for rel in ["libz.so.1", "libandroid-spawn.so", "libc++_shared.so"] {
            if !libs.join(rel).is_file() {
                return Err(format!("解包后缺少 libs/{rel}"));
            }
        }
    }
    // JDK 8 那代的 boot class path 只有 rt.jar（没有 jimage），而它的标志正是「libjvm 不在
    // `lib/server/` 而在 `lib/<OS_ARCH>/`」——同一批包必然同时满足两条，所以按这个分支要求。
    if !java_home.join("lib/server/libjvm.so").is_file()
        && !java_home.join(BOOT_JARS[0]).is_file()
    {
        return Err(format!(
            "解包后缺少 {}（Java 8 的 boot class path 全靠它）",
            BOOT_JARS[0]
        ));
    }
    // 架构放错包时 dlopen 只会说 "invalid ELF header"，看起来像文件损坏，
    // 重装三次也修不好——这里读 release 里的 OS_ARCH 直接点名。
    if let Some(os_arch) = release_os_arch(&java_home.join("release")) {
        if let Some(local) = abi_key() {
            if !os_arch_matches(&os_arch, local) {
                return Err(format!(
                    "运行层包架构不符：包里是 OS_ARCH={os_arch}，本机需要 {local}"
                ));
            }
        }
    }
    Ok(())
}

/// `release` 里的 `OS_ARCH` 与我们的 abi 键是不是同一档。
///
/// 只有 32 位这一档两边叫法不同：我们按安卓 ABI 叫 `arm`，JDK 8 的 release 按 HotSpot 的
/// 口径写 `aarch32`（Termux 那代则直接写 `arm`）。不认这个别名，armv7 的 Java 8 包会被
/// 当场判成「架构不符」，而这台机器其实是对的。
fn os_arch_matches(os_arch: &str, abi: &str) -> bool {
    os_arch == abi || (abi == "arm" && os_arch == "aarch32")
}

/// JDK 的 `release` 文件是 `KEY="value"` 行，取其中一个键。
fn release_field(path: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let prefix = format!("{key}=");
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix(prefix.as_str()) else {
            continue;
        };
        let value = rest.trim().trim_matches('"').to_string();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// JDK 的 `release` 文件里只有 OS_ARCH 这条我们用来挡错架构的包。
fn release_os_arch(path: &Path) -> Option<String> {
    release_field(path, "OS_ARCH")
}

/// `"25.0.5"` → 25；老 JDK 写成 `1.8.0_332`，大版本在第二段。
pub(crate) fn java_major_of(version_text: &str) -> Option<u32> {
    let mut parts = version_text.trim().split('.');
    let first = parts.next()?.parse::<u32>().ok()?;
    if first == 1 {
        return parts.next()?.parse::<u32>().ok();
    }
    Some(first)
}

/// JDK `release` 文件里的 `JAVA_VERSION` 大版本。
fn release_java_major(path: &Path) -> Option<u32> {
    release_field(path, "JAVA_VERSION").and_then(|text| java_major_of(&text))
}

/// 磁盘上已经解好的自带运行层，按 Java 大版本升序。
///
/// 为什么不看 `aurora-installed.json`：那个 marker 只记「最后一次装的是哪个」，而版本要求是
/// 每条线各自的——26.4.1 要 Java 25、1.20.1 要 21，两个目录必须能并存，否则每次换版本都要
/// 重下 60 MiB。目录名只当线索，**版本以包内 `release` 为准**：那才是真正在跑的 JDK。
fn installed_runtimes(root: &Path, abi: &str) -> Vec<(u32, PathBuf)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for item in entries.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        if !name.starts_with("jre") || !name.ends_with(abi) {
            continue;
        }
        let java_home = item.path().join("java");
        let release = java_home.join("release");
        if jvm_lib(&java_home).is_none() {
            continue;
        }
        let dir_major = name[3..name.len() - abi.len()].trim_matches('-').parse::<u32>();
        let major = match release_java_major(&release) {
            Some(major) => Some(major),
            // release 读不出来时退回目录名，别因为一个字段就把能用的一份丢掉。
            None => dir_major.ok(),
        };
        if let Some(major) = major {
            out.push((major, java_home));
        }
    }
    out.sort_by_key(|(major, _)| *major);
    out.dedup_by_key(|(major, _)| *major);
    out
}

/// 已装好的自带运行层的 java 目录。没装时把原因带回去，启动机器就能说清「先装运行层」
/// 而不是抛一个看不懂的 JNI 错误。
///
/// `required == 0` 表示没有版本要求（自检、展示）。真启动一定传版本 JSON 里的大版本。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn installed_java_home(
    app: &tauri::AppHandle,
    required: u32,
) -> Result<PathBuf, String> {
    let root = runtime_root(app)?;
    let abi = abi_key().unwrap_or("");
    let list = installed_runtimes(&root, abi);
    let picked = if required > 0 {
        list.iter().find(|(major, _)| *major >= required)
    } else {
        None
    }
    .or_else(|| list.last());
    let Some((_major, java_home)) = picked else {
        // 按钮在实例管理页的手机兼容档里，不在实例卡片上——写错位置等于把人支走。
        return Err(
            "还没装自带运行层，先到该实例的「实例管理 → 手机兼容」点「安装运行层」".to_string(),
        );
    };
    // 不够用时也返回最大那份，不硬拦：拿 Java 21 试 26.4.1 报出来的
    // UnsupportedClassVersionError 是有效信息，比在这一步就退出更容易定位。
    Ok(java_home.clone())
}

fn read_marker(root: &Path) -> Option<IndexEntry> {
    let text = fs::read_to_string(marker_path(root)).ok()?;
    serde_json::from_str::<IndexEntry>(&text).ok()
}

pub(crate) async fn status(app: &tauri::AppHandle) -> Result<RuntimeStatus, String> {
    let android = cfg!(target_os = "android");
    let abi = abi_key().unwrap_or("unknown").to_string();
    let root = runtime_root(app)?;
    let marker = read_marker(&root);
    let installed = marker
        .as_ref()
        .map(|entry| install_dir(&root, entry).join("java").is_dir())
        .unwrap_or(false);
    // 盘上到底有几份运行层，和 marker 记的「最后一次装的」不是一回事：版本要求不同要用不同份。
    let javas: Vec<u32> = installed_runtimes(&root, &abi)
        .into_iter()
        .map(|(major, _)| major)
        .collect();
    let (java_version, dir, bytes, files) = match marker.as_ref() {
        Some(entry) if installed => (
            entry.java_version.clone(),
            install_dir(&root, entry).to_string_lossy().to_string(),
            entry.bytes,
            entry.files,
        ),
        _ => (String::new(), String::new(), 0, 0),
    };
    Ok(RuntimeStatus {
        android,
        supported: android && abi_key().is_some(),
        installed,
        abi,
        dir,
        java_version: java_version.clone(),
        javas: javas.clone(),
        bytes,
        files,
        message: if !android {
            "桌面端用系统 Java，这里只是显示状态。".to_string()
        } else if installed {
            format!(
                "已装 {} 个文件，Java {}{}",
                files,
                java_version,
                if javas.len() > 1 {
                    format!(
                        "（盘上一共有 Java {}）",
                        javas
                            .iter()
                            .map(|major| major.to_string())
                            .collect::<Vec<_>>()
                            .join("、")
                    )
                } else {
                    String::new()
                }
            )
        } else if abi_key().is_none() {
            "这个 ABI 暂时没有自带运行层包。".to_string()
        } else {
            "还没装自带运行层。".to_string()
        },
    })
}

/// 实例要哪一版 Java：只读版本 JSON 的 `javaVersion.majorVersion`，跟着 `inheritsFrom` 往上找。
///
/// 为什么不建启动上下文：这个按钮的作用就是「在启动之前把对的运行层装上」，而 `LaunchContext`
/// 会去做账号、资源、 natives 那一整套准备工作，装个 JRE 不该依赖它们。读不出来就返回 0，
/// 含义是「没有版本要求」，退回索引里最新那档——和这个按钮改版之前的行为一致。
pub(crate) fn required_java_for_instance(app: &tauri::AppHandle, instance_id: &str) -> u32 {
    let Ok(instances) = crate::read_instances(app) else {
        return 0;
    };
    let Some(instance) = instances.into_iter().find(|item| item.id == instance_id) else {
        return 0;
    };
    let settings = crate::read_settings(app);
    let game_dir = std::path::PathBuf::from(&instance.directory).join("game");
    let shared_root = if settings.shared_game_dir.trim().is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(settings.shared_game_dir.trim()))
    };
    let start = instance
        .launch_version_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&instance.minecraft_version)
        .to_string();
    required_java_from_versions(&game_dir, shared_root.as_deref(), &start)
}

/// 沿 `inheritsFrom` 往上找第一个写了 `javaVersion.majorVersion` 的版本 JSON。
///
/// 加载器版本 JSON（Forge/OptiFine 那类）常常不重复写 `javaVersion`，只靠继承原版那条，
/// 所以这里必须走链条；`launch_version_id` 为空时传进来的就是原版 id，一步命中。
fn required_java_from_versions(
    game_dir: &Path,
    shared_root: Option<&Path>,
    start_id: &str,
) -> u32 {
    let mut id = start_id.to_string();
    for _ in 0..8 {
        let candidates = [
            game_dir.join("versions").join(&id).join(format!("{id}.json")),
            shared_root
                .as_ref()
                .map(|root| root.join("versions").join(&id).join(format!("{id}.json")))
                .unwrap_or_default(),
        ];
        let Some(text) = candidates
            .iter()
            .find(|path| path.is_file())
            .and_then(|path| fs::read_to_string(path).ok())
        else {
            return 0;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return 0;
        };
        if let Some(major) = value
            .get("javaVersion")
            .and_then(|java| java.get("majorVersion"))
            .and_then(|major| major.as_u64())
        {
            return major as u32;
        }
        match value.get("inheritsFrom").and_then(|v| v.as_str()) {
            Some(parent) if !parent.is_empty() => id = parent.to_string(),
            _ => return 0,
        }
    }
    0
}

/// `required == 0` 时取索引里最新那档；给了实例 id 就按那个实例的版本要求挑，
/// 这样 1.12.2（Java 8）点「安装运行层」不会白下 60 MiB 的 25。
pub(crate) async fn install(
    app: &tauri::AppHandle,
    instance_id: Option<&str>,
) -> Result<RuntimeStatus, String> {
    if !cfg!(target_os = "android") {
        return Err("自带运行层只在安卓端安装。".to_string());
    }
    let abi = abi_key().ok_or("当前 CPU 架构没有自带的安卓运行层包")?;
    let index = fetch_index(app).await?;
    let required = instance_id
        .map(|id| required_java_for_instance(app, id))
        .unwrap_or(0);
    let entry = pick_entry_for(&index, abi, required)
        .ok_or_else(|| format!("索引里没有 {abi} 的运行层"))?;
    let picked_note = if required > 0 && entry.java > required {
        format!("索引里没有 Java {required}，退回 Java {}", entry.java)
    } else {
        String::new()
    };
    let root = runtime_root(app)?;
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let dir = install_dir(&root, &entry);
    if read_marker(&root)
        .as_ref()
        .is_some_and(|old| old.sha512 == entry.sha512)
        && dir.join("java").is_dir()
    {
        return status(app).await;
    }
    let zip_path = root.join(&entry.zip);
    let urls = zip_urls(&entry, &index.base, &app.package_info().version.to_string());
    let hash = crate::ResourceHash::Sha512(entry.sha512.clone());
    let mut sink = |downloaded: u64, total: u64| {
        crate::emit_resource_progress(app, &entry.zip, downloaded, total);
    };
    crate::download_resource_with(
        &crate::http_client_long(app, 900)?,
        &urls,
        &zip_path,
        entry.bytes,
        &hash,
        &entry.zip,
        &mut sink,
    )
    .await
    .map_err(|error| format!("下载运行层失败：{error}"))?;

    // 只重建**这一档**的目录：不同 Java 主版本要能并存（26.4.1 要 25、1.12.2 要 8），
    // 但同一档重复点安装时必须先删干净，否则上一半解包失败留下的残 file 会混进新布局。
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    let written = unpack(&zip_path, &dir)?;
    verify_layout(&dir).map_err(|error| format!("{error}（包可能损坏）"))?;
    fs::write(
        marker_path(&root),
        serde_json::to_vec(&entry).map_err(|e| e.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let _ = fs::remove_file(&zip_path);
    let mut out = status(app).await?;
    let fallback = if picked_note.is_empty() {
        String::new()
    } else {
        format!("（{picked_note}）")
    };
    out.message = format!(
        "已安装：解出 {written} 个文件，Java {}{fallback}。本进程已经起过 JVM 的话，要把启动器从最近任务里\
         划掉重开才会换成这一份——一个进程只能有一个 JVM。",
        entry.java_version
    );
    Ok(out)
}

/// `JavaVMInitArgs` / `JavaVMOption` 的 C 布局（JNI 规范里从 JDK 1.2 起没变过）。
#[cfg(target_os = "android")]
#[repr(C)]
struct JavaVMOption {
    option_string: *mut std::os::raw::c_char,
    extra_info: *mut std::os::raw::c_void,
}

#[cfg(target_os = "android")]
#[repr(C)]
struct JavaVMInitArgs {
    version: std::os::raw::c_int,
    n_options: std::os::raw::c_int,
    options: *mut JavaVMOption,
    ignore_unrecognized: u8,
}

/// 一个进程只能有一个 JVM：起过之后 `JNI_CreateJavaVM` 会返回 JNI_EEXIST，
/// 所以自检和真启动必须共用同一个实例，缓存起来复用。
#[cfg(target_os = "android")]
static JVM: std::sync::OnceLock<JniHandle> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
struct JniHandle(jni::JavaVM);
#[cfg(target_os = "android")]
unsafe impl Send for JniHandle {}
#[cfg(target_os = "android")]
unsafe impl Sync for JniHandle {}

#[cfg(target_os = "android")]
mod ffi {
    use std::os::raw::{c_char, c_int, c_void};

    // bionic 的 RTLD_* 数值见 `device::dlopen_now_global`：LP32 和 LP64 不是一套。
    pub const JNI_VERSION_1_6: c_int = 0x0001_0006;

    extern "C" {
        pub fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlerror() -> *mut c_char;
        pub fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    }
}

#[cfg(target_os = "android")]
fn dlerror_text() -> String {
    use std::ffi::CStr;
    unsafe {
        let ptr = ffi::dlerror();
        if ptr.is_null() {
            "未知错误".to_string()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().to_string()
        }
    }
}

/// 按绝对路径 dlopen；找不到时把 dlerror 原文带回去，真机上一句话就能定位是
/// 权限、格式还是缺依赖。
#[cfg(target_os = "android")]
pub(crate) fn open_lib(path: &Path) -> Result<*mut std::os::raw::c_void, String> {
    use std::ffi::CString;
    let c_path =
        CString::new(path.to_string_lossy().as_ref()).map_err(|_| "路径里有 NUL".to_string())?;
    let handle = unsafe { ffi::dlopen(c_path.as_ptr(), crate::device::dlopen_now_global()) };
    if handle.is_null() {
        Err(dlerror_text())
    } else {
        Ok(handle)
    }
}

/// 那颗库里有没有这一号导出。用来分开**同名不同家**的那两颗（LWJGL 3 的 core 与 LWJGL 2 的
/// 窗口层都叫 `liblwjgl.so`），只看 `dlopen` 成不成功分不出来。
#[cfg(target_os = "android")]
pub(crate) fn lib_has_symbol(handle: *mut std::os::raw::c_void, name: &str) -> bool {
    use std::ffi::CString;
    let Ok(c_name) = CString::new(name) else {
        return false;
    };
    !unsafe { ffi::dlsym(handle, c_name.as_ptr()) }.is_null()
}

#[cfg(target_os = "android")]
unsafe fn lookup_create(handle: *mut std::os::raw::c_void) -> Result<*mut std::os::raw::c_void, String> {
    use std::ffi::CString;
    let name = CString::new("JNI_CreateJavaVM").unwrap();
    let symbol = ffi::dlsym(handle, name.as_ptr());
    if symbol.is_null() {
        Err(dlerror_text())
    } else {
        Ok(symbol)
    }
}

#[cfg(target_os = "android")]
pub(crate) fn set_env(key: &str, value: &str) {
    use std::ffi::CString;
    if let (Ok(name), Ok(val)) = (CString::new(key), CString::new(value)) {
        unsafe { ffi::setenv(name.as_ptr(), val.as_ptr(), 1) };
    }
    std::env::set_var(key, value);
}

/// 把可见内存切成「堆 / native / 系统预留」三份。以前只按 total/3 给堆，等于默认
/// native 不要钱：手机上真正先崩的是 GL 侧，而自检报出来的却是 Java 堆上限，
/// 排查方向会被带偏。预留按 1/5 起步、下限 384 MiB，堆最多拿到 1536 MiB。
/// 32 位另算：那里的天花板是地址空间而不是物理内存。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn plan_memory(total: u64) -> MemPlan {
    plan_memory_at(total, std::mem::size_of::<usize>() == 4)
}

/// 32 位进程的地址空间由内核决定（ARMv7 默认 ~3 GiB），4 GB 物理内存也借不来。
/// 堆 + native 压在 1792 MiB 以内，堆本身封顶 768 MiB：真机（4 GB armv7）按物理内存
/// 算会得到 堆 1020 / native 2040，这套数字装不进地址空间，只是把 OOM 推迟到游戏里。
const LP32_HEAP_MAX_MIB: u64 = 768;
const LP32_BUDGET_MAX_MIB: u64 = 1792;

fn plan_memory_at(total: u64, lp32: bool) -> MemPlan {
    if total == 0 {
        // 读不到 /proc/meminfo（桌面端自检、极少见的内核限制）时按最小堆走。
        return MemPlan {
            heap_mib: HEAP_MIN_MIB,
            native_mib: 0,
            reserve_mib: 0,
        };
    }
    let reserve_mib = (total / 5).max(384);
    let pool = total - reserve_mib;
    // 小内存机上 512 MiB 的 native 下限都要让位，否则堆会被压成 0。
    let native_floor = NATIVE_MIN_MIB.min(pool / 2);
    let heap_ceiling = if lp32 {
        LP32_HEAP_MAX_MIB.min(LP32_BUDGET_MAX_MIB - NATIVE_MIN_MIB)
    } else {
        HEAP_MAX_MIB
    };
    let heap_cap = (pool - native_floor).min(heap_ceiling);
    let heap_mib = (pool / 3).clamp(HEAP_MIN_MIB.min(heap_cap), heap_cap);
    let native_mib = if lp32 {
        (pool - heap_mib).min(LP32_BUDGET_MAX_MIB - heap_mib)
    } else {
        pool - heap_mib
    };
    MemPlan {
        heap_mib,
        native_mib,
        reserve_mib,
    }
}

fn heap_mib() -> u64 {
    plan_memory(crate::device::ram_total_mib()).heap_mib
}

/// 起（或复用）进程内 JVM。`java_home` 必须是解包目录下的 `java`，libjvm 会从自己的
/// 加载路径反推它，所以这个值只用于显式覆盖 `-Djava.home`。
#[cfg(target_os = "android")]
pub(crate) fn ensure_jvm(
    java_home: &Path,
    extra_opts: &[String],
) -> Result<&'static jni::JavaVM, String> {
    // 只缓存成功。OnceLock 里存 Err 会把第一次失败（运行层没装、架构不符、
    // flags 写错）永久钉死，之后修好了也起不来，只能杀进程。
    if let Some(handle) = JVM.get() {
        return Ok(&handle.0);
    }
    static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // 同一进程只能有一个 JVM：并发调用时在锁内再确认一次，别把第二个 JavaVM
    // 建出来（那一步会 JNI_EEXIST，而析构它等于拆掉正在用的 JVM）。
    let _guard = BUILD_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(handle) = JVM.get() {
        return Ok(&handle.0);
    }
    let built = build_jvm(java_home, extra_opts).map_err(|error| {
        // 「重启 App」只对已经起过 JVM 有意义；dlopen 阶段失败时进程还是干净的。
        if error.contains("JNI_CreateJavaVM") || error.contains("JNI_EEXIST") {
            format!("{error}（同一个进程起不了第二个 JVM，重启 App 再试）")
        } else {
            error
        }
    })?;
    if let Err(extra) = JVM.set(built) {
        // 锁内已复查过，这里不该发生；真发生了只能泄漏这份，析构它会拆掉正在用的 JVM。
        std::mem::forget(extra);
        return Err("另一个线程已经建好 JVM，本次多出来的实例已丢弃".to_string());
    }
    Ok(&JVM.get().expect("just set").0)
}

#[cfg(target_os = "android")]
fn build_jvm(java_home: &Path, extra_opts: &[String]) -> Result<JniHandle, String> {
    // 按 FCL 的加载顺序先把 C++ 运行库、libandroid-spawn 和 libjli 以 GLOBAL 挂上，
    // 再开 libjvm：这样 libjvm 的 DT_NEEDED 会复用已加载的实例，而不是在同一个进程里
    // 再解析出一份 libc++（两份 libc++ 抢符号是安卓上最难查的那类 dlopen 故障）。
    // libjava.so 不预加载——它要的是 JVM 自己的符号，早开只会报 undefined symbol。
    let libs_dir = java_home
        .parent()
        .map(|p| p.join("libs"))
        .unwrap_or_else(|| java_home.join("libs"));
    // libjli 在两代布局里位置不同（Termux：`lib/`，Java 8：`lib/<OS_ARCH>/jli/`），
    // 找不到就跳过——它只是「让 libjvm 的 DT_NEEDED 复用同一份」的优化，不是必需项。
    let jli = native_dir(java_home, "libjli.so").map(|dir| dir.join("libjli.so"));
    let mut preload_note = String::new();
    for pre in [
        libs_dir.join("libc++_shared.so"),
        libs_dir.join("libandroid-spawn.so"),
        jli.unwrap_or_else(|| java_home.join("lib/libjli.so")),
    ] {
        if !pre.is_file() {
            continue;
        }
        if let Err(detail) = open_lib(&pre) {
            let name = pre
                .file_name()
                .map(|v| v.to_string_lossy().to_string())
                .unwrap_or_else(|| pre.to_string_lossy().to_string());
            preload_note.push_str(&format!("；预加载 {name} 失败：{detail}"));
        }
    }
    let libjvm = match jvm_lib(java_home) {
        Some(path) => path,
        None => {
            return Err(format!(
                "找不到 libjvm.so（查过：{}）",
                joined(JVM_LIB_CANDIDATES)
            ));
        }
    };
    let handle = match open_lib(&libjvm) {
        Ok(handle) => handle,
        Err(detail) => {
            return Err(format!("dlopen {} 失败：{detail}{preload_note}", libjvm.display()));
        }
    };
    let create = match unsafe { lookup_create(handle) } {
        Ok(create) => create,
        Err(detail) => return Err(format!("libjvm.so 里没有 JNI_CreateJavaVM：{detail}")),
    };
    set_env("JAVA_HOME", &java_home.to_string_lossy());
    // 搜索路径要同时盖住两代布局：`lib/`、libjvm 自己所在的目录、以及原生库那层
    // （Java 8 是 `lib/aarch64/`，Termux 是 `lib/`），再加我们自带的依赖库 `libs/`。
    let mut search = vec![
        java_home.join("lib").to_string_lossy().to_string(),
        libjvm
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
    ];
    if let Some(dir) = native_dir(java_home, "libjava.so") {
        let value = dir.to_string_lossy().to_string();
        if !search.contains(&value) {
            search.push(value);
        }
    }
    if let Some(parent) = java_home.parent() {
        search.push(parent.join("libs").to_string_lossy().to_string());
    }
    set_env("LD_LIBRARY_PATH", &search.join(":"));
    let home = java_home.to_string_lossy().to_string();
    let mut options: Vec<CStringHolder> = Vec::new();
    for opt in default_opts(&home, extra_opts) {
        options.push(CStringHolder::new(opt)?);
    }
    let mut vm_options: Vec<JavaVMOption> = options
        .iter()
        .map(|item| JavaVMOption {
            option_string: item.as_ptr(),
            extra_info: std::ptr::null_mut(),
        })
        .collect();
    let mut args = JavaVMInitArgs {
        version: ffi::JNI_VERSION_1_6,
        n_options: vm_options.len() as std::os::raw::c_int,
        options: vm_options.as_mut_ptr(),
        ignore_unrecognized: 1,
    };
    type CreateFn = unsafe extern "system" fn(
        *mut *mut std::os::raw::c_void,
        *mut *mut std::os::raw::c_void,
        *mut JavaVMInitArgs,
    ) -> std::os::raw::c_int;
    let create: CreateFn = unsafe { std::mem::transmute(create) };
    let mut vm_ptr: *mut std::os::raw::c_void = std::ptr::null_mut();
    let mut env_ptr: *mut std::os::raw::c_void = std::ptr::null_mut();
    let code = unsafe { create(&mut vm_ptr, &mut env_ptr, &mut args) };
    if code != 0 || vm_ptr.is_null() {
        return Err(format!("JNI_CreateJavaVM 返回 {}", describe_jint(code)));
    }
    match unsafe { jni::JavaVM::from_raw(vm_ptr.cast()) } {
        Ok(vm) => {
            // libjvm 的句柄刻意不 dlclose：JVM 只能跟进程同生死，卸载库只会让后续调用踩空。
            let _ = handle;
            Ok(JniHandle(vm))
        }
        Err(error) => Err(format!("JVM 起来了但拿不到 JNI 句柄：{error}")),
    }
}

/// CString 需要跟选项数组一起活着，所以自己存一份，指针只在本函数栈帧内使用。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct CStringHolder(std::ffi::CString);

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl CStringHolder {
    fn new(value: String) -> Result<Self, String> {
        std::ffi::CString::new(value)
            .map(Self)
            .map_err(|_| "启动参数里有 NUL".to_string())
    }

    fn as_ptr(&self) -> *mut std::os::raw::c_char {
        self.0.as_ptr() as *mut std::os::raw::c_char
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn default_opts(java_home: &str, extra_opts: &[String]) -> Vec<String> {
    let mut out = vec![
        // 加载器版本 JSON 会下发 `-XX:+UseCompactObjectHeaders`（JDK 25 才有）、
        // `-XX:StackShadowPages` 这类按 JDK 版本生效的开关。我们手上同时有 21 和 25 两档运行层，
        // 认不出来的写法一个就足够让 JNI_CreateJavaVM 整个失败、屏幕上什么都不出现。
        // 这条必须排在最前，HotSpot 是顺序解析的。
        "-XX:+IgnoreUnrecognizedVMOptions".to_string(),
        format!("-Xmx{}m", heap_mib()),
        "-Xss1m".to_string(),
        format!("-Djava.home={java_home}"),
        "-Dfile.encoding=UTF-8".to_string(),
        "-Dsun.java.command=aurora.runtime.boot".to_string(),
        // JLI_Launch 会自己设这个；我们直接调 JNI_CreateJavaVM，Forge 一类模组要靠它。
        format!("-Djava.library.path={}", java_home_to_libs(java_home)),
    ];
    out.extend(identity_opts(
        crate::device::api_level(),
        &crate::device::soc_name(),
        std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(0),
    ));
    out.extend(addmods_opts());
    out.extend(extra_opts.iter().cloned());
    out
}

/// `--add-modules` 在这条路上唯一的生效写法：`-Djdk.module.addmods.N=模块名`（逗号分隔）。
///
/// 为什么不是直接下发 `--add-modules=jdk.zipfs`：那个选项是启动器 `libjli` 解析的，它做的事
/// 就是把它翻译成同名前缀的 system property 再交给 `JNI_CreateJavaVM`（`ModuleBootstrap.addModules()`
/// 读 `jdk.module.addmods.` 前缀，见 JDK 25 `java.base/jdk/internal/module/ModuleBootstrap.java`
/// 第 183、644 行）。我们是直接 dlopen `libjvm.so` 调 `JNI_CreateJavaVM`，中间没有 `libjli`，
/// 所以那两轮往 `debug.aurora.jvmopts` 里塞 `--add-modules` 的尝试等于没下发。
///
/// 为什么必须有它：Forge / NeoForge 的 securejarhandler 在 `UnionFileSystem` 静态块里
/// `Class.forName("jdk.nio.zipfs.ZipPath")`，真机回执 `RuntimeException: ClassNotFoundException`。
/// 那颗模块**在包里**（`jimage list` 数出来 69 个模块，含 `jdk.zipfs`），缺的只是把它列进 root set；
/// 而一旦 root set 由我们指定，`ModuleBootstrap.boot2()` 就不再走「预生成的配置」那条捷径
/// （第 221 行要求 `addModules.isEmpty()`），会真做一次完整解析。
///
/// 对照口：`setprop debug.aurora.addmods none` 关掉注入（同一个包就能 A/B），
/// 也可以是逗号分隔的模块名列表，用来试 `jdk.zipfs` 之外的组合。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn addmods_opts() -> Vec<String> {
    #[cfg(target_os = "android")]
    let spec = crate::debug_prop("debug.aurora.addmods");
    #[cfg(not(target_os = "android"))]
    let spec = String::new();
    addmods_opts_for(&spec)
}

/// 上面那层的纯函数部分，单测打的是这个。空串按默认值（`jdk.zipfs`）处理。
fn addmods_opts_for(spec: &str) -> Vec<String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return vec![format!("-Djdk.module.addmods.0={DEFAULT_ADDMODS}")];
    }
    if spec.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    // 属性值上限 92 字节，写错成一大串时宁可截断也别让 JNI_CreateJavaVM 拿到半条选项。
    let names: Vec<&str> = spec
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
        .collect();
    if names.is_empty() {
        return Vec::new();
    }
    vec![format!("-Djdk.module.addmods.0={}", names.join(","))]
}

/// 安卓线上默认要进 boot 层的那颗模块。
const DEFAULT_ADDMODS: &str = "jdk.zipfs";

/// 告诉 JVM「这是装了 Linux 版 OpenJDK 的安卓机」。FCL 也这么做：运行层本身报的是
/// 普通 Linux，模组按 os.name 选路径分隔符、按 os.version 与 cpu.name 决定加载哪份
/// 原生库，只说 Linux 会让它们去 dlopen 桌面上的 glibc 产物。
/// 取不到的信息就不下发，宁缺毋滥。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn identity_opts(api_level: i32, soc: &str, processors: u32) -> Vec<String> {
    let mut out = Vec::new();
    if api_level > 0 {
        out.push("-Dos.name=Linux".to_string());
        out.push(format!("-Dos.version=Android-{api_level}"));
    }
    if !soc.is_empty() {
        out.push(format!("-Dcpu.name={soc}"));
    }
    // 部分安卓构建里 Runtime.availableProcessors() 恒等于 1，线程池会被压成一核；
    // 显式钉住数量，1.20+ 的打包器和各类异步模组都按它开线程。
    if processors > 1 {
        out.push(format!("-XX:ActiveProcessorCount={processors}"));
    }
    out
}

/// `-Djava.library.path` 的值：我们自带的依赖库 + 这颗 JDK 自己的原生库目录。
///
/// 为什么不止 sibling `libs/`：Termux 那代把所有 `.so` 收在 `libs/`，而 Java 8 那代的
/// `libjava.so` / `libawt.so` / `libfontmanager.so` 在 `<java_home>/lib/<OS_ARCH>/` 里，
/// 模组用 `System.loadLibrary` 找它们时走的就是这个属性。`lib/<OS_ARCH>/` 只在真存在时才加，
/// 所以宿主上（目录不存在）拿到的仍是 `<java_home>/lib:<parent>/libs` 两段。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn java_home_to_libs(java_home: &str) -> String {
    let home = Path::new(java_home);
    let mut out = vec![home.join("lib").to_string_lossy().to_string()];
    for rel in &NATIVE_DIRS[1..] {
        let dir = home.join(rel);
        if dir.is_dir() {
            let value = dir.to_string_lossy().to_string();
            if !out.contains(&value) {
                out.push(value);
            }
        }
    }
    if let Some(parent) = home.parent() {
        out.push(parent.join("libs").to_string_lossy().to_string());
    }
    out.join(":")
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn describe_jint(code: i32) -> String {
    match code {
        0 => "JNI_OK".to_string(),
        -1 => "JNI_ERR（通用失败）".to_string(),
        -2 => "JNI_EDETACHED（线程未附加）".to_string(),
        -3 => "JNI_EVERSION（JNI 版本不支持）".to_string(),
        -4 => "JNI_ENOMEM（内存不够，堆给大了）".to_string(),
        -5 => "JNI_EEXIST（这个进程已经有 JVM 了）".to_string(),
        -6 => "JNI_EINVALIDARGS（参数指针不合法）".to_string(),
        other => format!("未知返回码 {other}"),
    }
}

/// 属性读取失败不致命，但必须能在报告里看出"是取不到值"而不是"值本来为空"。
#[cfg(target_os = "android")]
pub(crate) fn property(vm: &jni::JavaVM, key: &str) -> String {
    let Ok(mut env) = vm.attach_current_thread() else {
        return String::new();
    };
    let Ok(class) = env.find_class("java/lang/System") else {
        return String::new();
    };
    let Ok(name) = env.new_string(key) else {
        return String::new();
    };
    let value = env.call_static_method(
        &class,
        "getProperty",
        "(Ljava/lang/String;)Ljava/lang/String;",
        &[(&name).into()],
    );
    match value {
        Ok(raw) => {
            let text = match raw.l() {
                Ok(obj) if !obj.is_null() => {
                    let as_string: &jni::objects::JString = (&obj).into();
                    env.get_string(as_string)
                        .map(|value| value.to_string_lossy().to_string())
                        .unwrap_or_default()
                }
                _ => String::new(),
            };
            // getProperty 找不到 key 时抛的异常已经被 call_static_method 带回来，
            // 但挂着的异常会毁掉后续调用，这里统一读走。
            let _ = crate::handoff::take_exception(&mut env);
            text
        }
        Err(_) => {
            let _ = crate::handoff::take_exception(&mut env);
            String::new()
        }
    }
}

/// 起 JVM 失败时的早退分支很多，先给一份字段齐空的报告，免得每处重抄一遍。
fn blank_report(abi: &str, java_home: String) -> BootReport {
    BootReport {
        ok: false,
        abi: abi.to_string(),
        java_home,
        dlopen_detail: String::new(),
        create_detail: String::new(),
        java_version: String::new(),
        java_home_prop: String::new(),
        os_arch: String::new(),
        max_memory_mib: 0,
        heap_budget_mib: 0,
        native_budget_mib: 0,
        reserve_budget_mib: 0,
        processors: 0,
        smoke_detail: String::new(),
        message: String::new(),
    }
}

/// 自检：起 JVM + 跑一段最小 Java 代码。能过就说明"数据目录 dlopen + 进程内 JVM"
/// 这台机器上行得通；游戏本体的渲染层是另一件事，不在这个结论里。
/// `jni` 只在安卓目标下参与链接，所以起 JVM 的那段整体留在 android 分支里。
pub(crate) async fn self_test(app: &tauri::AppHandle) -> Result<BootReport, String> {
    let abi = abi_key().unwrap_or("unknown").to_string();
    let root = runtime_root(app)?;
    let Some(entry) = read_marker(&root) else {
        let mut report = blank_report(&abi, String::new());
        report.message = "还没装自带运行层，先点安装。".to_string();
        return Ok(report);
    };
    let java_home = install_dir(&root, &entry).join("java");
    if !java_home.is_dir() {
        return Err(format!("运行层目录不见了：{}", java_home.display()));
    }
    let home_text = java_home.to_string_lossy().to_string();
    #[cfg(not(target_os = "android"))]
    {
        let mut report = blank_report(&abi, home_text);
        report.message = "桌面端不在本进程起 JVM，启动管线直接用系统 Java。".to_string();
        Ok(report)
    }
    #[cfg(target_os = "android")]
    boot_report(&abi, &java_home, home_text)
}

#[cfg(target_os = "android")]
fn boot_report(abi: &str, java_home: &Path, home_text: String) -> Result<BootReport, String> {
    let vm = match ensure_jvm(java_home, &[]) {
        Ok(vm) => vm,
        Err(error) => {
            let (dlopen, create) = split_stage(&error);
            let mut report = blank_report(abi, home_text);
            report.dlopen_detail = dlopen;
            report.create_detail = create;
            report.message = error;
            return Ok(report);
        }
    };
    let (smoke_ok, smoke_detail) = match smoke_run(vm) {
        Ok(text) => (true, text),
        Err(error) => (false, error),
    };
    let max_memory_mib = runtime_max_memory(vm)
        .map(|bytes| bytes / 1048576)
        .unwrap_or(0);
    let processors = runtime_processors(vm).unwrap_or(0);
    let total_mib = crate::device::ram_total_mib();
    let plan = plan_memory(total_mib);
    let java_version = property(vm, "java.version");
    let java_home_prop = property(vm, "java.home");
    let os_arch = property(vm, "os.arch");
    let os_version = property(vm, "os.version");
    // 平台身份是启动参数里下发的，回读一次才知道有没有被 ROM 的构建覆盖掉。
    let asked = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(0);
    let identity = match (os_version.starts_with("Android-"), processors) {
        (true, 0..=1) if asked > 1 => format!("，平台 {os_version}（只看到 {processors} 核，核数没生效）"),
        (true, p) if p > 1 => format!("，平台 {os_version}，可见 {p} 核"),
        (true, _) => format!("，平台 {os_version}"),
        (false, _) if asked > 1 => format!("，os.version {os_version}（平台身份没下发成功）"),
        (false, _) => String::new(),
    };
    let ok = smoke_ok && !java_version.is_empty();
    // 32 位上分掉的三份小于可见内存，不说明的话会被当成算错了账。
    let addr_note = if plan.heap_mib + plan.native_mib + plan.reserve_mib < total_mib {
        format!(
            "，32 位地址空间封顶，另有 {} MiB 可见内存不规划",
            total_mib - plan.heap_mib - plan.native_mib - plan.reserve_mib
        )
    } else {
        String::new()
    };
    let message = if ok {
        format!(
            "进程内 JVM 可用：Java {java_version}，os.arch {os_arch}{identity}，堆上限 {} MiB（预算 堆 {} / native {} / 预留 {} MiB{addr_note}）。",
            max_memory_mib, plan.heap_mib, plan.native_mib, plan.reserve_mib
        )
    } else {
        smoke_detail.clone()
    };
    let dlopen_detail = if ok {
        "libjvm.so 已加载".to_string()
    } else {
        String::new()
    };
    let create_detail = if ok { describe_jint(0) } else { String::new() };
    Ok(BootReport {
        ok,
        java_home_prop,
        java_version,
        os_arch,
        max_memory_mib,
        heap_budget_mib: plan.heap_mib,
        native_budget_mib: plan.native_mib,
        reserve_budget_mib: plan.reserve_mib,
        processors,
        smoke_detail,
        dlopen_detail,
        create_detail,
        message,
        ..blank_report(abi, home_text)
    })
}

/// ensure_jvm 的错误串里已经带了阶段名，这里只拆成两栏好在前端分别显示。
#[cfg(target_os = "android")]
fn split_stage(error: &str) -> (String, String) {
    if error.starts_with("dlopen") || error.starts_with("libjvm.so 里没有") {
        (error.to_string(), String::new())
    } else {
        (String::new(), error.to_string())
    }
}

/// 最小 Java 代码：证明模块镜像、类加载和跨边界字符串都通了。
#[cfg(target_os = "android")]
fn smoke_run(vm: &jni::JavaVM) -> Result<String, String> {
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("附加线程失败：{error}"))?;
    let class = env
        .find_class("java/util/ArrayList")
        .map_err(|error| format!("找不到 ArrayList：{error}"))?;
    let list = env
        .new_object(&class, "()V", &[])
        .map_err(|error| format!("new ArrayList 失败：{error}"))?;
    let item = env
        .new_string("aurora")
        .map_err(|error| format!("new String 失败：{error}"))?;
    env.call_method(&list, "add", "(Ljava/lang/Object;)Z", &[(&item).into()])
        .map_err(|error| format!("ArrayList.add 失败：{error}"))?;
    let size = env
        .call_method(&list, "size", "()I", &[])
        .and_then(|value| value.i())
        .map_err(|error| format!("ArrayList.size 失败：{error}"))?;
    if size != 1 {
        return Err(format!("ArrayList 里应该有 1 个元素，实际 {size}"));
    }
    let _ = crate::handoff::take_exception(&mut env);
    Ok("ArrayList 增查通过".to_string())
}

#[cfg(target_os = "android")]
fn runtime_max_memory(vm: &jni::JavaVM) -> Result<u64, String> {
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let class = env
        .find_class("java/lang/Runtime")
        .map_err(|e| e.to_string())?;
    let rt = env
        .call_static_method(&class, "getRuntime", "()Ljava/lang/Runtime;", &[])
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let bytes = env
        .call_method(&rt, "maxMemory", "()J", &[])
        .and_then(|value| value.j())
        .map_err(|e| e.to_string())?;
    let _ = crate::handoff::take_exception(&mut env);
    Ok(bytes.max(0) as u64)
}

#[cfg(target_os = "android")]
fn runtime_processors(vm: &jni::JavaVM) -> Option<u32> {
    let mut env = vm.attach_current_thread().ok()?;
    let class = env.find_class("java/lang/Runtime").ok()?;
    let rt = env
        .call_static_method(&class, "getRuntime", "()Ljava/lang/Runtime;", &[])
        .ok()?
        .l()
        .ok()?;
    let value = env
        .call_method(&rt, "availableProcessors", "()I", &[])
        .ok()?
        .i()
        .ok()?;
    let _ = crate::handoff::take_exception(&mut env);
    Some(value.max(0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(abi: &str, java: u32) -> IndexEntry {
        IndexEntry {
            abi: abi.to_string(),
            java,
            java_version: format!("{java}.0.1"),
            zip: format!("aurora-android-jre-{java}-{abi}.zip"),
            bytes: 1,
            sha256: "x".repeat(64),
            sha512: "y".repeat(128),
            files: 1,
        }
    }

    #[test]
    fn pick_entry_prefers_the_newest_java_for_the_abi() {
        let index = IndexFile {
            base: "https://aurora.qlm.org.cn/download/runtimes/android/".to_string(),
            entries: vec![entry("aarch64", 17), entry("aarch64", 21), entry("arm", 21)],
        };
        assert_eq!(pick_entry_for(&index, "aarch64", 0).unwrap().java, 21);
        assert_eq!(pick_entry_for(&index, "x86_64", 0).map(|_| ()), None);
    }

    #[test]
    fn pick_entry_honours_the_required_java_major() {
        let index = IndexFile {
            base: String::new(),
            entries: vec![
                entry("aarch64", 25),
                entry("aarch64", 21),
                entry("aarch64", 17),
            ],
        };
        // 够用的里面取最小的：MC 26.4.1 要 25、1.20.1 要 21，两份都在盘上时不该顺手升版本
        // ——一个进程只能有一个 JVM，选错版本不是重下一个能补救的。
        assert_eq!(pick_entry_for(&index, "aarch64", 21).unwrap().java, 21);
        assert_eq!(pick_entry_for(&index, "aarch64", 22).unwrap().java, 25);
        assert_eq!(pick_entry_for(&index, "aarch64", 25).unwrap().java, 25);
        // 一条都不够用时退回最大的，让启动去报 UnsupportedClassVersionError（有效信息），
        // 而不是在选包这一步就失败——用户要的就是「拿 21 试 26.4.1 会怎样」。
        assert_eq!(pick_entry_for(&index, "aarch64", 26).unwrap().java, 25);
        assert_eq!(pick_entry_for(&index, "aarch64", 0).unwrap().java, 25);
    }

    #[test]
    fn java8_tier_is_only_picked_when_the_instance_actually_needs_it() {
        // 索引里现在有 8/17/21/25 四档。要 Java 8 的实例（1.12.2 及更早）必须命中 8，
        // 而 17 以上的要求一步都不许退到 8——反过来的话 1.17+ 会拿到跑不动的旧 JVM。
        let index = IndexFile {
            base: String::new(),
            entries: vec![
                entry("aarch64", 17),
                entry("aarch64", 21),
                entry("aarch64", 25),
                entry("aarch64", 8),
                entry("arm", 8),
            ],
        };
        assert_eq!(pick_entry_for(&index, "aarch64", 8).unwrap().java, 8);
        assert_eq!(pick_entry_for(&index, "arm", 8).unwrap().java, 8);
        assert_eq!(pick_entry_for(&index, "aarch64", 17).unwrap().java, 17);
        assert_eq!(pick_entry_for(&index, "aarch64", 18).unwrap().java, 21);
        // 没写要求时仍然是最新那档，老用户点「安装运行层」的行为不变。
        assert_eq!(pick_entry_for(&index, "aarch64", 0).unwrap().java, 25);
    }

    #[test]
    fn required_java_walks_inherits_from_until_it_finds_a_major() {
        let root = std::env::temp_dir().join(format!("aurora-reqjava-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |id: &str, body: &str| {
            let dir = root.join("versions").join(id);
            fs::create_dir_all(&dir).expect("mkdir version");
            fs::write(dir.join(format!("{id}.json")), body).expect("json");
        };
        // 1.12.2 原版写明 Java 8。
        write("1.12.2", r#"{"id":"1.12.2","javaVersion":{"majorVersion":8}}"#);
        assert_eq!(required_java_from_versions(&root, None, "1.12.2"), 8);
        // 加载器那条只写 inheritsFrom，Java 要求挂在原版身上——一步就退回 0 的话，
        // 「安装运行层」会给 1.12.2 装上 Java 25，装完还是跑不起来。
        write(
            "1.12.2-Forge-14.23.5.2859",
            r#"{"id":"1.12.2-Forge-14.23.5.2859","inheritsFrom":"1.12.2"}"#,
        );
        assert_eq!(
            required_java_from_versions(&root, None, "1.12.2-Forge-14.23.5.2859"),
            8
        );
        // 版本 JSON 根本没落下（实例只建了记录还没装版本）→ 0，交给「取最新」那条路。
        assert_eq!(required_java_from_versions(&root, None, "26.4.1"), 0);
        // 共享目录里的版本也要能读到。
        let shared = root.join("shared");
        let dir = shared.join("versions").join("1.20.1");
        fs::create_dir_all(&dir).expect("mkdir shared");
        fs::write(
            dir.join("1.20.1.json"),
            r#"{"id":"1.20.1","javaVersion":{"majorVersion":17}}"#,
        )
        .expect("shared json");
        assert_eq!(
            required_java_from_versions(&root, Some(&shared), "1.20.1"),
            17
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn addmods_opts_uses_the_property_channel_libjli_would_write() {
        // 默认注入 jdk.zipfs，且写法必须是 property——`--add-modules` 那种形式进程内 JVM 不认。
        assert_eq!(
            addmods_opts_for(""),
            vec!["-Djdk.module.addmods.0=jdk.zipfs".to_string()]
        );
        assert_eq!(addmods_opts_for("none"), Vec::<String>::new());
        assert_eq!(addmods_opts_for("NONE"), Vec::<String>::new());
        // 空白规整、多项合并成一条（`ModuleBootstrap.addModules()` 按逗号切，索引从 0 连排）。
        assert_eq!(
            addmods_opts_for(" jdk.zipfs , jdk.jfr "),
            vec!["-Djdk.module.addmods.0=jdk.zipfs,jdk.jfr".to_string()]
        );
        // 属性是 adb `setprop` 传进来的，模块名之外的字符一律丢掉，全丢光就当没注入。
        assert_eq!(addmods_opts_for("jdk.zipfs; rm -rf /"), Vec::<String>::new());
        assert_eq!(
            addmods_opts_for("jdk.nio.mapmode"),
            vec!["-Djdk.module.addmods.0=jdk.nio.mapmode".to_string()]
        );
    }

    #[test]
    fn java_major_of_handles_the_legacy_1_x_scheme() {
        assert_eq!(java_major_of("25.0.5"), Some(25));
        assert_eq!(java_major_of("21"), Some(21));
        assert_eq!(java_major_of("1.8.0_332"), Some(8));
        assert_eq!(java_major_of(""), None);
        assert_eq!(java_major_of("openjdk 25"), None);
    }

    #[test]
    fn installed_runtimes_lists_every_jre_on_disk() {
        let root = std::env::temp_dir().join(format!("aurora-jres-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let stub = |name: &str, release_major: &str, abi: &str| {
            let java = root.join(name).join("java");
            fs::create_dir_all(java.join("lib/server")).expect("mkdir");
            fs::write(
                java.join("release"),
                format!("JAVA_VERSION=\"{release_major}\"\nOS_ARCH=\"{abi}\"\n"),
            )
            .expect("release");
            fs::write(java.join("lib/server/libjvm.so"), b"ELF").expect("libjvm");
        };
        stub("jre25-aarch64", "25.0.5", "aarch64");
        stub("jre21-aarch64", "21.0.13.1", "aarch64");
        stub("jre21-arm", "21.0.13.1", "arm");
        // 目录名写错也按包内 release 认：真正在跑的是那个 JDK，不是我们起的名字。
        stub("jre9-aarch64", "17.0.9", "aarch64");
        // 半截目录（解包中断，缺 libjvm.so）不算装好。
        let half = root.join("jre26-aarch64/java");
        fs::create_dir_all(half.join("lib/server")).expect("mkdir half");
        fs::write(half.join("release"), "JAVA_VERSION=\"26\"\n").expect("release half");

        let found = installed_runtimes(&root, "aarch64");
        assert_eq!(
            found.iter().map(|(major, _)| *major).collect::<Vec<_>>(),
            vec![17, 21, 25],
            "要按大版本升序、只收本机 ABI、且不完整的那份"
        );
        assert_eq!(
            installed_runtimes(&root, "arm")
                .iter()
                .map(|(major, _)| *major)
                .collect::<Vec<_>>(),
            vec![21]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_urls_put_our_mirror_before_github() {
        let urls = zip_urls(
            &entry("aarch64", 21),
            "https://aurora.qlm.org.cn/download/runtimes/android/",
            "0.7.5.4",
        );
        assert!(urls[0].ends_with("aurora-android-jre-21-aarch64.zip"));
        assert!(urls
            .iter()
            .any(|url| url.starts_with("https://aurora.qlm.org.cn/")));
        let android_tag = urls
            .iter()
            .position(|url| url.contains("releases/download/android-0.7.5.4"))
            .expect("缺少安卓线自己的 tag 兜底");
        assert!(
            urls[android_tag].contains("xcqm12/aurora-launcher-android"),
            "android tag 挂在拆仓后的安卓独立仓，实际：{}",
            urls[android_tag]
        );
        let v_tag = urls
            .iter()
            .position(|url| url.contains("releases/download/v0.7.5.4"))
            .expect("缺少桌面仓 v tag 的历史兜底");
        assert!(v_tag > android_tag);
        assert!(
            urls[v_tag].contains("xcqm12/aurora-launcher/releases"),
            "0.7.5.4 及以前的 Java 21 包挂在桌面仓，实际：{}",
            urls[v_tag]
        );
        assert_eq!(urls.len(), urls.iter().collect::<std::collections::HashSet<_>>().len());
    }

    #[test]
    fn repo_copy_of_the_index_matches_the_github_fallback_url() {
        // 兜底 URL 指向仓库里的那份副本；副本被挪走或解析不了时这条断言先失败，
        // 而不是等到分发站挂了才发现兜底早就是 404。
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("server/distribution-site/download/runtimes/android");
        let text = fs::read_to_string(path.join("aurora-android-jre-index.json")).unwrap();
        assert!(INDEX_SOURCES
            .iter()
            .any(|url| url.ends_with("aurora-android-jre-index.json")
                && url.contains("server/distribution-site/download/runtimes/android/")));
        // 拆仓之后运行层的仓库副本归安卓独立仓；两条 URL 都指它的 `main`，
        // 免得哪天桌面发布顺手改到索引，安卓端才发现兜底 404。
        let copies: Vec<&&str> = INDEX_SOURCES
            .iter()
            .filter(|url| url.contains("server/distribution-site/download/runtimes/android"))
            .collect();
        assert_eq!(copies.len(), 2, "GitHub 和 Gitee 的副本 URL 都要在");
        assert!(
            copies
                .iter()
                .all(|url| url.contains("aurora-launcher-android")),
            "运行层副本必须指向安卓独立仓，实际：{copies:?}"
        );
        let index: IndexFile = serde_json::from_str(&text).unwrap();
        assert!(index.base.ends_with("/download/runtimes/android/"));
        for abi in ["aarch64", "arm"] {
            let newest = pick_entry_for(&index, abi, 0).unwrap();
            // 一条完整的重打包 JDK 有 140 多个成员；写死 143 会让每次换 Termux 版本都红，
            // 而真正的契约是「记录完整、哈希在、能按版本要求选出来」。
            assert!(
                newest.files > 100,
                "{abi} 的记录不像一份完整 JDK：{} 个文件",
                newest.files
            );
            assert_eq!(newest.sha512.len(), 128);
            assert!(newest.java >= 21);
            // 版本要求 21 必须还能选出来（老实例要用），除非索引里只剩一条更晚的。
            let for21 = pick_entry_for(&index, abi, 21).unwrap();
            assert!(for21.java >= 21 && for21.java <= newest.java);
            // Java 8 是 1.12.2 那一代的门槛：索引里少了这一档，「安装运行层」就会给老实例
            // 装上 25，装完照样起不来。这条断言只在仓库副本上跑，所以发出去的 JSON 一改就红。
            assert_eq!(
                pick_entry_for(&index, abi, 8).unwrap().java,
                8,
                "{abi} 没有 Java 8 运行层"
            );
            assert_eq!(
                pick_entry_for(&index, abi, 17).unwrap().java,
                17,
                "{abi} 要 Java 17 时不该升到 21"
            );
            assert_eq!(
                pick_entry_for(&index, abi, u32::MAX).unwrap().java,
                newest.java,
                "要不到时得退回最大那条，让启动去报版本不兼容而不是选包失败"
            );
        }
    }

    #[test]
    fn heap_falls_back_to_the_floor_only_when_ram_is_unknown() {
        // 断言写成 heap_mib() == HEAP_MIN_MIB 等于把「这台机器有没有 /proc/meminfo」
        // 写进用例：Windows runner 读不到所以过，Linux runner 读得到就必红。真正要守的
        // 两条是「读不到时落下限」和「读到了也夹在带内」，各自用能确定的输入验。
        assert_eq!(plan_memory_at(0, false).heap_mib, HEAP_MIN_MIB);
        assert_eq!(plan_memory_at(0, true).heap_mib, HEAP_MIN_MIB);
        let heap = heap_mib();
        assert!(
            (HEAP_MIN_MIB..=HEAP_MAX_MIB).contains(&heap),
            "heap {heap} 出带"
        );
    }

    #[test]
    fn lp32_plans_against_the_address_space_not_the_ram() {
        // 真机那台 4 GB armv7 按物理内存算会给出 堆 1020 / native 2040，
        // 32 位地址空间根本装不下，只是把 OOM 推迟到游戏里。
        let plan = plan_memory_at(4096, true);
        assert!(
            plan.heap_mib + plan.native_mib <= LP32_BUDGET_MAX_MIB,
            "{plan:?}"
        );
        assert!(plan.heap_mib <= LP32_HEAP_MAX_MIB, "{plan:?}");
        assert!(plan.native_mib >= NATIVE_MIN_MIB, "{plan:?}");
        // 同内存的 64 位机不受这条限制。
        let lp64 = plan_memory_at(4096, false);
        assert!(lp64.heap_mib > plan.heap_mib, "{lp64:?} !> {plan:?}");
        // 小内存的 32 位机不能让地址上限把堆压成 0，分账也不能超过可见内存。
        let tiny = plan_memory_at(1024, true);
        assert!(tiny.heap_mib >= HEAP_MIN_MIB, "{tiny:?}");
        assert!(
            tiny.heap_mib + tiny.native_mib + tiny.reserve_mib <= 1024,
            "{tiny:?}"
        );
    }

    #[test]
    fn memory_split_keeps_the_books_and_leaves_room_for_native() {
        // 三份必须刚好分完可见内存，且堆再大也不能吃掉 native 的下限。
        for total in [1024u64, 2048, 3072, 4096, 8192, 16384] {
            let plan = plan_memory(total);
            assert_eq!(
                plan.heap_mib + plan.native_mib + plan.reserve_mib,
                total,
                "{total} MiB 机分账不平：{plan:?}"
            );
            assert!(plan.heap_mib <= HEAP_MAX_MIB, "{plan:?}");
            assert!(plan.heap_mib > 0, "{plan:?}");
            assert!(plan.native_mib >= (NATIVE_MIN_MIB).min((total - plan.reserve_mib) / 2), "{plan:?}");
        }
        // 6 GB 以上堆封顶在 1536 MiB，多出来的内存归 native，不是继续灌堆。
        let big = plan_memory(8192);
        assert_eq!(big.heap_mib, HEAP_MAX_MIB);
        assert!(big.native_mib > 4096, "{big:?}");
        // 以前是 total/3：8 GB 机会拿到 2730 MiB 堆，现在不会。
        assert!(big.heap_mib < 8192 / 3);
        // 堆预算随机型单调上升，不会出现"内存越大给堆越少"。
        let mut last = 0;
        for total in [1024u64, 2048, 4096, 6144, 8192, 12288] {
            let heap = plan_memory(total).heap_mib;
            assert!(heap >= last, "{total} MiB 机反而只给 {heap}");
            last = heap;
        }
        let unknown = plan_memory(0);
        assert_eq!((unknown.heap_mib, unknown.native_mib), (HEAP_MIN_MIB, 0));
    }

    #[test]
    fn library_path_leads_with_the_jdk_own_lib_dir() {
        // 宿主是 Windows 时 join 会写出反斜杠，所以按路径分段而不是字符串比较。
        let value = java_home_to_libs("/data/runtimes/jre21-aarch64/java");
        let parts: Vec<&Path> = value.split(':').map(Path::new).collect();
        assert_eq!(
            parts,
            vec![
                Path::new("/data/runtimes/jre21-aarch64/java/lib"),
                Path::new("/data/runtimes/jre21-aarch64/libs"),
            ],
            "两代布局都要覆盖，且我们自带的依赖库排在最后（不抢 JDK 自己的同名库）"
        );
    }

    #[test]
    fn jvm_lib_candidates_cover_both_runtime_generations() {
        let root = std::env::temp_dir().join(format!("aurora-jvmrel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // Termux 重打包那代：lib/server/libjvm.so。
        let termux = root.join("jre21-aarch64/java");
        fs::create_dir_all(termux.join("lib/server")).expect("mkdir");
        fs::write(termux.join("lib/server/libjvm.so"), b"ELF").expect("write");
        // Java 8 那代：lib/<OS_ARCH>/{server,client}/libjvm.so，且刻意不拍平。
        let vendor = root.join("jre8-aarch64/java");
        fs::create_dir_all(vendor.join("lib/aarch64/server")).expect("mkdir v");
        fs::write(vendor.join("lib/aarch64/server/libjvm.so"), b"ELF").expect("write v");
        let arm32 = root.join("jre8-arm/java");
        fs::create_dir_all(arm32.join("lib/aarch32/client")).expect("mkdir a");
        fs::write(arm32.join("lib/aarch32/client/libjvm.so"), b"ELF").expect("write a");

        assert_eq!(
            jvm_lib(&termux).expect("termux"),
            termux.join("lib/server/libjvm.so")
        );
        assert_eq!(
            jvm_lib(&vendor).expect("vendor"),
            vendor.join("lib/aarch64/server/libjvm.so")
        );
        assert_eq!(
            jvm_lib(&arm32).expect("arm32"),
            arm32.join("lib/aarch32/client/libjvm.so")
        );
        // 半截目录（解包中断）必须一个都认不出来，否则报错会指向一个不存在的路径。
        assert_eq!(jvm_lib(&root.join("nope/java")), None);
        // 同一份里两种布局并存时按候选顺序取 Termux 那条，别随机。
        fs::create_dir_all(termux.join("lib/aarch64/server")).expect("mkdir both");
        fs::write(termux.join("lib/aarch64/server/libjvm.so"), b"ELF").expect("write both");
        assert_eq!(
            jvm_lib(&termux).expect("both"),
            termux.join("lib/server/libjvm.so")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn arm_abi_also_accepts_the_hotspot_os_arch_spelling() {
        // 我们的索引按安卓 ABI 写 `arm`，JDK 8 的 release 按 HotSpot 口径写 `aarch32`。
        assert!(os_arch_matches("arm", "arm"));
        assert!(os_arch_matches("aarch32", "arm"));
        assert!(os_arch_matches("aarch64", "aarch64"));
        assert!(!os_arch_matches("aarch32", "aarch64"));
        assert!(!os_arch_matches("x86_64", "aarch64"));
    }

    #[test]
    fn default_opts_carries_the_flags_mods_expect() {
        let opts = default_opts(
            "/data/runtimes/jre21-aarch64/java",
            &["-XX:+UseSerialGC".to_string()],
        );
        let joined = opts.join(" ");
        for needle in [
            "-Xmx",
            "-Djava.home=",
            "-Dsun.java.command=",
            "-Djava.library.path=",
        ] {
            assert!(joined.contains(needle), "缺少 {needle}：{joined}");
        }
        assert!(opts.last().unwrap().contains("UseSerialGC"));
    }

    #[test]
    fn identity_opts_announces_android_without_lying() {
        let full = identity_opts(34, "SM8650", 8).join(" ");
        for needle in [
            "-Dos.name=Linux",
            "-Dos.version=Android-34",
            "-Dcpu.name=SM8650",
            "-XX:ActiveProcessorCount=8",
        ] {
            assert!(full.contains(needle), "缺少 {needle}：{full}");
        }
        // 单核虚拟机、读不到属性（桌面自检）时不能凭空编一个平台身份。
        assert!(identity_opts(0, "", 1).is_empty());
        assert!(!identity_opts(31, "", 1).join(" ").contains("ActiveProcessorCount"));
        assert!(!identity_opts(31, "qcom", 1).join(" ").contains("Android-34"));
    }

    #[test]
    fn release_os_arch_is_only_enforced_when_present() {
        let dir = std::env::temp_dir().join(format!("aurora-release-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("tempdir");
        let file = dir.join("release");
        fs::write(&file, b"JAVA_VERSION=\"21.0.13.1\"\nOS_ARCH=\"arm\"\n").expect("write");
        assert_eq!(release_os_arch(&file).as_deref(), Some("arm"));
        // 老包/精简包里没有 OS_ARCH 时不该报错，交给 dlopen 去判。
        fs::write(&file, b"JAVA_VERSION=\"21\"\n").expect("write");
        assert_eq!(release_os_arch(&file), None);
        assert_eq!(release_os_arch(&dir.join("nope")), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn jint_codes_map_to_readable_text() {
        assert!(describe_jint(-4).contains("内存不够"));
        assert!(describe_jint(-5).contains("已经有 JVM"));
        assert!(describe_jint(42).contains("未知返回码"));
    }

    #[test]
    fn unpack_refuses_entries_escaping_the_target_dir() {
        let dir = std::env::temp_dir().join(format!("aurora-jre-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let zip_path = dir.join("evil.zip");
        {
            let mut archive = zip::ZipWriter::new(fs::File::create(&zip_path).expect("zip"));
            let options = zip::write::SimpleFileOptions::default();
            archive
                .start_file("../escaped.txt", options)
                .expect("entry");
            io::Write::write_all(&mut archive, b"nope").expect("write");
            archive.finish().expect("finish");
        }
        let error = unpack(&zip_path, &dir.join("out")).expect_err("逃逸条目必须被拒绝");
        assert!(error.contains("跑出解包目录"), "实际错误：{error}");
        assert!(!dir.join("escaped.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_layout_names_the_missing_piece() {
        let dir = std::env::temp_dir().join(format!("aurora-jre-layout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("java/lib")).expect("dirs");
        fs::write(dir.join("java/release"), b"JAVA_VERSION=\"21.0.13.1\"").expect("release");
        fs::create_dir_all(dir.join("java/lib/server")).expect("dirs jvm");
        // 第一道就是 libjvm.so，而且要把查过的位置逐个吐出来：真机上「文件在、只是目录差一层」
        // 和「这颗库根本没进包」是两条不同的下一步。
        let error = verify_layout(&dir).expect_err("空目录不该通过");
        assert!(error.contains("libjvm.so"), "实际错误：{error}");
        assert!(error.contains("lib/aarch32/client"), "实际错误：{error}");
        fs::write(dir.join("java/lib/server/libjvm.so"), b"ELF").expect("jvm");
        let error = verify_layout(&dir).expect_err("还缺原生库");
        assert!(error.contains("libjava.so"), "实际错误：{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_layout_accepts_the_java8_vendor_shape() {
        let dir = std::env::temp_dir().join(format!("aurora-jre8-layout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let lib = dir.join("java/lib/aarch32");
        fs::create_dir_all(lib.join("client")).expect("dirs");
        fs::write(
            dir.join("java/release"),
            b"JAVA_VERSION=\"1.8.0_482\"\nOS_ARCH=\"aarch32\"\n",
        )
        .expect("release");
        fs::write(lib.join("client/libjvm.so"), b"ELF").expect("jvm");
        fs::write(lib.join("libjava.so"), b"ELF").expect("libjava");
        fs::create_dir_all(lib.join("jli")).expect("mkdir jli");
        fs::write(lib.join("jli/libjli.so"), b"ELF").expect("libjli");
        // rt.jar 是 JDK 8 唯一那份 boot class path，缺了它 JVM 起得来但一个类都加载不了。
        assert!(
            verify_layout(&dir).is_err(),
            "少了 lib/rt.jar 的 Java 8 包不该通过"
        );
        fs::write(dir.join("java/lib/rt.jar"), b"JAR").expect("rt");
        verify_layout(&dir).expect("Java 8 的 vendor 布局要通过，且没有 libs/ 也算完整");
        let _ = fs::remove_dir_all(&dir);
    }
}
