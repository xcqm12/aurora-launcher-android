use crate::{hide_console, launcher_user_agent, safe_filename, write_atomic};
use futures::stream::{self, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use zip::ZipArchive;

#[derive(Debug, Clone)]
pub struct LaunchContext {
    pub instance_dir: PathBuf,
    pub game_dir: PathBuf,
    pub assets_root: PathBuf,
    pub libraries_root: PathBuf,
    pub shared_root: Option<PathBuf>,
    pub version_id: String,
    pub java: Option<PathBuf>,
    pub memory_mb: u32,
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    pub user_type: String,
    pub client_id: String,
    pub xuid: String,
    pub authlib: Option<crate::yggdrasil::LaunchAuthlib>,
    pub ai_args: Vec<String>,
    pub download_source: String,
    pub proxy: String,
    /// 启动管线：native（默认，Rust 原生快速管线）| compat（兼容模式，
    /// 完全沿用 0.6.9 及之前的下载/参数行为，供出问题时回退对比）。
    pub pipeline: String,
    /// JVM 优化预设与额外参数（仅 native 生效）。
    pub jvm_optimize: bool,
    pub jvm_gc: String,
    pub extra_jvm_args: String,
    pub extra_game_args: String,
    /// 内置 Java 运行时的缓存根目录（`<data>/runtime`），None 表示只用系统 Java。
    pub runtime_root: Option<PathBuf>,
    /// 运行时策略：auto | managed | off。
    pub runtime_mode: String,
    /// 默认窗口尺寸与全屏（替换旧硬编码 854×480）。
    pub window_width: u32,
    pub window_height: u32,
    pub fullscreen: bool,
}

/// 启动管线模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pipeline {
    Native,
    Compat,
}

pub(crate) fn pipeline_of(value: &str) -> Pipeline {
    if value.trim() == "compat" {
        Pipeline::Compat
    } else {
        Pipeline::Native
    }
}

#[derive(Debug)]
pub struct Prepared {
    pub java: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

#[derive(Debug, Deserialize, Clone, Default)]
struct VersionJson {
    id: String,
    #[serde(rename = "inheritsFrom")]
    inherits_from: Option<String>,
    #[serde(rename = "mainClass")]
    main_class: Option<String>,
    #[serde(rename = "minecraftArguments")]
    minecraft_arguments: Option<String>,
    arguments: Option<Arguments>,
    libraries: Option<Vec<Library>>,
    #[serde(rename = "assetIndex")]
    asset_index: Option<AssetIndex>,
    assets: Option<String>,
    downloads: Option<VersionDownloads>,
    #[serde(rename = "javaVersion")]
    java_version: Option<JavaVersion>,
    logging: Option<Logging>,
    #[serde(rename = "type")]
    version_type: Option<String>,
    #[serde(skip)]
    client_jar_id: Option<String>,
}

#[derive(Debug, Deserialize, Clone, Default)]
struct Arguments {
    game: Option<Vec<Value>>,
    jvm: Option<Vec<Value>>,
}

#[derive(Debug, Deserialize, Clone)]
struct Library {
    name: String,
    downloads: Option<LibraryDownloads>,
    natives: Option<HashMap<String, String>>,
    rules: Option<Vec<Rule>>,
    extract: Option<Extract>,
    url: Option<String>,
}

#[derive(Debug, Deserialize, Clone, Default)]
struct LibraryDownloads {
    artifact: Option<Artifact>,
    classifiers: Option<HashMap<String, Artifact>>,
}

#[derive(Debug, Deserialize, Clone)]
struct Artifact {
    path: Option<String>,
    sha1: Option<String>,
    size: Option<u64>,
    url: String,
}

#[derive(Debug, Deserialize, Clone)]
struct Extract {
    exclude: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Clone)]
struct Rule {
    action: String,
    os: Option<OsRule>,
    features: Option<HashMap<String, bool>>,
}

#[derive(Debug, Deserialize, Clone)]
struct OsRule {
    name: Option<String>,
    arch: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
struct AssetIndex {
    id: String,
    sha1: Option<String>,
    size: Option<u64>,
    url: String,
}

#[derive(Debug, Deserialize, Clone, Default)]
struct VersionDownloads {
    client: Option<Artifact>,
}

#[derive(Debug, Deserialize, Clone)]
struct JavaVersion {
    #[serde(rename = "majorVersion")]
    major_version: u32,
    /// Mojang 的运行时组件名（java-runtime-delta 等），决定内置运行时取哪一份 JRE。
    component: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
struct Logging {
    client: Option<LoggingClient>,
}

#[derive(Debug, Deserialize, Clone)]
struct LoggingClient {
    argument: Option<String>,
    file: Option<LoggingFile>,
}

#[derive(Debug, Deserialize, Clone)]
struct LoggingFile {
    id: String,
    sha1: Option<String>,
    size: Option<u64>,
    url: String,
}

#[derive(Debug, Deserialize, Clone)]
struct AssetObjects {
    objects: HashMap<String, AssetObject>,
    #[serde(default, rename = "virtual")]
    virtual_: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Debug, Deserialize, Clone)]
struct AssetObject {
    hash: String,
    size: u64,
}

pub(crate) struct DownloadItem {
    pub(crate) url: String,
    pub(crate) path: PathBuf,
    pub(crate) sha1: Option<String>,
    pub(crate) size: u64,
}

fn merge_child(mut parent: VersionJson, child: VersionJson) -> VersionJson {
    if let Some(libs) = child.libraries.clone() {
        let mut merged = parent.libraries.take().unwrap_or_default();
        merged.extend(libs);
        parent.libraries = Some(merged);
    }
    if let Some(child_args) = child.arguments.clone() {
        let mut args = parent.arguments.take().unwrap_or_default();
        if let Some(game) = child_args.game {
            args.game.get_or_insert_with(Vec::new).extend(game);
        }
        if let Some(jvm) = child_args.jvm {
            args.jvm.get_or_insert_with(Vec::new).extend(jvm);
        }
        parent.arguments = Some(args);
    }
    if child.minecraft_arguments.is_some() {
        parent.minecraft_arguments = child.minecraft_arguments;
    }
    if child.main_class.is_some() {
        parent.main_class = child.main_class;
    }
    if child.asset_index.is_some() {
        parent.asset_index = child.asset_index;
    }
    if child.assets.is_some() {
        parent.assets = child.assets;
    }
    if let Some(downloads) = child.downloads {
        parent.downloads = Some(downloads);
        parent.client_jar_id = Some(child.id.clone());
    }
    if child.java_version.is_some() {
        parent.java_version = child.java_version;
    }
    if child.logging.is_some() {
        parent.logging = child.logging;
    }
    if child.version_type.is_some() {
        parent.version_type = child.version_type;
    }
    parent.id = child.id;
    // 保留继承来源：合并结果代表的是「继承型」版本，加载器启动时据此
    // 不放原版 client jar（见 json_provides_client）。
    if parent.inherits_from.is_none() {
        parent.inherits_from = child.inherits_from.clone();
    }
    parent
}

/// 版本文件缺失时报「查了哪里、下一步做什么」；只给一个 id 用户无从下手。
fn missing_version_message(id: &str, depth: usize, probed: &[PathBuf]) -> String {
    let paths: Vec<String> = probed
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    // depth == 0 才是用户点启动的那个版本；更深一层说明加载器装了但基版本被清了。
    let hint = if depth == 0 {
        "该实例还没装上这个版本，请先在「安装包」页面安装游戏版本或加载器"
    } else {
        "这是继承链上的基版本，请在「安装包」页面重新安装依赖它的加载器"
    };
    format!("找不到版本 JSON：{id}——{hint}。已查找：{}", paths.join("；"))
}

fn load_version(ctx: &LaunchContext, id: &str, depth: usize) -> Result<VersionJson, String> {
    if depth > 8 {
        return Err("版本继承层级过深".into());
    }
    let instance_path = ctx
        .game_dir
        .join("versions")
        .join(id)
        .join(format!("{id}.json"));
    let shared_path = ctx
        .shared_root
        .as_ref()
        .map(|root| root.join("versions").join(id).join(format!("{id}.json")));
    let shared_existing = shared_path.as_ref().filter(|value| value.exists());
    let path = if instance_path.exists() {
        instance_path
    } else if let Some(shared) = shared_existing.cloned() {
        shared
    } else {
        let mut probed = vec![instance_path];
        if let Some(shared) = shared_path {
            probed.push(shared);
        }
        return Err(missing_version_message(id, depth, &probed));
    };
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut version: VersionJson =
        serde_json::from_str(&text).map_err(|e| format!("版本 JSON 解析失败：{e}"))?;
    if version.id.is_empty() {
        version.id = id.to_string();
    }
    if version.client_jar_id.is_none() {
        version.client_jar_id = Some(version.id.clone());
    }
    if let Some(parent_id) = version.inherits_from.clone() {
        let parent = load_version(ctx, &parent_id, depth + 1)?;
        version = merge_child(parent, version);
    }
    Ok(version)
}

/// Mojang 的 rules 只认 windows / osx / linux 三个 os.name。以前这里硬编码 windows：
/// 桌面端没错，但安卓的 JVM 把 os.name 报成 Linux，只有 linux allow 规则的库会被判掉，
/// classpath 直接少一截，报出来的错像是「游戏坏了」而不是「我们算错了规则」。
fn host_os_name() -> &'static str {
    match std::env::consts::OS {
        "android" => "linux",
        "macos" => "osx",
        other => other,
    }
}

/// 规则里的 `os.arch` 只有 `x86_64` 这一个值，含义是「要 64 位」。
fn host_arch_token() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "x86_64"
    } else {
        "x86"
    }
}

fn rule_matches(rule: &Rule, features: &HashMap<String, bool>) -> bool {
    if let Some(os) = &rule.os {
        if let Some(name) = &os.name {
            if name != host_os_name() {
                return false;
            }
        }
        if let Some(arch) = &os.arch {
            if arch != host_arch_token() {
                return false;
            }
        }
    }
    if let Some(required) = &rule.features {
        for (key, value) in required {
            if features.get(key).copied().unwrap_or(false) != *value {
                return false;
            }
        }
    }
    true
}

fn rules_allow(rules: &Option<Vec<Rule>>, features: &HashMap<String, bool>) -> bool {
    let Some(rules) = rules else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if rule_matches(rule, features) {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

fn collect_args(items: &[Value], features: &HashMap<String, bool>) -> Vec<String> {
    let mut result = Vec::new();
    for item in items {
        if let Some(value) = item.as_str() {
            result.push(value.to_string());
            continue;
        }
        let rules = item.get("rules").and_then(|value| value.as_array());
        let allowed = match rules {
            None => true,
            Some(rules) => {
                let mut allowed = false;
                for rule in rules {
                    let action = rule
                        .get("action")
                        .and_then(|value| value.as_str())
                        .unwrap_or("allow");
                    let matches = rule
                        .get("os")
                        .and_then(|os| os.get("name"))
                        .and_then(|value| value.as_str())
                        .map(|name| name == host_os_name())
                        .unwrap_or(true)
                        && rule
                            .get("features")
                            .and_then(|value| value.as_object())
                            .map(|required| {
                                required.iter().all(|(key, value)| {
                                    features.get(key).copied().unwrap_or(false)
                                        == value.as_bool().unwrap_or(false)
                                })
                            })
                            .unwrap_or(true);
                    if matches {
                        allowed = action == "allow";
                    }
                }
                allowed
            }
        };
        if !allowed {
            continue;
        }
        if let Some(value) = item.get("value") {
            if let Some(text) = value.as_str() {
                result.push(text.to_string());
            } else if let Some(values) = value.as_array() {
                for text in values {
                    if let Some(text) = text.as_str() {
                        result.push(text.to_string());
                    }
                }
            }
        }
    }
    result
}

pub(crate) fn maven_path(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let group = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let classifier = parts.get(3).filter(|value| !value.is_empty());
    let file = match classifier {
        Some(classifier) => format!("{artifact}-{version}-{classifier}.jar"),
        None => format!("{artifact}-{version}.jar"),
    };
    Some(format!("{group}/{artifact}/{version}/{file}"))
}

fn library_artifact(library: &Library, classifier: Option<&str>) -> Option<Artifact> {
    if let Some(downloads) = &library.downloads {
        if let Some(classifier) = classifier {
            if let Some(artifact) = downloads
                .classifiers
                .as_ref()
                .and_then(|values| values.get(classifier))
            {
                return Some(artifact.clone());
            }
        } else if let Some(artifact) = &downloads.artifact {
            return Some(artifact.clone());
        }
    }
    let path = match classifier {
        Some(classifier) => maven_path(&format!("{}:{}", library.name, classifier))?,
        None => maven_path(&library.name)?,
    };
    let base = library
        .url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://libraries.minecraft.net/".into());
    Some(Artifact {
        url: format!("{}{}", base.trim_end_matches('/'), format!("/{path}")),
        path: Some(path),
        sha1: None,
        size: None,
    })
}

fn native_classifier(library: &Library) -> Option<String> {
    native_classifier_at(library, "windows")
}

/// `${arch}` 在桌面是 64，armv7 的安卓机是 32——写死 64 会让 32 位机器去找
/// 一个根本不存在的 `natives-macos64` 之类分类器。
fn native_classifier_at(library: &Library, os_key: &str) -> Option<String> {
    let template = library.natives.as_ref()?.get(os_key)?;
    let arch = if cfg!(target_pointer_width = "64") {
        "64"
    } else {
        "32"
    };
    Some(template.replace("${arch}", arch))
}

fn resolve_existing(ctx: &LaunchContext, relative: &str) -> Option<PathBuf> {
    let instance = ctx.libraries_root.join(relative);
    if instance.exists() {
        return Some(instance);
    }
    if let Some(shared) = &ctx.shared_root {
        let path = shared.join("libraries").join(relative);
        if path.exists() {
            return Some(path);
        }
    }
    None
}

/// 原版安装还缺哪些库。用与 `plan_android`、桌面 classpath 完全相同的
/// `rules_allow` + `library_artifact` 过一遍，所以装出来的集合就是启动计划会去看的那批，
/// 不会装进一堆计划根本不读的 jar。
///
/// 只列 artifact、不列 natives：安卓上拿得到的只有 glibc 版 `.so`，bionic 在 ELF 类别
/// 这一步就拒（实测 `is 64-bit instead of 32-bit`），下下来纯属占手机存储，
/// 缺它们由 `missing_natives` 那条说明兜着。
pub(crate) fn vanilla_library_items(
    json_text: &str,
    libraries_root: &Path,
) -> Result<Vec<DownloadItem>, String> {
    let parsed: VersionJson = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let features: HashMap<String, bool> = HashMap::new();
    let mut items = Vec::new();
    for library in parsed.libraries.clone().unwrap_or_default() {
        if !rules_allow(&library.rules, &features) {
            continue;
        }
        let Some(artifact) = library_artifact(&library, None) else {
            continue;
        };
        let Some(relative) = artifact.path.clone().or_else(|| maven_path(&library.name)) else {
            return Err(format!("无法解析库路径：{}", library.name));
        };
        let target = libraries_root.join(&relative);
        if target.exists() {
            continue;
        }
        items.push(DownloadItem {
            url: artifact.url,
            path: target,
            sha1: artifact.sha1,
            size: artifact.size.unwrap_or(0),
        });
    }
    Ok(items)
}

fn existing_version_file(ctx: &LaunchContext, id: &str, name: &str) -> Option<PathBuf> {
    let instance = ctx.game_dir.join("versions").join(id).join(name);
    if instance.exists() {
        return Some(instance);
    }
    if let Some(shared) = &ctx.shared_root {
        let path = shared.join("versions").join(id).join(name);
        if path.exists() {
            return Some(path);
        }
    }
    None
}

/// 把官方 URL 映射到自定义镜像（BMCLAPI 兼容布局）上的路径。
/// 返回 None 表示该 URL 在镜像上没有对应路径，调用方应只用官方。
pub(crate) fn mirror_url_at(base: &str, original: &str, version_id: &str) -> Option<String> {
    let base = base.trim_end_matches('/');
    let url = reqwest::Url::parse(original).ok()?;
    let host = url.host_str()?;
    let path = url.path();
    let mapped = match host {
        // 版本清单 / 版本 JSON / asset index：piston-meta → /mc/game、/v1/packages
        "piston-meta.mojang.com" | "launchermeta.mojang.com" => {
            Some(format!("{base}{path}"))
        }
        // client jar 等：piston-data /v1/objects/{hash}/client.jar
        "piston-data.mojang.com" => Some(format!("{base}{path}")),
        // assets：/assets/{2}/{hash}
        "resources.download.minecraft.net" => {
            let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            if parts.len() == 2 {
                Some(format!("{base}/assets/{}/{}", parts[0], parts[1]))
            } else {
                None
            }
        }
        // libraries 与 Forge：/maven/...（Forge 官方 URL 自带 /maven/ 前缀）
        "libraries.minecraft.net" => Some(format!("{base}/maven{path}")),
        // Fabric 的库和 installer jar 都在它自己的 maven 上，BMCLAPI 兼容镜像
        // 把它并入 /maven/（实测重定向到教育网节点后 200，字节数一致）。
        "maven.fabricmc.net" => Some(format!("{base}/maven{path}")),
        "maven.minecraftforge.net" => Some(format!("{base}{path}")),
        // NeoForge：镜像布局去掉 /releases 前缀，补 /maven/
        "maven.neoforged.net" => Some(format!(
            "{base}/maven{}",
            path.trim_start_matches("/releases")
        )),
        _ => None,
    };
    let _ = version_id;
    mapped
}

pub(crate) fn mirror_url(original: &str, version_id: &str) -> Option<String> {
    let url = reqwest::Url::parse(original).ok()?;
    let host = url.host_str()?;
    let path = url.path();
    match host {
        "piston-meta.mojang.com" | "launchermeta.mojang.com" => {
            Some(format!("https://bmclapi2.bangbang93.com{path}"))
        }
        "piston-data.mojang.com" => {
            if path.ends_with("/client.jar") {
                Some(format!(
                    "https://bmclapi2.bangbang93.com/version/{version_id}/client"
                ))
            } else {
                Some(format!("https://bmclapi2.bangbang93.com{path}"))
            }
        }
        "resources.download.minecraft.net" => {
            let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            if parts.len() == 2 {
                Some(format!(
                    "https://bmclapi2.bangbang93.com/assets/{}/{}",
                    parts[0], parts[1]
                ))
            } else {
                None
            }
        }
        "libraries.minecraft.net" => Some(format!("https://bmclapi2.bangbang93.com/maven{path}")),
        "maven.fabricmc.net" => Some(format!("https://bmclapi2.bangbang93.com/maven{path}")),
        // BMCLAPI also mirrors the Forge/NeoForge maven repositories (verified
        // by redirect to their mirror nodes). NeoForge lives under the
        // repository's /releases/ prefix, which BMCLAPI drops when proxying.
        "maven.minecraftforge.net" => {
            Some(format!("https://bmclapi2.bangbang93.com/maven{path}"))
        }
        "maven.neoforged.net" => Some(format!(
            "https://bmclapi2.bangbang93.com/maven{}",
            path.trim_start_matches("/releases")
        )),
        _ => None,
    }
}

pub(crate) fn candidates(url: &str, source: &str, version_id: &str) -> Vec<String> {
    // custom:<base>：自定义镜像（BMCLAPI 兼容布局）优先，官方兜底。
    if let Some(base) = source.strip_prefix("custom:") {
        if !base.trim().is_empty() {
            return match mirror_url_at(base.trim(), url, version_id) {
                Some(mirror) => vec![mirror, url.to_string()],
                None => vec![url.to_string()],
            };
        }
    }
    let mirror = mirror_url(url, version_id);
    match source {
        "bmclapi" => mirror
            .map(|mirror| vec![mirror, url.to_string()])
            .unwrap_or_else(|| vec![url.to_string()]),
        "auto" => mirror
            .map(|mirror| vec![url.to_string(), mirror])
            .unwrap_or_else(|| vec![url.to_string()]),
        _ => vec![url.to_string()],
    }
}

/// Probe both download sources and return the effective one for `auto`.
/// Result is cached for 10 minutes so a launch only pays for one probe.
pub(crate) async fn resolve_download_source(
    client: &reqwest::Client,
    setting: &str,
) -> String {
    match setting {
        "bmclapi" => return "bmclapi".into(),
        "official" => return "official".into(),
        other => {
            if other.starts_with("custom:") {
                return other.to_string();
            }
        }
    }
    static CACHE: std::sync::OnceLock<Mutex<Option<(std::time::Instant, String)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, source)) = cache.lock().ok().and_then(|guard| guard.clone()) {
        if at.elapsed() < std::time::Duration::from_secs(600) {
            return source;
        }
    }
    let official_probe = probe_source(
        client,
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
    );
    let mirror_probe = probe_source(
        client,
        "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
    );
    let (official, mirror) = futures::join!(official_probe, mirror_probe);
    let source = pick_download_source(official, mirror);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((std::time::Instant::now(), source.clone()));
    }
    source
}

async fn probe_source(client: &reqwest::Client, url: &str) -> Option<std::time::Duration> {
    let start = std::time::Instant::now();
    let response = client
        .get(url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    Some(start.elapsed())
}

/// Prefer whichever source answered (and answered faster); fall back to the
/// official endpoint when both fail.
fn pick_download_source(
    official: Option<std::time::Duration>,
    mirror: Option<std::time::Duration>,
) -> String {
    match (official, mirror) {
        (Some(a), Some(b)) => {
            if b < a {
                "bmclapi".into()
            } else {
                "official".into()
            }
        }
        (Some(_), None) => "official".into(),
        (None, Some(_)) => "bmclapi".into(),
        (None, None) => "official".into(),
    }
}

/// 单候选 URL 的流式下载结果：Terminal 表示该 URL 不值得重试（4xx），
/// Retryable 表示网络/校验类瞬时错误。
enum DownloadFail {
    Terminal(String),
    Retryable(String),
}

impl From<std::io::Error> for DownloadFail {
    fn from(error: std::io::Error) -> Self {
        DownloadFail::Retryable(error.to_string())
    }
}

/// 原生管线单 URL 下载：流式写 `.aurora.part` + 边写边算 SHA-1，
/// 4xx 终止、5xx/网络/校验错误重试（3 次，线性退避）。
/// 与 write_atomic 同名约定，rename 前文件不可见，无半成品落盘。
async fn download_streaming(
    client: &reqwest::Client,
    url: &str,
    item: &DownloadItem,
) -> Result<(), String> {
    let mut last_error = String::new();
    for attempt in 1..=3 {
        if attempt > 1 {
            tokio::time::sleep(std::time::Duration::from_millis(600 * attempt as u64)).await;
        }
        match try_download_stream(client, url, item).await {
            Ok(()) => return Ok(()),
            Err(DownloadFail::Terminal(message)) => return Err(message),
            Err(DownloadFail::Retryable(message)) => last_error = message,
        }
    }
    Err(last_error)
}

/// 下载中的临时文件名。必须保留原始后缀：`with_extension` 会把 `bin/java.exe`
/// 和 `bin/java.dll` 都映射成 `bin/java.aurora.part`，并行下载时先完成的一方
/// rename 走临时文件，另一方就报 os error 2（内置运行时清单里正好有这 5 对同名文件）。
fn part_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    target.with_file_name(format!("{name}.aurora.part"))
}

async fn try_download_stream(
    client: &reqwest::Client,
    url: &str,
    item: &DownloadItem,
) -> Result<(), DownloadFail> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| DownloadFail::Retryable(error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let message = format!("HTTP {}", status.as_u16());
        return Err(if (400..500).contains(&status.as_u16()) {
            DownloadFail::Terminal(message)
        } else {
            DownloadFail::Retryable(message)
        });
    }
    let part = part_path(&item.path);
    if let Some(parent) = item.path.parent() {
        fs::create_dir_all(parent).map_err(DownloadFail::from)?;
    }
    let mut file = File::create(&part).map_err(|error| {
        DownloadFail::Retryable(format!("写入失败：{error}"))
    })?;
    let mut hasher = Sha1::new();
    let mut downloaded: u64 = 0;
    let mut response = response;
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|error| DownloadFail::Retryable(error.to_string()))?;
        let Some(chunk) = chunk else { break };
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        file.write_all(&chunk).map_err(|error| {
            DownloadFail::Retryable(format!("写入失败：{error}"))
        })?;
    }
    drop(file);
    if item.size > 0 && downloaded != item.size {
        let _ = fs::remove_file(&part);
        return Err(DownloadFail::Retryable("文件大小校验失败".into()));
    }
    if let Some(expected) = &item.sha1 {
        let actual = hex::encode(hasher.finalize());
        if actual != expected.to_lowercase() {
            let _ = fs::remove_file(&part);
            return Err(DownloadFail::Retryable("SHA-1 校验失败".into()));
        }
    }
    fs::rename(&part, &item.path)
        .map_err(|error| DownloadFail::Terminal(format!("写入失败：{error}")))?;
    Ok(())
}

async fn download_one(
    client: &reqwest::Client,
    item: &DownloadItem,
    source: &str,
    version_id: &str,
    pipeline: Pipeline,
) -> Result<bool, String> {
    if item.path.exists() {
        if item.size > 0 {
            if let Ok(meta) = fs::metadata(&item.path) {
                if meta.len() == item.size {
                    return Ok(false);
                }
            }
        } else if item.sha1.is_none() {
            return Ok(false);
        }
    }
    let urls = candidates(&item.url, source, version_id);
    let mut last_error = String::new();
    match pipeline {
        // 原生管线：每候选 URL 独立重试 + 流式校验；候选仍按顺序兜底
        //（镜像 404 立即切官方，不浪费时间重试坏 URL）。
        Pipeline::Native => {
            for url in urls {
                match download_streaming(client, &url, item).await {
                    Ok(()) => return Ok(true),
                    Err(error) => last_error = error,
                }
            }
        }
        // 兼容管线：0.6.9 及之前的旧逻辑——整块缓冲、每候选一次尝试。
        Pipeline::Compat => {
            for url in urls {
                match client.get(&url).send().await {
                    Ok(response) => {
                        if !response.status().is_success() {
                            last_error = format!("HTTP {}", response.status().as_u16());
                            continue;
                        }
                        let bytes = match response.bytes().await {
                            Ok(bytes) => bytes,
                            Err(error) => {
                                last_error = error.to_string();
                                continue;
                            }
                        };
                        if item.size > 0 && bytes.len() as u64 != item.size {
                            last_error = "文件大小校验失败".into();
                            continue;
                        }
                        if let Some(expected) = &item.sha1 {
                            let actual = hex::encode(Sha1::digest(&bytes));
                            if actual != expected.to_lowercase() {
                                last_error = "SHA-1 校验失败".into();
                                continue;
                            }
                        }
                        if let Some(parent) = item.path.parent() {
                            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        }
                        write_atomic(&item.path, &bytes)?;
                        return Ok(true);
                    }
                    Err(error) => {
                        last_error = error.to_string();
                    }
                }
            }
        }
    }
    Err(format!(
        "下载失败：{}（{}）",
        item.path.display(),
        last_error
    ))
}

pub(crate) async fn download_all(
    client: &reqwest::Client,
    items: Vec<DownloadItem>,
    source: &str,
    version_id: &str,
    pipeline: Pipeline,
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), String> {
    let total = items.len();
    if total == 0 {
        return Ok(());
    }
    // 原生管线并发翻倍/提三倍（官方源文件小、数量多，瓶颈在请求数）；
    // 兼容管线保持旧值。bmclapi 有节点限流，适度提升。
    let concurrency = match pipeline {
        Pipeline::Native => {
            if source == "bmclapi" {
                6
            } else {
                16
            }
        }
        Pipeline::Compat => {
            if source == "bmclapi" {
                2
            } else {
                8
            }
        }
    };
    let done = Arc::new(AtomicUsize::new(0));
    report(&format!("需要检查/下载 {total} 个文件"));
    let results = stream::iter(items.into_iter().map(|item| {
        let client = client.clone();
        let done = done.clone();
        let source = source.to_string();
        let version_id = version_id.to_string();
        async move {
            let result = download_one(&client, &item, &source, &version_id, pipeline).await;
            let current = done.fetch_add(1, Ordering::Relaxed) + 1;
            if current % 25 == 0 || current == total {
                report(&format!("下载进度 {current}/{total}"));
            }
            result
        }
    }))
    .buffer_unordered(concurrency)
    .collect::<Vec<Result<bool, String>>>()
    .await;
    for result in results {
        result?;
    }
    Ok(())
}

fn extract_natives(
    archive_path: &Path,
    natives_dir: &Path,
    exclude: &[String],
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("natives 压缩包打开失败：{e}"))?;
    fs::create_dir_all(natives_dir).map_err(|e| e.to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let name = entry.name().to_string();
        if name.ends_with('/') {
            continue;
        }
        if exclude
            .iter()
            .any(|prefix| name.starts_with(prefix.trim_start_matches('/')))
        {
            continue;
        }
        let Some(file_name) = safe_filename(&name) else {
            continue;
        };
        let target = natives_dir.join(file_name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = File::create(&target).map_err(|e| e.to_string())?;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = entry.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|e| e.to_string())?;
        }
    }
    report(&format!("已解压 natives 到 {}", natives_dir.display()));
    Ok(())
}

pub(crate) fn java_major(path: &Path) -> Option<u32> {
    let mut command = Command::new(path);
    command.arg("-version");
    hide_console(&mut command);
    let output = command.output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let start = text.find("version \"")? + "version \"".len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    let version = &rest[..end];
    let mut parts = version.split('.');
    let first = parts.next()?;
    if first == "1" {
        parts.next()?.parse().ok()
    } else {
        first.parse().ok()
    }
}

fn collect_java_candidates(preferred: Option<&str>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        if path.exists() && !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    if let Some(preferred) = preferred {
        push(PathBuf::from(preferred));
    }
    if let Ok(home) = std::env::var("JAVA_HOME") {
        push(PathBuf::from(home).join("bin").join("java.exe"));
    }
    let mut roots = vec![
        PathBuf::from("C:\\Program Files\\Java"),
        PathBuf::from("C:\\Program Files\\Eclipse Adoptium"),
        PathBuf::from("C:\\Program Files\\Microsoft"),
        PathBuf::from("C:\\Program Files\\BellSoft"),
    ];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Programs").join("Java"));
    }
    for root in roots {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let java = entry.path().join("bin").join("java.exe");
                push(java);
            }
        }
    }
    candidates.push(PathBuf::from("java"));
    candidates
}

/// 候选 Java 探测缓存（5 分钟 TTL）：旧实现每次启动都串行 spawn 每个
/// 候选的 `java -version`，多 JDK 机器上白白花 1–3 秒；现并发探测且
/// 进程内缓存，命中后零开销。
fn probe_java_map(candidates: &[PathBuf]) -> HashMap<PathBuf, Option<u32>> {
    static CACHE: std::sync::OnceLock<
        Mutex<Option<(std::time::Instant, HashMap<PathBuf, Option<u32>>)>>,
    > = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut missing: Vec<PathBuf> = Vec::new();
    {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, map)) = guard.as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(300) {
                for candidate in candidates {
                    if !map.contains_key(candidate) {
                        missing.push(candidate.clone());
                    }
                }
            } else {
                missing.extend(candidates.iter().cloned());
            }
        } else {
            missing.extend(candidates.iter().cloned());
        }
    }
    if !missing.is_empty() {
        // 候选数量有限（个位数到十几），scoped 线程并发 spawn 探测。
        let results: Vec<(PathBuf, Option<u32>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = missing
                .iter()
                .map(|path| {
                    let path = path.clone();
                    scope.spawn(move || (path.clone(), java_major(&path)))
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        });
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let expired = match guard.as_ref() {
            Some((at, _)) => at.elapsed() >= std::time::Duration::from_secs(300),
            None => true,
        };
        if expired {
            *guard = Some((std::time::Instant::now(), HashMap::new()));
        }
        let map = &mut guard.as_mut().unwrap().1;
        for (path, major) in results {
            map.entry(path).or_insert(major);
        }
    }
    let guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let empty = HashMap::new();
    let map = guard
        .as_ref()
        .map(|(_, map)| map)
        .unwrap_or(&empty);
    candidates
        .iter()
        .map(|candidate| (candidate.clone(), map.get(candidate).copied().flatten()))
        .collect()
}

pub(crate) fn find_java(preferred: Option<&str>, required: u32) -> Result<PathBuf, String> {
    let candidates = collect_java_candidates(preferred);
    let probed = probe_java_map(&candidates);
    let mut detected: Vec<(u32, PathBuf)> = Vec::new();
    for candidate in candidates {
        if let Some(Some(major)) = probed.get(&candidate) {
            detected.push((*major, candidate));
        }
    }
    if detected.is_empty() {
        return Err("没有找到可用的 Java，请安装 Java 17/21 或在实例中指定 java.exe".into());
    }
    if let Some(preferred) = preferred {
        let preferred = PathBuf::from(preferred);
        if let Some((major, path)) = detected.iter().find(|(_, path)| {
            path == &preferred || path.to_string_lossy() == preferred.to_string_lossy()
        }) {
            if *major >= required {
                return Ok(path.clone());
            }
        }
    }
    if let Some((_, path)) = detected.iter().find(|(major, _)| *major == required) {
        return Ok(path.clone());
    }
    let mut higher: Vec<&(u32, PathBuf)> = detected
        .iter()
        .filter(|(major, _)| *major > required)
        .collect();
    higher.sort_by_key(|(major, _)| *major);
    if let Some((_, path)) = higher.first() {
        return Ok(path.clone());
    }
    let listed = detected
        .iter()
        .map(|(major, path)| format!("Java {major} ({})", path.display()))
        .collect::<Vec<_>>()
        .join("；");
    Err(format!(
        "需要 Java {required} 或更高版本，但只找到：{listed}"
    ))
}

fn replace_placeholders(value: &str, map: &HashMap<&str, String>) -> String {
    let mut result = value.to_string();
    for (key, replacement) in map {
        result = result.replace(&format!("${{{key}}}"), replacement);
    }
    result
}

fn build_classpath(client_jar: Option<&Path>, libraries: &[PathBuf]) -> String {
    let mut entries = Vec::new();
    if let Some(jar) = client_jar {
        entries.push(jar.display().to_string());
    }
    for library in libraries {
        entries.push(library.display().to_string());
    }
    entries.join(";")
}

/// 继承型版本 JSON（inheritsFrom，即各加载器安装器生成）是否需要把原版
/// client jar 放上 classpath。分加载器处理：
///
/// - Forge/NeoForge/Cleanroom：不放。BootstrapLauncher/modlauncher 用
///   模块层自己装配客户端（SRG 化 client 不在 libraries 里，由 installer
///   的 patch 体系在运行时生成）；原版 jar 若在 classpath 上会被它们
///   提升为自动模块 `_1._20._1`，与生成的 `minecraft` 模块导出同样的包，
///   触发 ResolutionException。这些启动器按 mainClass 特征识别。
/// - Fabric/LegacyFabric（Knot）：必须放。Knot 没有自装配逻辑，游戏定位
///   靠扫描 classpath 找原版 jar，缺了直接抛 “Minecraft game provider
///   couldn't locate the game”。（v0.6.x 曾误把 Fabric 一并按 Forge 处理，
///   导致所有 Fabric 实例启动崩溃。）
/// - Launchwrapper 系（老 Forge ≤1.12、LiteLoader）与 OptiFine（原版
///   mainClass + tweakClass）：也必须放，安装器生成的 JSON 不含原版 jar。
/// - 原版（无 inheritsFrom）显式放上 client jar；未知继承型默认放——
///   找不到游戏（couldn't locate the game）比模块冲突更致命。
fn json_provides_client(version: &VersionJson) -> bool {
    if version.inherits_from.is_none() {
        // 原版 JSON 需要 client jar；防御：若其 libraries 已引用
        // net.minecraft:client（未来格式变化），也不重复放。
        return !version
            .libraries
            .iter()
            .flatten()
            .any(|library| library.name.starts_with("net.minecraft:client"));
    }
    // 继承型只有 forge 系自装配启动器不放原版 jar；Knot/Launchwrapper/
    // OptiFine 等都依赖 classpath 上的原版 jar 才能定位游戏。
    let main_class = version
        .main_class
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    const SELF_ASSEMBLING: [&str; 5] = [
        "net.minecraftforge",
        "net.neoforged",
        "cpw.mods.modlauncher",
        "bootstraplauncher",
        "cleanroom",
    ];
    !SELF_ASSEMBLING.iter().any(|marker| main_class.contains(marker))
}

fn authlib_args(authlib: Option<&crate::yggdrasil::LaunchAuthlib>) -> Vec<String> {
    let Some(authlib) = authlib else {
        return Vec::new();
    };
    let mut args = vec![format!(
        "-javaagent:{}={}",
        authlib.jar.display(),
        authlib.server
    )];
    if !authlib.prefetched.is_empty() {
        args.push(format!(
            "-Dauthlibinjector.yggdrasil.prefetched={}",
            authlib.prefetched
        ));
    }
    args
}

/// GC 优化预设（HMCL 社区长期验证的 MC 调优集合，含 fml 证书容忍
/// flags，修复著名的老 Forge 警告）。ZGC 在 Windows 需 JDK 15+，
/// 21+ 追加 ZGenerational，不满足时回退 G1。返回 None 表示不注入。
/// 堆参数：-Xmx 按实例内存设置；-Xms = Xmx/2 夹在 512..2048，
/// 固定初始堆减少启动期堆扩容（仅 native 管线 + JVM 优化开启时注入）。
fn heap_args(memory_mb: u32) -> Vec<String> {
    let heap = memory_mb.max(512);
    vec![format!("-Xmx{heap}M"), format!("-Xms{}M", (heap / 2).clamp(512, 2048))]
}

pub(crate) fn gc_preset_args(gc: &str, java_major: u32) -> Option<Vec<String>> {
    let common: Vec<String> = vec![
        "-XX:-OmitStackTraceInFastThrow".into(),
        "-Dfml.ignoreInvalidMinecraftCertificates=true".into(),
        "-Dfml.ignorePatchDiscrepancies=true".into(),
    ];
    match gc {
        "g1" => {
            let mut flags = vec![
                // G1NewSizePercent/G1ReservePercent 是实验选项，解锁开关必须
                // 在其之前（冒烟实测 JVM 拒绝启动：The unlock option must
                // precede）。
                "-XX:+UnlockExperimentalVMOptions".into(),
                "-XX:+UseG1GC".into(),
                "-XX:-UseAdaptiveSizePolicy".into(),
                "-XX:G1NewSizePercent=20".into(),
                "-XX:G1ReservePercent=20".into(),
                "-XX:MaxGCPauseMillis=50".into(),
                // 启动与内存调优：16M 大区减少 Forge 大对象跨区；引用并行
                // 处理缩短 Full GC 触发时的停顿；字符串去重省内存；
                // metaspace 预分配避免 Forge 巨量类加载反复扩容；禁用
                // System.gc() 显式调用（模组启动期常触发拖慢）。
                "-XX:G1HeapRegionSize=16M".into(),
                "-XX:+ParallelRefProcEnabled".into(),
                "-XX:+UseStringDeduplication".into(),
                "-XX:MetaspaceSize=256M".into(),
                "-XX:+DisableExplicitGC".into(),
            ];
            flags.extend(common);
            Some(flags)
        }
        "zgc" => {
            if java_major < 15 {
                return gc_preset_args("g1", java_major);
            }
            let mut flags = vec!["-XX:+UseZGC".into()];
            if java_major >= 21 {
                flags.push("-XX:+ZGenerational".into());
            }
            // metaspace 预分配与 G1 同理；UseStringDeduplication 是 G1
            // 特性，ZGC 下不注入。
            flags.push("-XX:MetaspaceSize=256M".into());
            flags.extend(common);
            Some(flags)
        }
        _ => None,
    }
}

/// 已存在的 asset index 解析；不存在返回 None（调用方按旧行为兜底）。
fn parse_asset_index_if_exists(path: &Path) -> Result<Option<AssetObjects>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("资源索引解析失败：{e}"))
}

/// 从索引对象生成缺失的资源下载清单（已存在的按哈希路径跳过）。
fn build_asset_items(parsed: &AssetObjects, assets_root: &Path) -> Vec<DownloadItem> {
    let mut items = Vec::new();
    for (name, object) in &parsed.objects {
        if object.hash.len() < 2 {
            continue;
        }
        let relative = format!("objects/{}/{}", &object.hash[..2], object.hash);
        let target = assets_root.join(&relative);
        if target.exists() {
            continue;
        }
        items.push(DownloadItem {
            url: format!(
                "https://resources.download.minecraft.net/{}/{}",
                &object.hash[..2],
                object.hash
            ),
            path: target,
            sha1: Some(object.hash.clone()),
            size: object.size,
        });
        let _ = name;
    }
    items
}

/// 安卓进程内启动前的资源索引预取。MC 只读本地 `<assets>/indexes/<id>.json`，缺了就在
/// `Bootstrap` 里崩掉，报的是「Unable to download assets」这种看不出根因的话；索引只有
/// 1–3 MB，先取回来，剩下的资源对象这一版仍交给游戏自己。
///
/// 放在起 JVM 之前、而不是写进 `AndroidPlan`：计划是「一个字节都不下载」的只读快照，
/// 而且排队之后再去下载就赶不上 Surface 线程上的 `main`。
pub(crate) async fn prefetch_asset_index(
    ctx: &LaunchContext,
    client: &reqwest::Client,
) -> Result<String, String> {
    let version = load_version(ctx, &ctx.version_id, 0)?;
    let index = version
        .asset_index
        .as_ref()
        .ok_or_else(|| "版本 JSON 没有 assetIndex 段".to_string())?;
    let target = ctx
        .assets_root
        .join("indexes")
        .join(format!("{}.json", index.id));
    if target.exists() {
        return Ok(format!("资源索引 {} 已在本地", index.id));
    }
    let bytes = crate::loaders::fetch_first(
        client,
        &candidates(&index.url, &ctx.download_source, &ctx.version_id),
    )
    .await
    .map_err(|e| format!("取资源索引 {} 失败：{e}", index.id))?;
    if let Some(expected) = &index.sha1 {
        let actual = hex::encode(Sha1::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "资源索引 {} 校验失败（期望 {expected}，实际 {actual}）",
                index.id
            ));
        }
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("建 indexes 目录失败：{e}"))?;
    }
    std::fs::write(&target, &bytes).map_err(|e| format!("写 {} 失败：{e}", target.display()))?;
    Ok(format!(
        "资源索引 {} 已下载 {} B → {}",
        index.id,
        bytes.len(),
        target.display()
    ))
}

/// 安卓进程内启动前的资源对象预取。上一版把对象留给「游戏自己」，test18 证明这条路在安卓上
/// 是死的：MC 26.x 的 `LinkFS` 把 `<assets>/objects/xx/<sha1>` 直接挂成虚拟文件树，它只读不下载，
/// 缺哪一颗就在 `CubemapTextureProvider.prepareState` 那里抛
/// `NoSuchFileException: …/assets/objects/47/479543f53a23f5efc73f0e5791fc21611a90095b`
/// ——窗口、Vulkan 后端、swapchain 都已经建好，死在第一次资源重载。
/// 索引 36 是 5404 个对象 / 485,408,223 B（`minecraft/sounds` 一家占 366 MiB），
/// 所以只补真缺的，每颗按 sha1 验，下不动也照样放行，让游戏的报错告诉我们缺哪一颗。
pub(crate) async fn prefetch_asset_objects(
    ctx: &LaunchContext,
    client: &reqwest::Client,
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<String, String> {
    let version = load_version(ctx, &ctx.version_id, 0)?;
    let index = version
        .asset_index
        .as_ref()
        .ok_or_else(|| "版本 JSON 没有 assetIndex 段".to_string())?;
    let index_path = ctx
        .assets_root
        .join("indexes")
        .join(format!("{}.json", index.id));
    let parsed = parse_asset_index_if_exists(&index_path)?
        .ok_or_else(|| format!("本地没有资源索引 {}", index.id))?;
    let items = build_asset_items(&parsed, &ctx.assets_root);
    if items.is_empty() {
        return Ok(format!("资源对象已齐（索引 {}）", index.id));
    }
    let total_bytes: u64 = items.iter().map(|item| item.size).sum();
    let total_files = items.len();
    report(&format!(
        "资源对象缺 {} 个 / {} B，开始下载",
        total_files, total_bytes
    ));
    download_all(
        client,
        items,
        &ctx.download_source,
        &ctx.version_id,
        Pipeline::Native,
        report,
    )
    .await?;
    Ok(format!(
        "资源对象补齐 {} 个（{} B）",
        total_files, total_bytes
    ))
}

/// 安卓进程内启动前的「补库」：把合并后版本 JSON 里 rules 放行、磁盘上却没有的库（含原版
/// client jar）按 `prepare` 同一套下载机器取回来。
///
/// 为什么安卓要单独走这一条：桌面端的补齐在 `prepare` 里，而 `prepare` 一上来就是
/// `find_java` + 内置运行时，在 APK 里必死，所以进程内路径整个绕开了它。偏偏装加载器时也没人
/// 补：`install_inner` 走 `ensure_vanilla`（只写清单 + client jar），Android 上
/// `install_fabric_profile` 只下 profile 自己的 7 个库，原版那 67 个（LWJGL、gson、jna…）
/// 一个都没落盘。真机回执是「jar 8 条（缺 67）」。
///
/// 只补**主 artifact**，不碰带分类器的 natives jar：安卓的实体库来自
/// `prefetch_android_natives` 那颗 bionic 组件包，jar 里那几颗是 glibc 的，解出来只会顶掉对的。
pub(crate) async fn prefetch_missing_libraries(
    ctx: &LaunchContext,
    client: &reqwest::Client,
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<String, String> {
    let version = load_version(ctx, &ctx.version_id, 0)?;
    let features: HashMap<String, bool> = HashMap::new();
    let mut items: Vec<DownloadItem> = Vec::new();
    let client_jar_id = version
        .client_jar_id
        .clone()
        .unwrap_or_else(|| ctx.version_id.clone());
    if json_provides_client(&version)
        && existing_version_file(ctx, &client_jar_id, &format!("{client_jar_id}.jar")).is_none()
    {
        let artifact = version
            .downloads
            .as_ref()
            .and_then(|value| value.client.clone())
            .ok_or_else(|| "版本 JSON 没有 client jar 下载信息".to_string())?;
        items.push(DownloadItem {
            url: artifact.url,
            path: ctx
                .game_dir
                .join("versions")
                .join(&client_jar_id)
                .join(format!("{client_jar_id}.jar")),
            sha1: artifact.sha1,
            size: artifact.size.unwrap_or(0),
        });
    }
    for library in version.libraries.clone().unwrap_or_default() {
        if !rules_allow(&library.rules, &features) {
            continue;
        }
        let Some(artifact) = library_artifact(&library, None) else {
            continue;
        };
        // 坐标读不懂的库留给 plan_android 报错，这里不猜路径。
        let Some(relative) = artifact
            .path
            .clone()
            .or_else(|| maven_path(&library.name))
        else {
            continue;
        };
        if resolve_existing(ctx, &relative).is_some() {
            continue;
        }
        items.push(DownloadItem {
            url: artifact.url,
            path: ctx.libraries_root.join(&relative),
            sha1: artifact.sha1,
            size: artifact.size.unwrap_or(0),
        });
    }
    if items.is_empty() {
        return Ok("库已齐，不用补".to_string());
    }
    let total = items.len();
    let source = resolve_download_source(client, &ctx.download_source).await;
    download_all(
        client,
        items,
        &source,
        &ctx.version_id,
        Pipeline::Native,
        report,
    )
    .await?;
    Ok(format!("补齐 {total} 个文件（下载源 {source}）"))
}

/// classpath 里那颗 JNA jar 的版本号。坐标长这样：
/// `…/libraries/net/java/dev/jna/jna/5.19.1-mojang/jna-5.19.1-mojang.jar`。
/// Mojang 重打包时在版本号后挂 `-mojang`，Maven 上没这个坐标，取 `-` 前的主干。
pub(crate) fn jna_version_from_classpath(classpath: &[String]) -> Option<String> {
    const MARK: &str = "/net/java/dev/jna/jna/";
    for raw in classpath {
        let path = raw.replace('\\', "/");
        let Some(rest) = path.split_once(MARK).map(|(_, tail)| tail) else {
            continue;
        };
        let version = rest.split('/').next().unwrap_or_default();
        let base = version.split('-').next().unwrap_or_default();
        if base.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(base.to_string());
        }
    }
    None
}

/// JNA 官方 aar 的候选源。JNA 在 jar 里只发 glibc/darwin/windows 三形状的 `.so`，
/// Android 那份在 **aar** 的 `jni/<abi>/libjnidispatch.so` 里（bionic 链接），Maven 上两条路径都通。
pub(crate) fn jna_aar_candidates(version: &str) -> Vec<String> {
    let tail = format!("net/java/dev/jna/jna/{version}/jna-{version}.aar");
    [
        "https://maven.aliyun.com/repository/central/",
        "https://repo.huaweicloud.com/repository/maven/",
        "https://repo1.maven.org/maven2/",
    ]
    .into_iter()
    .map(|base| format!("{base}{tail}"))
    .collect()
}

/// 把 JNA 的 Android 原生层落到 natives 目录，供 `jna.boot.library.path` 指过去。
///
/// MC 26.4 的 `NativeLibrariesBootstrap.loadLibraries` 第一件正事就是无条件调 `loadJNA()`
/// （`com.sun.jna.Native.getLastError()`），任何 Throwable 都直接 CrashReport「Loading JNA」。
/// 版本 JSON 只给 jna 留了 glibc 分类器，JNA 于是从 jar 里抽出 `libc.so.6` 那份解到 tmp，
/// dlopen 报 `library "libc.so.6" not found`。这条路绕不过去，只能喂一颗 bionic 的。
pub(crate) async fn prefetch_jna_native(
    plan: &AndroidPlan,
    client: &reqwest::Client,
    abi_dir: &str,
) -> Result<String, String> {
    let target = Path::new(&plan.natives_dir).join("libjnidispatch.so");
    if target.is_file() {
        return Ok(format!("JNA 原生层已在本地：{}", target.display()));
    }
    let version = jna_version_from_classpath(&plan.classpath)
        .ok_or_else(|| "classpath 里没有 net.java.dev.jna:jna，不需要 JNA 原生层".to_string())?;
    let bytes = crate::loaders::fetch_first(client, &jna_aar_candidates(&version))
        .await
        .map_err(|error| format!("取 jna-{version}.aar 失败：{error}"))?;
    let entry = format!("jni/{abi_dir}/libjnidispatch.so");
    let mut archive = ZipArchive::new(std::io::Cursor::new(&bytes))
        .map_err(|error| format!("jna-{version}.aar 读成 zip 失败：{error}"))?;
    let mut found = archive
        .by_name(&entry)
        .map_err(|error| format!("jna-{version}.aar 里没有 {entry}：{error}"))?;
    let mut so = Vec::new();
    found
        .read_to_end(&mut so)
        .map_err(|error| format!("读 {entry} 失败：{error}"))?;
    if !so.starts_with(b"\x7fELF") {
        return Err(format!("{entry} 不是 ELF 文件（{} B）", so.len()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("建 natives 目录失败：{error}"))?;
    }
    fs::write(&target, &so).map_err(|error| format!("写 {} 失败：{error}", target.display()))?;
    Ok(format!(
        "JNA 原生层 {version}/{abi_dir} 已下载 {} B → {}",
        so.len(),
        target.display()
    ))
}

/// MC 26.4.1 要的四组实体库（OpenAL / FreeType / shaderc / SPIRV-Cross）及其传递依赖，
/// 打成 `aurora-natives-<abi>.zip`，由 `scripts/android-natives-pack.sh` 产出。
///
/// 两条源，顺序是量出来的（2027-01-01，测试机 ff56b154 / 5G，同一颗 6,449,513 B 的包）：
/// Gitee 仓库副本 4.756 s = 1,356,013 B/s；分发站跑满 120 s 只到 3,997,142 B = 33,309 B/s。
/// 本机直连也是同一比例（1,398,133 vs 38,222）。慢的不是 nginx——在 45 上回环自取同一个
/// URL 是 38,960,450 B/s——是境内的跨境链路。所以快源放前面，自家站留作兜底：它慢但只依赖
/// 我们自己。两颗 zip 已进仓（`server/distribution-site/download/runtimes/android/`，
/// sha256 与线上字节相同），Gitee raw 会 302 到 `raw.giteeusercontent.com`，reqwest 默认跟。
/// 换镜像不会把「镜像被换包」变成「装上坏包」：包内 `manifest.json` 逐颗 sha256，对不上就
/// 整包作废、继续试下一条。GitHub 上也有同一份（`raw.githubusercontent.com/xcqm12/…`，走中转
/// 取回 sha256 相同），但不进候选：这台机直连 `raw.githubusercontent.com` 是
/// `curl: (35) Recv failure: Connection was reset`，挂一条境内必死的源就是上一轮把超时
/// 伪装成「所有下载源都失败」的那个毛病。
///
/// 为什么不随 APK 装：这十四颗约 18 MiB，压在 APK 里每改一次界面都要重下整包；而且
/// `libz.so.1`、`libbz2.so.1.0` 这种带版本号尾巴的名字，安卓安装器解 APK 时只认
/// `lib*.so`，不保证落到 `/data/app/…/lib/<abi>/`。所以走「启动前按 manifest 校验后取到
/// 实例 natives 目录」这条，和 JNA 那颗官方 aar 完全同一做法。
pub(crate) fn android_natives_candidates(abi_dir: &str) -> Vec<String> {
    vec![
        format!("https://gitee.com/xcqmtd/aurora-launcher-android/raw/main/server/distribution-site/download/runtimes/android/aurora-natives-{abi_dir}.zip"),
        format!("https://aurora.qlm.org.cn/download/runtimes/android/aurora-natives-{abi_dir}.zip"),
    ]
}

/// 组件包里的清单。`name` 就是落位后的文件名（脚本里已经按 MC/LWJGL 期望的名字改过）。
#[derive(Deserialize, serde::Serialize)]
struct NativesManifest {
    abi: String,
    files: Vec<NativesFile>,
}

#[derive(Deserialize, serde::Serialize)]
struct NativesFile {
    name: String,
    size: u64,
    sha256: String,
}

/// manifest 落在 natives 目录里的名字。有它就说明上一轮已经逐颗校验过，可以直接看文件在不在，
/// 不必每次启动都重下 6 MiB。
fn natives_stamp_name(abi_dir: &str) -> String {
    format!(".aurora-natives-{abi_dir}.json")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = sha2::Sha256::new();
    Digest::update(&mut hasher, bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

/// `LWJGL 库属性 → 文件名`。属性名逐个从上游源码核过（`org/lwjgl/system/Configuration.java`）：
/// `LIBRARY_NAME`=`org.lwjgl.libname`、`OPENAL_LIBRARY_NAME`、`SPVC_LIBRARY_NAME`、
/// `FREETYPE_LIBRARY_NAME`、`SHADERC_LIBRARY_NAME`，外加
/// `SPIRV_TOOLS_LIBRARY_NAME`=`org.lwjgl.shaderc.spirv_tools.libname`。
///
/// 最后一条是这轮才补上的：桌面端 Mojang 那颗 `libshaderc.so` 有 9 MiB，因为它把 glslang 和
/// SPIRV-Tools 静态链在了一起，所以 `SPV$Functions` 在属性不设时会退回 `Shaderc::getLibrary()`
/// 去要地址。我们用的是 Termux 那套分开链接的成品（`libshaderc.so` 只有 124 KiB，只导
/// `shaderc_*`），不设属性就会在 `SPV` 那 55 个函数上原地炸掉。MC 26.4.1 确实引用了
/// `org.lwjgl.util.shaderc.SPV`（`GLSLang`/`SPVOptimizer` 没引用，所以那两颗不用管）。
///
/// **SDL 那颗故意不在表里**，而且实例 natives 目录里也不放 `libSDL3.so`：窗口层（S1）用的是
/// 随 APK 装的那颗，`SDLActivity` 早于游戏用 `System.loadLibrary("SDL3")` 把它装进了本进程，
/// JNI 方法（`nativeSetupJNI`、`nativeRunMain` 那 67 颗 `Java_org_libsdl_app_*`）也只登记在
/// 那一份上。LWJGL 的 `SDL.java:12` 是
/// `Library.loadNative(SDL.class, "org.lwjgl.sdl", Configuration.SDL_LIBRARY_NAME.get(
/// Platform.mapLibraryNameBundled("SDL3")), true)`：给了绝对路径、或者 `org.lwjgl.librarypath`
/// 目录里有同名文件，它就会再 dlopen 一份**新的 SDL3 实例**（bionic 只按 realpath 去重，
/// 实例目录那颗和 APK 装的那颗是两个 inode）。两份 SDL3 各有一套全局状态——MC 调
/// `SDL_CreateWindow` 的那份从没拿到 Surface 和 JavaVM，游戏必然起不来。所以这里既不下发
/// `org.lwjgl.sdl.libname`（真机 test9 打过 `Loading library: …/natives/26.4.1/libSDL3.so`，
/// 就是这个坑），也不往实例目录复制那颗文件，让 LWJGL 走到 `loadNativeFromSystem("libSDL3.so")`：
/// 按 soname 的 dlopen 走的是本进程命名空间的搜索路径，命中的正是 `System.loadLibrary` 已经
/// 装上的那一份，天然去重。
const LWJGL_LIB_PROPS: &[(&str, &str, &str)] = &[
    ("org.lwjgl.libname", "liblwjgl.so", "lwjgl"),
    ("org.lwjgl.openal.libname", "libopenal.so", "lwjgl-openal"),
    ("org.lwjgl.spvc.libname", "libspirv-cross.so", "lwjgl-spvc"),
    ("org.lwjgl.freetype.libname", "libfreetype.so", "lwjgl-freetype"),
    ("org.lwjgl.shaderc.libname", "libshaderc.so", "lwjgl-shaderc"),
    (
        "org.lwjgl.shaderc.spirv_tools.libname",
        "libSPIRV-Tools-shared.so",
        "lwjgl-shaderc",
    ),
];

/// 版本 JSON 里的 LWJGL 模块 → 这一代在安卓上**必须能加载**的那颗 `.so`。数组顺序就是预检顺序，
/// 按 26.4.1 真机 crash report 的 `Loading order`（OpenAL,SDL,spvc,freetype,OpenGL,shaderc,STB）
/// 钉的，vma 再往后（test12 点名 `NativeLibrariesBootstrap.loadVma`）。
///
/// `lwjgl-glfw` 故意是空表：那颗窗口层不在这里报，它由 `android_renderer::glfw_gate` 那道门管，
/// 两处都报同一个缺失只会让人以为是两件事。`lwjgl-jemalloc` / `lwjgl-tinyfd` / `lwjgl-vulkan`
/// 同样是空的，理由分别是「分配器已钉成 `system`」（见 `android_boot` 里 `org.lwjgl.system.allocator`
/// 那段真机现场）、「原生文件对话框不在启动路径上」、「vulkan 用的是系统 loader 加我们自己的
/// `libaurora_vk_surface.so`，走 soname 命中同一份实例」。
const LWJGL_FACE_LIBS: &[(&str, &[&str])] = &[
    ("lwjgl-openal", &["libopenal.so"]),
    ("lwjgl-sdl", &["libSDL3.so"]),
    ("lwjgl-spvc", &["libspirv-cross.so"]),
    ("lwjgl-freetype", &["libfreetype.so"]),
    ("lwjgl", &["liblwjgl.so"]),
    ("lwjgl-shaderc", &["libshaderc.so"]),
    ("lwjgl-opengl", &["liblwjgl_opengl.so"]),
    ("lwjgl-stb", &["liblwjgl_stb.so"]),
    ("lwjgl-vma", &["liblwjgl_vma.so"]),
    ("lwjgl-glfw", &[]),
    ("lwjgl-jemalloc", &[]),
    ("lwjgl-tinyfd", &[]),
    ("lwjgl-vulkan", &[]),
];

/// 版本 JSON 里的 LWJGL 模块 → 从 APK 的 `nativeLibraryDir` 复制进实例 natives 目录的那些。
/// 都是本仓库自己为 bionic 编的（`scripts/lwjgl-core-pack.sh` / `scripts/vma-pack.sh` /
/// `scripts/glfw-pack.sh`）。
///
/// `lwjgl-glfw` 这一条要连着看两处：Mojang 那颗 `lwjgl-glfw-3.x-natives-linux.zip` 里是 glibc 的
/// x86_64 库，在 bionic 上 dlopen 不动（预检会把它记进 errs 但不拦），所以这一代的窗口层由我们
/// 那颗顶掉；而**能不能真的开窗口**由 `android_renderer::glfw_gate` 判（它探的第一站就是这个 natives
/// 目录），所以这颗不进 `precheck`——两处报同一个缺失只会让人以为是两件事。
///
/// 已知缺口的一半已经补上，另一半在跑：APK 里这一份 core 是按 3.4.3 编的，而 LWJGL 的 core
/// **不能跨小版本**用（逐名实测见 `lwjgl_core_component_needed` 的注释）。1.13.2 – 26.2 那几代由
/// `prefetch_android_lwjgl_core` 按版本 JSON 的 `org.lwjgl:lwjgl` 现取一份组件包顶掉这三颗，
/// 组件产物是 `scripts/lwjgl-core-pack.sh LwjglTag=<ver>` 出的，一个版本一颗，不进 APK。
const LWJGL_BUNDLED_LIBS: &[(&str, &[&str])] = &[
    ("lwjgl", &["liblwjgl.so"]),
    ("lwjgl-opengl", &["liblwjgl_opengl.so"]),
    ("lwjgl-stb", &["liblwjgl_stb.so"]),
    ("lwjgl-vma", &["liblwjgl_vma.so"]),
    ("lwjgl-glfw", &["libglfw.so"]),
];

/// 这一代 LWJGL 的原生层形状。三张表都从版本 JSON 的模块清单推出来，不再按 26.4.1 写死。
///
/// 为什么值得推一遍：`ANDROID_NATIVE_PRECHECK` 那十颗是按 26.3+ 的
/// `NativeLibrariesBootstrap.loadLibraries` 量的，而实测六份版本 JSON 的模块清单差得很远——
/// 1.13.2 只有 core/jemalloc/openal/opengl/glfw/stb（没有 freetype、没有 shaderc/spvc/vma/vulkan），
/// 1.21.5 多 freetype + tinyfd，26.2 才第一次出现 shaderc/spvc/vma/vulkan，26.3 起 glfw 换成 sdl，
/// 1.7.10 / 1.12.2 干脆是 `org.lwjgl.lwjgl:lwjgl:2.x`（什么窗口层模块都不带）。拿 26.4.1 那张表
/// 去拦 1.7.10，报出来的是「包不完整：缺 libSDL3.so」——那是把根本没做的事说成做错的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeFace {
    /// 这一代的窗口层，原样带出来：日志、门禁、以及「这套属性该不该发」都按它分支。
    pub(crate) backend: crate::android_renderer::WindowBackend,
    /// 起 JVM 之前逐个 dlopen 的名单。空表 = 这一代的缺库判断全在窗口层那道门里。
    pub(crate) precheck: Vec<&'static str>,
    /// 要从 APK 复制进 natives 目录的名单。
    pub(crate) bundled: Vec<&'static str>,
    /// 这一代会读的 `org.lwjgl.*.libname` 键（再和「文件真的在磁盘上」一起过滤，见
    /// `lwjgl_lib_props`）。LWJGL 2 那一代是空表：它的 Java 层不认这套键。
    pub(crate) libname_keys: Vec<&'static str>,
    /// 要不要下发 `org.lwjgl.opengl.contextAPI=EGL` + `org.lwjgl.egl.libname`。
    /// 只有 SDL 那一代真机验过这条路（test24），GLFW 世代的 JSON 里根本没有 `lwjgl-egl` 模块。
    pub(crate) egl_props: bool,
    /// 日志用的一行形状描述，含从版本 JSON 读到的 LWJGL 核心版本号。
    pub(crate) label: String,
    /// 版本 JSON 里 `org.lwjgl:lwjgl` 的那一段版本号（`3.4.3-mojang` / `3.3.1` / 认不出时空串）。
    /// 它是「这一代该用哪份 core」的唯一判据：APK 里那份只按一个版本编，跨小版本的 JNI 符号面
    /// 对不上（逐名实测见 `lwjgl_core_component_needed`），所以老世代走组件包。
    pub(crate) core_version: String,
}

/// 把一条 jar 名 / maven 坐标归一成 artifactId。
///
/// 两种形状都见过：坐标 `org.lwjgl:lwjgl-opengl:3.4.1`（缺库清单里是这种，可能还带
/// `:natives-linux` 分类器），文件名 `/repo/org/lwjgl/lwjgl-opengl/3.4.1/lwjgl-opengl-3.4.1.jar`。
/// 文件名按「第一个 `-数字`」切，所以 `lwjgl3ify-2.5.jar` 不会被切成 `lwjgl`。
fn artifact_token(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if let Some((_, rest)) = base.split_once(':') {
        return rest.split(':').next().unwrap_or("");
    }
    let stem = base.strip_suffix(".jar").unwrap_or(base);
    let bytes = stem.as_bytes();
    for index in 1..bytes.len() {
        if bytes[index - 1] == b'-' && bytes[index].is_ascii_digit() {
            return &stem[..index - 1];
        }
    }
    stem
}

/// 按版本 JSON 认出来的模块清单 + 窗口层，算出这一代要什么。
pub(crate) fn android_native_face<'a>(
    backend: crate::android_renderer::WindowBackend,
    names: impl Iterator<Item = &'a str>,
) -> NativeFace {
    let mut modules: Vec<&'static str> = Vec::new();
    let mut jna = false;
    let mut text2speech = false;
    let mut core_version = String::new();
    for raw in names {
        let lower = raw.to_lowercase();
        let artifact = artifact_token(&lower);
        jna |= artifact == "jna";
        text2speech |= artifact == "text2speech";
        if artifact == "lwjgl" && core_version.is_empty() {
            core_version = version_after_lwjgl(&lower).unwrap_or_default().to_string();
        }
        // `lwjgl_util` / `lwjgl-platform` 是 LWJGL 2 的两个附属包，`lwjgl3ify` 那类第三方衍生
        // 也不在表里：只认表里出现过的模块名，认不出的跳过——它们要什么库不由版本 JSON 决定。
        let known = LWJGL_FACE_LIBS.iter().map(|(id, _)| *id).find(|id| *id == artifact);
        if let Some(id) = known.filter(|_| !matches!(artifact, "lwjgl_util" | "lwjgl-platform")) {
            if !modules.contains(&id) {
                modules.push(id);
            }
        }
    }
    let has = |id: &str| modules.iter().any(|module| *module == id);
    let mut face = NativeFace {
        backend,
        precheck: Vec::new(),
        bundled: Vec::new(),
        libname_keys: LWJGL_LIB_PROPS
            .iter()
            .filter(|(_, _, module)| has(module))
            .map(|(prop, _, _)| *prop)
            .collect(),
        egl_props: backend == crate::android_renderer::WindowBackend::Sdl || has("lwjgl-egl"),
        label: String::new(),
        core_version,
    };
    match backend {
        // LWJGL 2：窗口层就是整颗 `liblwjgl.so`（本仓库重编），缺它的判断全部由
        // `android_renderer::lwjgl2_gate` 那道门给出，这里不再点名第二遍。
        crate::android_renderer::WindowBackend::Lwjgl2 => {}
        _ => {
            // JNA 只点名 SDL 那一代：26.3+ 的 bootstrap 第一件事就是无条件 `loadJNA()`（真机回执），
            // 而更老的世代只在 oshi 那条路上碰它，MC 自己 catch 得住——拦下来等于凭空加墙。
            if jna && backend == crate::android_renderer::WindowBackend::Sdl {
                face.precheck.push("libjnidispatch.so");
            }
            for (module, libs) in LWJGL_FACE_LIBS {
                if has(module) {
                    face.precheck.extend(libs.iter().copied());
                }
            }
            for (module, libs) in LWJGL_BUNDLED_LIBS {
                if has(module) {
                    face.bundled.extend(libs.iter().copied());
                }
            }
            // flite 那两颗是**桩**，不是上游 flite：MC 26.4 的 text2speech 在 `os.name=Linux` 上
            // 必走 flite，机上没有那颗时 JNA 的兜底搜索会把进程撞成 SIGSEGV（test13）。
            // 1.7.10 的 JSON 里根本没有 text2speech，所以这条也跟着版本清单走。
            if text2speech {
                face.bundled.extend(["libflite.so", "libflite_cmu_us_kal16.so"]);
            }
        }
    }
    if backend == crate::android_renderer::WindowBackend::Lwjgl2 {
        // 认模块是为了判代，不是给那一代下发属性：LWJGL 2 整个 jar 里没有一处读 `org.lwjgl.*.libname`
        // （字节码依据见 `android_renderer::props_for`），给它六条等于凭空造出「翻译层接上了」的假象。
        face.libname_keys.clear();
    }
    face.label = format!(
        "LWJGL {}（{} 窗口层）：预检 {} 颗、随 APK 复制 {} 颗、libname 属性 {} 条",
        if face.core_version.is_empty() { "?" } else { face.core_version.as_str() },
        backend.label(),
        face.precheck.len(),
        face.bundled.len(),
        face.libname_keys.len()
    );
    face
}

/// 从 `lwjgl-3.4.3-mojang.jar` / `org.lwjgl:lwjgl:3.4.3-mojang` 里取版本段（只用于日志）。
fn version_after_lwjgl(lower: &str) -> Option<&str> {
    let base = lower.rsplit(['/', '\\']).next().unwrap_or(lower);
    if let Some((_, rest)) = base.split_once(':') {
        let mut parts = rest.split(':');
        parts.next()?;
        return parts.next().filter(|value| value.starts_with(|c: char| c.is_ascii_digit()));
    }
    let stem = base.strip_suffix(".jar").unwrap_or(base);
    let after = stem.strip_prefix("lwjgl-")?;
    (!after.is_empty() && after.starts_with(|c: char| c.is_ascii_digit())).then_some(after)
}

/// 已经落在 natives 目录里的那些，才下发绝对路径属性。
///
/// 必须挑着发：`Library.loadSystem` 的 METHOD 1 是「名字是绝对路径就直接 load，不兜底」，
/// 给一条指向不存在文件的路径，报出来的会是比「缺库」更难懂的 `UnsatisfiedLinkError`。
/// 没下发的仍然由 `org.lwjgl.librarypath` / `java.library.path` 两条搜索路径兜住。
///
/// `allowed` 是这一代认得的属性键（`NativeFace::libname_keys`）：LWJGL 2 那一代一个都不认，
/// 传空表进来就只剩 `DebugLoader` 一条。
pub(crate) fn lwjgl_lib_props(natives_dir: &str, allowed: &[&str]) -> Vec<(String, String)> {
    let dir = Path::new(natives_dir);
    LWJGL_LIB_PROPS
        .iter()
        .filter(|(prop, _, _)| allowed.contains(prop))
        .filter(|(_, file, _)| dir.join(file).is_file())
        .map(|(prop, file, _)| (prop.to_string(), dir.join(file).display().to_string()))
        .chain(std::iter::once((
            "org.lwjgl.util.DebugLoader".to_string(),
            "true".to_string(),
        )))
        .collect()
}

/// 只看 stamp + 文件在不在、大小对不对。sha256 是在入库那一刻逐颗验过的（下面
/// `prefetch_android_natives`），每次启动再哈希 18 MiB 对手机是白付的几百毫秒。
///
/// 组件包共用这一个判据：`prefetch_android_renderer` 落的 gl4es 也是「manifest 逐颗 sha256 +
/// stamp 最后写」，两处只有目录和 stamp 名字不同。
fn component_already_ready(dir: &Path, stamp: &str) -> Option<(usize, u64)> {
    let raw = fs::read(dir.join(stamp)).ok()?;
    let manifest: NativesManifest = serde_json::from_slice(&raw).ok()?;
    let mut total = 0u64;
    for file in &manifest.files {
        // 只看存在与大小：内容已经在校验入库那一刻定死，运行期改这个目录的人等于改游戏本体。
        let meta = fs::metadata(dir.join(&file.name)).ok()?;
        if !meta.is_file() || meta.len() != file.size {
            return None;
        }
        total += file.size;
    }
    Some((manifest.files.len(), total))
}

/// 取原生层组件包并按 manifest 逐颗校验 sha256，落进实例的 natives 目录。
///
/// 这一步只做「有/没有」，不做「能不能用」：能不能 dlopen 由 `android_boot` 起 JVM 之前的
/// 预检负责，那里报出来的是 linker 原文（缺依赖、架构不符都会在那句话里）。
pub(crate) async fn prefetch_android_natives(
    plan: &AndroidPlan,
    client: &reqwest::Client,
    abi_dir: &str,
) -> Result<String, String> {
    let dir = Path::new(&plan.natives_dir).to_path_buf();
    prefetch_component(
        client,
        abi_dir,
        &android_natives_candidates(abi_dir),
        "aurora-natives",
        &dir,
        &natives_stamp_name(abi_dir),
        "原生层组件包",
    )
    .await
}

/// gl4es 组件包的两条源。顺序和 `android_natives_candidates` 同一条理由（境内实测快源
/// 1,356,013 B/s、自家分发站 33,309 B/s，45 上回环 38 MB/s 说明慢的不是 nginx 是跨境链路）。
/// 包由 `scripts/gl4es-pack.sh` 产出，里面只有 `libGL.so.1` 和 `LICENSE.gl4es` 两颗。
pub(crate) fn android_gl4es_candidates(abi_dir: &str) -> Vec<String> {
    vec![
        format!("https://gitee.com/xcqmtd/aurora-launcher-android/raw/main/server/distribution-site/download/runtimes/android/aurora-gl4es-{abi_dir}.zip"),
        format!("https://aurora.qlm.org.cn/download/runtimes/android/aurora-gl4es-{abi_dir}.zip"),
    ]
}

/// 渲染层组件包落在运行层根目录下的 `renderer/lib`，不是实例的 natives 目录——这是
/// `android_renderer::prefix_roots` 认定的第一个根，档位表里的 `lib/libGL.so.1` 就是相对它写的。
/// 放实例目录有两个问题：每个实例重下一遍，以及和 LWJGL 3 自己那颗 `liblwjgl.so` 抢同一个目录。
pub(crate) fn renderer_lib_dir(store: &Path) -> PathBuf {
    store.join("renderer").join("lib")
}

fn gl4es_stamp_name(abi_dir: &str) -> String {
    format!(".aurora-gl4es-{abi_dir}.json")
}

/// 桌面 GL 翻译层（gl4es）取到运行层目录下，逐颗校验，和 natives 完全同一套判据。
///
/// 为什么值得单独取一次：这一颗不在 APK 里（1.4 MB，而且它属于「档位」而不是「启动器本体」——
/// 装了它才有桌面 GL，没装的用户跑 26.3+ 的 Vulkan 路线一点关系都没有），也不在 Mojang 的
/// 库清单里（那是游戏依赖，gl4es 是 GPU 驱动的替身）。校验失败就整包作废，宁可报「这档不可用」，
/// 也不要把来历不明的 `libGL.so.1` 放进搜索路径。
pub(crate) async fn prefetch_android_renderer(
    store: &Path,
    client: &reqwest::Client,
    abi_dir: &str,
) -> Result<String, String> {
    let dir = renderer_lib_dir(store);
    prefetch_component(
        client,
        abi_dir,
        &android_gl4es_candidates(abi_dir),
        "aurora-gl4es",
        &dir,
        &gl4es_stamp_name(abi_dir),
        "渲染层组件包",
    )
    .await
}

/// APK 里那颗 `liblwjgl.so` 是按哪一个上游版本编的（`scripts/lwjgl-core-pack.sh` 的 `LwjglTag`）。
pub(crate) const BUNDLED_LWJGL_CORE: &str = "3.4.3";

/// core 组件包覆盖的那三颗。`liblwjgl_vma.so` 不在里面——它的符号面跟着 Vulkan Memory
/// Allocator，不跟着 LWJGL 的 JNI 布局，跨 LWJGL 小版本是同一颗。
pub(crate) const LWJGL_CORE_COMPONENT_LIBS: &[&str] =
    &["liblwjgl.so", "liblwjgl_opengl.so", "liblwjgl_stb.so"];

/// 这一代要不要单独取一份 LWJGL core 组件包。
///
/// 判据是逐名量出来的，不是「文档说兼容」：把每份 jar 的 native 方法按 JNI 命名规则拼成函数名，
/// 去我们那颗 3.4.3 core 的导出表里点名（脚本 `C:\\aurora-android\\scratch\\core-face-check.py`，
/// 2027-01-02 跑）。绝对缺口没法直接读——上游在 Java 里把 `JNI.call*/invoke*` 的每种组合都声明了，
/// C 侧只生成实际用到的，所以对照那一份 `3.4.3-mojang` 自己也「缺」296 颗，而 26.4.1 用它已经真机
/// 到了主菜单。要看的是**相对对照多出来的缺口**：
/// - 3.4.1：core 4 颗（`Java_org_lwjgl_system_JNI_invokeCCCJPC` 一类）、opengl 0、stb 0；
/// - 3.3.1/3.3.2/3.3.3：core 40–46、opengl 2、stb 6；
/// - 3.2.2：core 93、opengl 1、stb 6；
/// - 3.1.6：core 99、**opengl 1,162**、stb 6（3.1.x 的 GL 绑定是逐函数生成的，3.4.x 源码里没有）。
///
/// 空串（版本 JSON 里认不出 `org.lwjgl:lwjgl` 的版本段）也返回 false：宁可用 APK 那份去撞一次
/// 点名的 `UnsatisfiedLinkError`，也不要凭猜下一份包把对的顶掉。
pub(crate) fn lwjgl_core_component_needed(core_version: &str) -> bool {
    let Some(stem) = lwjgl_core_component_stem(core_version) else {
        return false;
    };
    stem != BUNDLED_LWJGL_CORE
}

/// 组件包名字里用的版本段：`3.4.3-mojang` → `3.4.3`，`3.4.1:natives-linux` → `3.4.1`，认不出 → None。
/// 去掉 `-mojang` 尾巴是因为那是 Mojang fork 的构建标记，上游按同一个号发源码，
/// `scripts/lwjgl-core-pack.sh` 传的 `LwjglTag` 就是剥掉它的那一段。
fn lwjgl_core_component_stem(core_version: &str) -> Option<String> {
    let raw = core_version.trim();
    // 版本段是从 jar 名 / maven 坐标里切的，脏字符会顺着 URL 变成另一条路径，整条先拦掉。
    if raw.is_empty()
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains("..")
        || !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    {
        return None;
    }
    // 键只取**数字打头的那一段**，尾巴一律丢掉。三种写法指的是同一个上游 tag，
    // 不归一就会各算一个版本：`3.4.3-mojang` 是 Mojang fork 的构建标记（源码按同一个号发），
    // `3.4.1:natives-linux` 是 26.2 的 JSON 里 `org.lwjgl:lwjgl` 唯一的形状（裸主坐标那条不存在），
    // `3.4.1-natives-linux` 是同版本从 jar 文件名切出来的样子。启动前查 stamp 用的是后者，
    // 下载时算 URL 用的是前者，两边差一个后缀就互不相认——组件包白下一遍。
    let end = raw
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(raw.len());
    let head = &raw[..end];
    let segs: Vec<&str> = head.split('.').collect();
    // 组件包这条通道只给 LWJGL 3 编（`scripts/lwjgl-core-pack.sh` 吃的是 lwjgl3 源码树）。
    // 1.7.10 的坐标也是 `…:lwjgl:2.9.1`，不认主版本的话会去下一条根本不存在的 `aurora-lwjglcore-2.9.1-*.zip`，
    // 报出来的是「下载源全失败」而不是「这一代用不着它」。
    let major_minor_patch = segs.len() >= 2 && segs.iter().all(|seg| !seg.is_empty());
    (head.starts_with("3.") && major_minor_patch).then(|| segs[..3].join("."))
}

/// core 组件包落地的目录 = 实例的 natives 目录（和 APK 那份同一个搜索位置，
/// `org.lwjgl.librarypath` / `java.library.path` 都指向它，不需要新增属性）。
fn lwjgl_core_stamp_name(stem: &str, abi_dir: &str) -> String {
    format!(".aurora-lwjglcore-{stem}-{abi_dir}.json")
}

/// 两条源，顺序和 gl4es 同一条理由（机上实测 Gitee raw 1,356,013 B/s、自家分发站 33,309 B/s）。
/// 包由 `scripts/lwjgl-core-pack.sh LwjglTag=<ver>` 的产物打成，里面是
/// `liblwjgl.so` / `liblwjgl_opengl.so` / `liblwjgl_stb.so` + `LICENSE.lwjgl` + `manifest.json`。
pub(crate) fn android_lwjgl_core_candidates(core_version: &str, abi_dir: &str) -> Vec<String> {
    let Some(stem) = lwjgl_core_component_stem(core_version) else {
        return Vec::new();
    };
    vec![
        format!("https://gitee.com/xcqmtd/aurora-launcher-android/raw/main/server/distribution-site/download/runtimes/android/aurora-lwjglcore-{stem}-{abi_dir}.zip"),
        format!("https://aurora.qlm.org.cn/download/runtimes/android/aurora-lwjglcore-{stem}-{abi_dir}.zip"),
    ]
}

/// 这一代的 core 组件包是不是已经在实例的 natives 目录里就位（manifest 逐颗在、大小对）。
///
/// `boot_android` 要读它：随 APK 复制那一步在组件包**之后**跑，不判这一条就会把版本对得上的
/// 那份顶回 3.4.3，症状恰好是「明明下过包还是 `UnsatisfiedLinkError`」，最难查。
pub(crate) fn android_lwjgl_core_ready(
    natives_dir: &Path,
    abi_dir: &str,
    core_version: &str,
) -> bool {
    let Some(stem) = lwjgl_core_component_stem(core_version) else {
        return false;
    };
    component_already_ready(natives_dir, &lwjgl_core_stamp_name(&stem, abi_dir)).is_some()
}

/// 老世代的 LWJGL core 三颗（core / opengl / stb）取进实例的 natives 目录。
///
/// 为什么不塞进 APK：`liblwjgl.so` 这个名字只能有一份，而 1.13.2 – 26.2 横跨 3.1.6/3.2.2/3.3.x
/// 四个 core 布局；一个包装七份同名库没有意义，按版本 JSON 的 `org.lwjgl:lwjgl` 现取才对得上。
pub(crate) async fn prefetch_android_lwjgl_core(
    plan: &AndroidPlan,
    client: &reqwest::Client,
    abi_dir: &str,
) -> Result<String, String> {
    let Some(stem) = lwjgl_core_component_stem(&plan.lwjgl_core_version) else {
        // 版本号是从 jar 名/坐标里切的，回显前先剥掉来历不明的字符，别把脏东西写进实例日志。
        let shown: String = plan
            .lwjgl_core_version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .take(32)
            .collect();
        return Err(format!(
            "版本 JSON 里的 LWJGL core 版本号不能用（读到 {shown}），不取 core 组件包"
        ));
    };
    let dir = Path::new(&plan.natives_dir).to_path_buf();
    prefetch_component(
        client,
        abi_dir,
        &android_lwjgl_core_candidates(&stem, abi_dir),
        &format!("aurora-lwjglcore-{stem}"),
        &dir,
        &lwjgl_core_stamp_name(&stem, abi_dir),
        "LWJGL core 组件包",
    )
    .await
}

/// 两条组件包共用的取法：先看 stamp 在不在（在就一个字节都不下），再逐条源试到成功，
/// 最后交给同一套校验落盘。`zip_stem` 用来把失败说清楚——报「取 aurora-gl4es-arm64-v8a.zip 失败」
/// 比报「所有下载源都失败」有用得多（上一轮就是被这句话遮住了真正的超时根因）。
async fn prefetch_component(
    client: &reqwest::Client,
    abi_dir: &str,
    urls: &[String],
    zip_stem: &str,
    dir: &Path,
    stamp: &str,
    label: &str,
) -> Result<String, String> {
    if let Some((count, total)) = component_already_ready(dir, stamp) {
        return Ok(format!("{label}已就位（{count} 颗共 {total} B），跳过下载"));
    }
    let bytes = crate::loaders::fetch_first(client, urls)
        .await
        .map_err(|error| format!("取 {zip_stem}-{abi_dir}.zip 失败：{error}"))?;
    install_component_zip(&bytes, abi_dir, dir, stamp, label)
}

/// manifest → 逐颗 sha256/尺寸/ELF 校验 → 写文件 → 最后写 stamp。
///
/// ELF 只验名字里带 `.so` 的那些：组件包里还允许放许可证文本（gl4es 的 `LICENSE.gl4es`），
/// 那是分发要求，不是可加载对象。stamp 最后写的理由和 natives 一样——中途失败下一轮重来，
/// 不会把半套当成「已就位」。
fn install_component_zip(
    bytes: &[u8],
    abi_dir: &str,
    dir: &Path,
    stamp: &str,
    label: &str,
) -> Result<String, String> {
    let mut archive =
        ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|error| format!("{label} 读不成 zip：{error}"))?;
    let mut manifest_raw = Vec::new();
    archive
        .by_name("manifest.json")
        .map_err(|error| format!("{label}里没有 manifest.json：{error}"))?
        .read_to_end(&mut manifest_raw)
        .map_err(|error| format!("读 manifest.json 失败：{error}"))?;
    let manifest: NativesManifest =
        serde_json::from_slice(&manifest_raw).map_err(|error| format!("manifest.json 不合法：{error}"))?;
    if manifest.abi != abi_dir {
        return Err(format!(
            "{label}是给 {} 的，本机要 {}",
            manifest.abi, abi_dir
        ));
    }
    if manifest.files.is_empty() {
        return Err(format!("{label}的 manifest 里一个文件都没有"));
    }
    fs::create_dir_all(dir).map_err(|error| format!("建 {dir} 失败：{error}", dir = dir.display()))?;
    let mut written = 0usize;
    let mut total = 0u64;
    for file in &manifest.files {
        // 组件包的条目一律是平的文件名（`libGL.so.1`、`LICENSE.gl4es`），清单里出现分隔符就说明
        // 包不是 `scripts/*-pack.sh` 产的那一份。校验只保证内容对得上哈希，管不了条目想写到哪：
        // 这条要在读之前拦，拦不住就轮到 `..` 去目录外面落一颗「哈希完全正确」的库。
        if file.name.is_empty()
            || file.name.contains('/')
            || file.name.contains('\\')
            || Path::new(&file.name).is_absolute()
        {
            return Err(format!(
                "{label}的清单里有不安全的条目名：{}（只接受平的文件名）",
                file.name
            ));
        }
        let mut blob = Vec::new();
        archive
            .by_name(&file.name)
            .map_err(|error| format!("{label}里没有 {}：{error}", file.name))?
            .read_to_end(&mut blob)
            .map_err(|error| format!("读 {} 失败：{error}", file.name))?;
        let got = sha256_hex(&blob);
        if got != file.sha256 {
            return Err(format!(
                "{} 哈希不符（want {} got {}）",
                file.name, file.sha256, got
            ));
        }
        if blob.len() as u64 != file.size {
            return Err(format!(
                "{} 大小不符（manifest {}，实际 {}）",
                file.name, file.size, blob.len()
            ));
        }
        if file.name.contains(".so") && !blob.starts_with(b"\x7fELF") {
            return Err(format!("{} 不是 ELF 文件", file.name));
        }
        fs::write(dir.join(&file.name), &blob)
            .map_err(|error| format!("写 {} 失败：{error}", file.name))?;
        written += 1;
        total += file.size;
    }
    fs::write(dir.join(stamp), manifest_raw)
        .map_err(|error| format!("写 {label}的 stamp 失败：{error}"))?;
    Ok(format!(
        "{label}已下载并校验 {written} 颗共 {total} B → {}",
        dir.display()
    ))
}

/// 安卓进程内启动的「只读计划」：把版本 JSON 的 mainClass、真实 classpath、缺的库、
/// natives 与 Java 要求算出来，一个字节都不下载。
///
/// 桌面端的 `prepare` 是「补齐再启动」，手机上第一步要回答的是「这台机器到底缺哪几块」——
/// 少了安卓原生库这种事，边下载边启动只会把它伪装成游戏崩溃，读不出结论。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AndroidPlan {
    pub version_id: String,
    pub main_class: String,
    /// 版本 JSON 的 javaVersion.majorVersion，缺失时按 17。
    pub required_java: u32,
    pub runtime_component: String,
    pub client_jar: String,
    /// 绝对路径，只放磁盘上真实存在的那些。
    pub classpath: Vec<String>,
    /// 缺的库：maven 坐标（原版 jar 写成「xxx.jar（原版客户端）」）。
    pub missing: Vec<String>,
    pub native_jobs: Vec<NativeJob>,
    /// 这个平台压根没有对应原生包的库（LWJGL 全线都在这里面）。
    pub missing_natives: Vec<String>,
    /// natives 用的 os 键：android / linux / none。
    pub natives_key: String,
    /// 版本 JSON 里 `org.lwjgl:lwjgl` 的版本段（`3.3.1` / `3.4.3-mojang` / 认不出时空串）。
    /// 只有一条记录没有，core 组件包按它挑，见 `lwjgl_core_component_needed`。
    pub lwjgl_core_version: String,
    pub natives_dir: String,
    /// 进程内 JVM 的临时目录（`<game>/tmp`）。那颗 Termux JVM 把 `java.io.tmpdir` 默认成
    /// `/data/data/com.termux/files/usr/tmp`，机上没装 Termux 时那个目录不存在，JNA 解
    /// `libjnidispatch.so` 就直接抛 UnsatisfiedLinkError。
    pub tmp_dir: String,
    pub game_args: Vec<String>,
    /// 加载器（Fabric Knot / Forge BootstrapLauncher / modlauncher / launchwrapper）在版本 JSON
    /// `arguments.jvm` 里要求的 JVM 参数，已经折成进程内 JVM 能吃的形状（见 `android_jvm_args`）。
    /// 原版实例也不为空：26.4.1 自己那份就带 12 条（`-Xss1M`、`-XX:StackShadowPages=32`、
    /// `--add-exports`、`-Djava.library.path`、`-Djna.tmpdir` 这一堆），真机回执是 Fabric 实例
    /// 一共 16 条。丢掉它们时 MC 报的是 `Loading JNA` 崩溃报告，看不出根因。
    pub jvm_args: Vec<String>,
    pub asset_index: String,
    pub assets_ready: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeJob {
    pub jar: String,
    pub exclude: Vec<String>,
}

/// 安卓该按哪个 os 键取 natives。判据是「JSON 里有没有人给 android 留过条目」，
/// 而不是 cfg!(android)：Pojav 系的加载器要是提供了 android 分类器，这里就自动改用它们。
fn android_natives_key(libraries: &[Library]) -> &'static str {
    let has = |key: &str| {
        libraries
            .iter()
            .any(|library| library.natives.as_ref().is_some_and(|n| n.contains_key(key)))
    };
    if has("android") {
        "android"
    } else if has("linux") {
        "linux"
    } else {
        "none"
    }
}

/// 把加载器 JSON 的 JVM 参数换成「进程内 JVM 吃得下」的那一份。
///
/// 桌面端这些 token 直接接在 argv 上；`JNI_CreateJavaVM` 没有 argv，一条 `JavaVMOption`
/// 只有一个字符串，`-p` 和它的值分两条时全靠 HotSpot 去翻数组的下一条，所以我们把已知
/// 带值的旗标一律折成 `=` 形式——谁排在后面都不影响解析。
///
/// 三条有意的改写：
/// - `-cp` / `-classpath` 整对丢掉。classpath 由 `URLClassLoader` 负责，launcher 旗标到了
///   JNI 这里只会被 `ignore_unrecognized` 静默吞掉；但 Fabric 的 Knot 会读 `java.class.path`
///   （`fabric-loader-0.20.1.jar` 里 `Knot.class` 常量池有这个串），所以补一条 `-D` 回去。
/// - `-Xmx` / `-Xms` 丢掉：堆上限是启动器按这台机器的内存定的，不能让版本 JSON 反过来抬高它。
/// - 带值旗标折成 `=`，其余原样保留，包括值里带空格的 `-DFabricMcEmu= net.minecraft...`——
///   那种 token 绝对不能按空白切开。
pub(crate) fn android_jvm_args(tokens: &[String], classpath: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "-cp" || token == "-classpath" {
            index += 1;
            if tokens.get(index).is_some_and(|next| !next.starts_with('-')) {
                index += 1;
            }
            continue;
        }
        // 堆大小写成 `-Xmx1G` 这种连写，也写成 `-Xmx` + `1G` 两条，两种都要吃掉：
        // 手机上堆上限是启动器按这台机器的内存算的，版本 JSON 反过来抬高它只会 OOM 得更好看。
        // 连写那条不能当「带值的开关」处理——`-Xmx1G` 自己已经完整，再吞一发就把紧随其后的
        // `-XX:+Foo` 或主类名当成一条光秃秃的 JVM 参数塞进 JavaVMOption，
        // JNI_CreateJavaVM 会直接拒掉整次启动。
        if token.starts_with("-Xmx") || token.starts_with("-Xms") {
            index += 1;
            if token.len() <= 4 && tokens.get(index).is_some_and(|next| !next.starts_with('-')) {
                index += 1;
            }
            continue;
        }
        // 已经写成 `--add-opens=A/B=C` 的走不到这里（match 要整串相等），原样落进 out。
        let folds = matches!(
            token,
            "-p" | "--module-path"
                | "--add-modules"
                | "--add-opens"
                | "--add-exports"
                | "--add-reads"
                | "--limit-modules"
                | "--upgrade-module-path"
                | "-javaagent"
        );
        if folds {
            if let Some(value) = tokens.get(index + 1).filter(|next| !next.starts_with('-')) {
                let flag = if token == "-p" { "--module-path" } else { token };
                out.push(format!("{flag}={value}"));
                index += 2;
                continue;
            }
        }
        out.push(token.to_string());
        index += 1;
    }
    if !classpath.is_empty() && !out.iter().any(|arg| arg.starts_with("-Djava.class.path=")) {
        out.push(format!("-Djava.class.path={classpath}"));
    }
    out
}

pub(crate) fn plan_android(ctx: &LaunchContext) -> Result<AndroidPlan, String> {
    let version = load_version(ctx, &ctx.version_id, 0)?;
    let main_class = version
        .main_class
        .clone()
        .ok_or_else(|| format!("版本 {} 的 JSON 里没有 mainClass", ctx.version_id))?;
    let required_java = version
        .java_version
        .as_ref()
        .map(|value| value.major_version)
        .unwrap_or(17);
    let runtime_component = version
        .java_version
        .as_ref()
        .and_then(|value| value.component.clone())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::runtime::component_for_major(required_java).to_string());
    let libraries = version.libraries.clone().unwrap_or_default();
    let mut plan = AndroidPlan {
        version_id: ctx.version_id.clone(),
        main_class,
        required_java,
        runtime_component,
        natives_key: android_natives_key(&libraries).to_string(),
        natives_dir: ctx
            .game_dir
            .join("natives")
            .join(&ctx.version_id)
            .display()
            .to_string(),
        tmp_dir: ctx.game_dir.join("tmp").display().to_string(),
        ..Default::default()
    };

    let client_jar_id = version
        .client_jar_id
        .clone()
        .unwrap_or_else(|| ctx.version_id.clone());
    if json_provides_client(&version) {
        match existing_version_file(ctx, &client_jar_id, &format!("{client_jar_id}.jar")) {
            Some(path) => plan.client_jar = path.display().to_string(),
            None => plan
                .missing
                .push(format!("{client_jar_id}.jar（原版客户端）")),
        }
    }

    let features: HashMap<String, bool> = HashMap::new();
    for library in libraries {
        if !rules_allow(&library.rules, &features) {
            continue;
        }
        // 版本 JSON 自己会点名用哪一代 LWJGL，记下来给 core 组件包用（判据见
        // `lwjgl_core_component_needed`）。取 rules 放行之后、natives 分类器之前那一条坐标。
        if plan.lwjgl_core_version.is_empty()
            && artifact_token(&library.name.to_lowercase()) == "lwjgl"
        {
            plan.lwjgl_core_version =
                version_after_lwjgl(&library.name).unwrap_or_default().to_string();
        }
        if let Some(artifact) = library_artifact(&library, None) {
            let relative = artifact
                .path
                .clone()
                .or_else(|| maven_path(&library.name))
                .ok_or_else(|| format!("无法解析库路径：{}", library.name))?;
            match resolve_existing(ctx, &relative) {
                Some(path) => plan.classpath.push(path.display().to_string()),
                None => plan.missing.push(library.name.clone()),
            }
        }
        // 没有 android 分类器时退回 linux：只为把「缺哪些 .so」列全，能不能加载由
        // natives_key != android 那条说明兜着。
        let classifier = native_classifier_at(&library, &plan.natives_key)
            .or_else(|| native_classifier_at(&library, "linux"));
        let Some(classifier) = classifier else { continue };
        if let Some(artifact) = library_artifact(&library, Some(&classifier)) {
            let relative = artifact
                .path
                .clone()
                .or_else(|| maven_path(&format!("{}:{classifier}", library.name)))
                .ok_or_else(|| format!("无法解析 natives 路径：{}", library.name))?;
            match resolve_existing(ctx, &relative) {
                Some(path) => plan.native_jobs.push(NativeJob {
                    jar: path.display().to_string(),
                    exclude: library
                        .extract
                        .as_ref()
                        .and_then(|value| value.exclude.clone())
                        .unwrap_or_default(),
                }),
                None => plan.missing_natives.push(library.name.clone()),
            }
        }
    }

    plan.asset_index = version
        .asset_index
        .as_ref()
        .map(|value| value.id.clone())
        .or_else(|| version.assets.clone())
        .unwrap_or_default();
    plan.assets_ready = !plan.asset_index.is_empty()
        && ctx.assets_root
            .join("indexes")
            .join(format!("{}.json", plan.asset_index))
            .exists();

    // classpath 用「:」拼：进程内启动把数组交给 main(String[])，没有 shell 参与，
    // 而 os.name=Linux 的运行层也只认冒号。
    let mut entries = Vec::with_capacity(plan.classpath.len() + 1);
    if json_provides_client(&version) && !plan.client_jar.is_empty() {
        entries.push(plan.client_jar.clone());
    }
    entries.extend(plan.classpath.iter().cloned());
    let classpath = entries.join(":");

    let mut placeholders: HashMap<&str, String> = HashMap::new();
    placeholders.insert("auth_player_name", ctx.username.clone());
    placeholders.insert("version_name", ctx.version_id.clone());
    placeholders.insert("game_directory", ctx.instance_dir.display().to_string());
    placeholders.insert("assets_root", ctx.assets_root.display().to_string());
    placeholders.insert("assets_index_name", plan.asset_index.clone());
    placeholders.insert("auth_uuid", ctx.uuid.clone());
    placeholders.insert("auth_access_token", ctx.access_token.clone());
    placeholders.insert("clientid", ctx.client_id.clone());
    placeholders.insert("auth_xuid", ctx.xuid.clone());
    placeholders.insert("user_type", ctx.user_type.clone());
    placeholders.insert(
        "version_type",
        version
            .version_type
            .clone()
            .unwrap_or_else(|| "release".into()),
    );
    placeholders.insert("natives_directory", plan.natives_dir.clone());
    placeholders.insert("launcher_name", "Aurora".into());
    placeholders.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    placeholders.insert("classpath", classpath.clone());
    placeholders.insert("classpath_separator", ":".into());
    placeholders.insert("library_directory", ctx.libraries_root.display().to_string());
    placeholders.insert("user_properties", "{}".into());
    placeholders.insert("resolution_width", ctx.window_width.to_string());
    placeholders.insert("resolution_height", ctx.window_height.to_string());
    if let Some(game_args) = version
        .arguments
        .as_ref()
        .and_then(|value| value.game.as_ref())
    {
        for arg in collect_args(game_args, &features) {
            plan.game_args.push(replace_placeholders(&arg, &placeholders));
        }
    } else if let Some(legacy) = &version.minecraft_arguments {
        for arg in legacy.split_whitespace() {
            plan.game_args.push(replace_placeholders(arg, &placeholders));
        }
    }

    // 加载器的 JVM 参数以前整条丢掉，于是 Fabric 的 `-DFabricMcEmu`、Forge 的 `-p` /
    // `--add-opens` / `-DlegacyClassPath` 一律进不了进程内 JVM——症状是「Knot 起来了但找不到
    // 游戏」和「BootstrapLauncher 抛 ResolutionException」，看起来像我们 classpath 算错了。
    if let Some(jvm) = version
        .arguments
        .as_ref()
        .and_then(|value| value.jvm.as_ref())
    {
        let raw: Vec<String> = collect_args(jvm, &features)
            .into_iter()
            .map(|arg| replace_placeholders(&arg, &placeholders))
            .collect();
        if raw.iter().any(|arg| arg == "-cp" || arg == "-classpath") {
            plan.notes.push(
                "加载器 JSON 的 -cp 由 URLClassLoader 顶替，另按 Knot 的要求补了 -Djava.class.path。"
                    .to_string(),
            );
        }
        plan.jvm_args = android_jvm_args(&raw, &classpath);
        if plan.jvm_args.iter().any(|arg| arg.starts_with("-javaagent")) {
            plan.notes.push(
                "加载器要 -javaagent，而进程内 JVM（JNI_CreateJavaVM）挂不挂得上 agent 还没在真机验过。"
                    .to_string(),
            );
        }
    }

    if plan.natives_key != "android" {
        plan.notes.push(
            "版本 JSON 没给任何库留 android 原生包，能拿到的只有 glibc 版 linux .so，bionic 加载不了。"
                .to_string(),
        );
    }
    if !plan.missing.is_empty() {
        plan.notes.push(format!(
            "版本没装完整：缺 {} 个库，先在「安装包」页面重装这个游戏版本或加载器。",
            plan.missing.len()
        ));
    }
    if !plan.assets_ready {
        plan.notes.push(format!(
            "资源索引 {} 还没下载，进游戏会先报缺资源。",
            if plan.asset_index.is_empty() {
                "未知"
            } else {
                &plan.asset_index
            }
        ));
    }
    Ok(plan)
}

/// 把计划里的 natives 解压出来。安卓上这一步多半空转（没有 android 包），
/// 但这条落盘路径要先跑通。自制那几颗（`libglfw.so` 与三颗 core）不走这条路，
/// 它们由 `LWJGL_BUNDLED_LIBS` 从 `nativeLibraryDir` 复制进 natives 目录。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn unpack_android_natives(
    plan: &AndroidPlan,
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<usize, String> {
    let dir = Path::new(&plan.natives_dir);
    let mut done = 0usize;
    for job in &plan.native_jobs {
        extract_natives(Path::new(&job.jar), dir, &job.exclude, report)?;
        done += 1;
    }
    Ok(done)
}

pub async fn prepare(
    ctx: &LaunchContext,
    report: &(dyn Fn(&str) + Send + Sync),
) -> Result<Prepared, String> {
    report(&format!("读取版本 {}", ctx.version_id));
    let bootstrap_client = if ctx.proxy.trim().is_empty() {
        reqwest::Client::builder()
            .user_agent(&launcher_user_agent())
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?
    } else {
        reqwest::Client::builder()
            .user_agent(&launcher_user_agent())
            .timeout(std::time::Duration::from_secs(20))
            .proxy(reqwest::Proxy::all(&ctx.proxy).map_err(|e| e.to_string())?)
            .build()
            .map_err(|e| e.to_string())?
    };
    let effective_source = resolve_download_source(&bootstrap_client, &ctx.download_source).await;
    if ctx.download_source == "auto" {
        report(&format!("自动下载源：{}", effective_source));
    }
    let pipeline = pipeline_of(&ctx.pipeline);
    if pipeline == Pipeline::Compat {
        report("兼容模式：沿用旧版启动管线（无并行/重试/JVM 优化）");
    }
    let version = load_version(ctx, &ctx.version_id, 0)?;
    let required_java = version
        .java_version
        .as_ref()
        .map(|value| value.major_version)
        .unwrap_or(17);
    let java_preferred = ctx
        .java
        .as_ref()
        .map(|path| path.to_string_lossy().to_string());
    // 版本 JSON 的 javaVersion.component 决定取哪一份官方运行时；缺失时
    // 按主版本猜（老版本的 JSON 里没写组件名）。
    let runtime_component = version
        .java_version
        .as_ref()
        .and_then(|value| value.component.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| crate::runtime::component_for_major(required_java).to_string());
    let mode = crate::runtime::normalize_runtime_mode(&ctx.runtime_mode);
    // 用户在实例里手动指定过 Java 时不抢方向盘，其余情况才按策略走内置运行时。
    let mut preferred = java_preferred.clone();
    if java_preferred.is_none() && mode == crate::runtime::RuntimeMode::Managed {
        if let Some(root) = ctx.runtime_root.as_deref() {
            match crate::runtime::ensure_java(
                root,
                &ctx.proxy,
                &effective_source,
                &runtime_component,
                required_java,
                report,
            )
            .await
            {
                Ok(java) => preferred = Some(java.to_string_lossy().to_string()),
                Err(error) => report(&format!("内置运行时不可用（{error}），改用系统 Java…")),
            }
        }
    }
    let java_path = match find_java(preferred.as_deref(), required_java) {
        Ok(path) => path,
        Err(error) => {
            let Some(root) = ctx.runtime_root.as_deref() else {
                return Err(error);
            };
            if java_preferred.is_some() || mode == crate::runtime::RuntimeMode::Off {
                return Err(error);
            }
            report(&format!(
                "系统 Java 不满足要求（{error}），尝试下载内置运行时 {runtime_component}…"
            ));
            let java = match crate::runtime::ensure_java(
                root,
                &ctx.proxy,
                &effective_source,
                &runtime_component,
                required_java,
                report,
            )
            .await
            {
                Ok(java) => java,
                // 内置运行时下载失败（无网、镜像抽风、被安全软件拦截等）时，
                // 退回原来的提示，让用户看到「装 Java 17/21」这条可操作的路。
                Err(fallback) => {
                    report(&format!("内置运行时不可用（{fallback}）"));
                    return Err(error);
                }
            };
            find_java(Some(&java.to_string_lossy()), required_java).map_err(|_| {
                format!("内置运行时已下载但未能通过 Java {required_java} 校验，请在设置里改用系统 Java")
            })?
        }
    };
    report(&format!(
        "使用 Java {}：{}",
        required_java,
        java_path.display()
    ));

    let client = if ctx.proxy.trim().is_empty() {
        reqwest::Client::builder()
            .user_agent(&launcher_user_agent())
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?
    } else {
        reqwest::Client::builder()
            .user_agent(&launcher_user_agent())
            .timeout(std::time::Duration::from_secs(120))
            .proxy(reqwest::Proxy::all(ctx.proxy.trim()).map_err(|e| e.to_string())?)
            .build()
            .map_err(|e| e.to_string())?
    };

    let mut downloads: Vec<DownloadItem> = Vec::new();
    let client_jar_id = version
        .client_jar_id
        .clone()
        .unwrap_or_else(|| ctx.version_id.clone());
    // client jar 的 SHA-1 用于 natives 缓存标记（见下方 marker 逻辑）。
    let client_jar_sha = version
        .downloads
        .as_ref()
        .and_then(|value| value.client.as_ref())
        .and_then(|artifact| artifact.sha1.clone());
    let client_jar =
        match existing_version_file(ctx, &client_jar_id, &format!("{client_jar_id}.jar")) {
            Some(path) => path,
            None => {
                let artifact = version
                    .downloads
                    .as_ref()
                    .and_then(|value| value.client.clone())
                    .ok_or_else(|| "版本 JSON 没有 client jar 下载信息".to_string())?;
                let target = ctx
                    .game_dir
                    .join("versions")
                    .join(&client_jar_id)
                    .join(format!("{client_jar_id}.jar"));
                downloads.push(DownloadItem {
                    url: artifact.url,
                    path: target.clone(),
                    sha1: artifact.sha1,
                    size: artifact.size.unwrap_or(0),
                });
                target
            }
        };

    let features: HashMap<String, bool> = HashMap::new();
    let mut classpath: Vec<PathBuf> = Vec::new();
    let mut natives_jobs: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for library in version.libraries.clone().unwrap_or_default() {
        if !rules_allow(&library.rules, &features) {
            continue;
        }
        if let Some(artifact) = library_artifact(&library, None) {
            let relative = artifact
                .path
                .clone()
                .or_else(|| maven_path(&library.name))
                .ok_or_else(|| format!("无法解析库路径：{}", library.name))?;
            let existing = resolve_existing(ctx, &relative);
            let path = match existing {
                Some(path) => path,
                None => {
                    let target = ctx.libraries_root.join(&relative);
                    downloads.push(DownloadItem {
                        url: artifact.url,
                        path: target.clone(),
                        sha1: artifact.sha1,
                        size: artifact.size.unwrap_or(0),
                    });
                    target
                }
            };
            classpath.push(path);
        }
        if let Some(classifier) = native_classifier(&library) {
            if let Some(artifact) = library_artifact(&library, Some(&classifier)) {
                let relative = artifact
                    .path
                    .clone()
                    .or_else(|| maven_path(&format!("{}:{classifier}", library.name)))
                    .ok_or_else(|| format!("无法解析 natives 路径：{}", library.name))?;
                let existing = resolve_existing(ctx, &relative);
                let path = match existing {
                    Some(path) => path,
                    None => {
                        let target = ctx.libraries_root.join(&relative);
                        downloads.push(DownloadItem {
                            url: artifact.url,
                            path: target.clone(),
                            sha1: artifact.sha1,
                            size: artifact.size.unwrap_or(0),
                        });
                        target
                    }
                };
                let exclude = library
                    .extract
                    .as_ref()
                    .and_then(|value| value.exclude.clone())
                    .unwrap_or_default();
                natives_jobs.push((path, exclude));
            }
        }
    }

    let asset_index_id = version
        .asset_index
        .as_ref()
        .map(|value| value.id.clone())
        .or_else(|| version.assets.clone())
        .ok_or_else(|| "版本 JSON 没有 assetIndex".to_string())?;
    let assets_root = ctx.assets_root.clone();
    let asset_index_path = assets_root
        .join("indexes")
        .join(format!("{asset_index_id}.json"));
    let mut asset_index_item: Option<DownloadItem> = None;
    if !asset_index_path.exists() {
        let index = version
            .asset_index
            .as_ref()
            .ok_or_else(|| "版本 JSON 缺少 assetIndex 下载信息".to_string())?;
        asset_index_item = Some(DownloadItem {
            url: index.url.clone(),
            path: asset_index_path.clone(),
            sha1: index.sha1.clone(),
            size: index.size.unwrap_or(0),
        });
    }

    if let Some(logging) = &version.logging {
        if let Some(client_logging) = &logging.client {
            if let Some(file) = &client_logging.file {
                let target = assets_root
                    .join("log_configs")
                    .join(format!("{}.xml", file.id));
                if !target.exists() {
                    downloads.push(DownloadItem {
                        url: file.url.clone(),
                        path: target,
                        sha1: file.sha1.clone(),
                        size: file.size.unwrap_or(0),
                    });
                }
            }
        }
    }

    // 下载阶段。native：资源索引单独先取回（绝大多数启动已缓存，
    // miss 时仅 ~1 MB），随后 client jar、libraries 与几千个资源对象
    // 合成一个大批次并行下载，消除旧两阶段间的串行等待；compat：
    // 完全沿用旧的两阶段顺序。
    let parsed_assets = match pipeline {
        Pipeline::Native => {
            if let Some(item) = &asset_index_item {
                download_one(
                    &client,
                    item,
                    &effective_source,
                    &client_jar_id,
                    pipeline,
                )
                .await?;
            }
            let parsed = parse_asset_index_if_exists(&asset_index_path)?;
            let mut batch = downloads;
            if let Some(parsed) = &parsed {
                batch.extend(build_asset_items(parsed, &assets_root));
            }
            download_all(
                &client,
                batch,
                &effective_source,
                &client_jar_id,
                pipeline,
                report,
            )
            .await?;
            parsed
        }
        Pipeline::Compat => {
            let mut batch = downloads;
            if let Some(item) = asset_index_item {
                batch.push(item);
            }
            download_all(
                &client,
                batch,
                &effective_source,
                &client_jar_id,
                pipeline,
                report,
            )
            .await?;
            let parsed = parse_asset_index_if_exists(&asset_index_path)?;
            if let Some(parsed) = &parsed {
                download_all(
                    &client,
                    build_asset_items(parsed, &assets_root),
                    &effective_source,
                    &client_jar_id,
                    pipeline,
                    report,
                )
                .await?;
            }
            parsed
        }
    };
    if let Some(parsed) = &parsed_assets {
        if parsed.virtual_ || parsed.map_to_resources {
            let virtual_dir = assets_root.join(if parsed.map_to_resources {
                "resources"
            } else {
                "virtual/legacy"
            });
            for (name, object) in &parsed.objects {
                let source = assets_root
                    .join("objects")
                    .join(&object.hash[..2])
                    .join(&object.hash);
                let target = virtual_dir.join(name);
                if !target.exists() && source.exists() {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    fs::copy(&source, &target).map_err(|e| e.to_string())?;
                }
            }
        }
    }

    let natives_dir = ctx.game_dir.join("natives").join(&ctx.version_id);
    if !natives_jobs.is_empty() {
        let marker = natives_dir.join(".aurora-natives");
        // marker 记录 client jar 的 SHA-1：同版本号但 jar 变化（修复重装
        // 等）时自动重解压。旧版 marker 内容固定 "ok"，升级后首次启动会
        // 重解压一次并迁移到新格式；client jar 无 sha1 信息时保持 "ok"。
        let jar_stamp = client_jar_sha.clone().unwrap_or_else(|| "ok".into());
        let stale = match fs::read_to_string(&marker) {
            Ok(content) => content.trim() != jar_stamp,
            Err(_) => true,
        };
        if stale {
            let _ = fs::remove_dir_all(&natives_dir);
            fs::create_dir_all(&natives_dir).map_err(|e| e.to_string())?;
            for (archive, exclude) in &natives_jobs {
                extract_natives(archive, &natives_dir, exclude, report)?;
            }
            fs::write(&marker, jar_stamp).map_err(|e| e.to_string())?;
        }
    }

    let assets_dir = assets_root.display().to_string();
    let natives = natives_dir.display().to_string();
    let libraries_dir = ctx.libraries_root.display().to_string();
    let classpath = if json_provides_client(&version) {
        build_classpath(Some(&client_jar), &classpath)
    } else {
        // 继承型版本（Forge/NeoForge/Fabric）：不放原版 jar，避免模块冲突。
        build_classpath(None, &classpath)
    };
    let mut placeholders: HashMap<&str, String> = HashMap::new();
    placeholders.insert("auth_player_name", ctx.username.clone());
    placeholders.insert("version_name", ctx.version_id.clone());
    placeholders.insert("game_directory", ctx.instance_dir.display().to_string());
    placeholders.insert("assets_root", assets_dir.clone());
    placeholders.insert("assets_index_name", asset_index_id.clone());
    placeholders.insert("auth_uuid", ctx.uuid.clone());
    placeholders.insert("auth_access_token", ctx.access_token.clone());
    placeholders.insert("clientid", ctx.client_id.clone());
    placeholders.insert("auth_xuid", ctx.xuid.clone());
    placeholders.insert("user_type", ctx.user_type.clone());
    placeholders.insert(
        "version_type",
        version
            .version_type
            .clone()
            .unwrap_or_else(|| "release".into()),
    );
    placeholders.insert("natives_directory", natives.clone());
    placeholders.insert("launcher_name", "Aurora".into());
    placeholders.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    placeholders.insert("classpath", classpath.clone());
    placeholders.insert("classpath_separator", ";".into());
    placeholders.insert("library_directory", libraries_dir.clone());
    placeholders.insert("user_properties", "{}".into());
    placeholders.insert("resolution_width", ctx.window_width.to_string());
    placeholders.insert("resolution_height", ctx.window_height.to_string());

    let mut args: Vec<String> = Vec::new();
    if let Some(jvm) = version
        .arguments
        .as_ref()
        .and_then(|value| value.jvm.as_ref())
    {
        for arg in collect_args(jvm, &features) {
            args.push(replace_placeholders(&arg, &placeholders));
        }
    }
    if !args.iter().any(|arg| arg == "-cp" || arg == "-classpath") {
        args.push("-cp".into());
        args.push(classpath.clone());
    }
    args.extend(authlib_args(ctx.authlib.as_ref()));
    args.extend(ctx.ai_args.iter().cloned());
    if !args
        .iter()
        .any(|arg| arg.starts_with("-Djava.library.path="))
    {
        args.push(format!("-Djava.library.path={natives}"));
    }
    if !args
        .iter()
        .any(|arg| arg.starts_with("-Dminecraft.launcher.brand="))
    {
        args.push("-Dminecraft.launcher.brand=Aurora".into());
    }
    if !args
        .iter()
        .any(|arg| arg.starts_with("-Dminecraft.launcher.version="))
    {
        args.push(format!("-Dminecraft.launcher.version={}", env!("CARGO_PKG_VERSION")));
    }
    if let Some(logging) = version
        .logging
        .as_ref()
        .and_then(|value| value.client.as_ref())
    {
        if let (Some(argument), Some(file)) = (&logging.argument, &logging.file) {
            let path = assets_root
                .join("log_configs")
                .join(format!("{}.xml", file.id));
            let arg = argument.replace("${path}", &path.display().to_string());
            if !args.iter().any(|value| value == &arg) {
                args.push(arg);
            }
        }
    }
    // JVM 优化预设（仅 native 管线注入）：收集器组合冲突会让 JVM 直接
    // 拒绝启动，注入前先移除版本 JSON 自带的收集器 flags，再补预设；
    // 额外 JVM 参数随后追加。
    if pipeline == Pipeline::Native && ctx.jvm_optimize {
        if let Some(preset) = gc_preset_args(&ctx.jvm_gc, required_java) {
            const COLLECTORS: [&str; 5] = [
                "-XX:+UseG1GC",
                "-XX:+UseZGC",
                "-XX:+UseSerialGC",
                "-XX:+UseParallelGC",
                "-XX:+UseConcMarkSweepGC",
            ];
            args.retain(|arg| !COLLECTORS.contains(&arg.as_str()));
            for flag in preset {
                if !args.contains(&flag) {
                    args.push(flag);
                }
            }
        }
        for arg in ctx.extra_jvm_args.split_whitespace() {
            args.push(arg.to_string());
        }
        // 固定初始堆：启动期省去多次堆扩容与伴随 GC（详见 heap_args）。
        args.extend(heap_args(ctx.memory_mb));
    } else {
        args.push(format!("-Xmx{}M", ctx.memory_mb.max(512)));
    }
    args.push(
        version
            .main_class
            .clone()
            .ok_or_else(|| "版本 JSON 缺少 mainClass".to_string())?,
    );
    if let Some(game_args) = version
        .arguments
        .as_ref()
        .and_then(|value| value.game.as_ref())
    {
        for arg in collect_args(game_args, &features) {
            args.push(replace_placeholders(&arg, &placeholders));
        }
    } else if let Some(legacy) = &version.minecraft_arguments {
        for arg in legacy.split_whitespace() {
            args.push(replace_placeholders(arg, &placeholders));
        }
    }
    if pipeline == Pipeline::Native {
        for arg in ctx.extra_game_args.split_whitespace() {
            args.push(arg.to_string());
        }
        if ctx.fullscreen {
            args.push("--fullscreen".into());
        }
    }

    report("启动参数已生成");
    Ok(Prepared {
        java: java_path,
        args,
        cwd: ctx.instance_dir.clone(),
    })
}

/// 按字节读取子进程输出并用 UTF-8 有损解码：游戏日志可能混入系统编码字符，
/// `BufRead::lines()` 遇到非法 UTF-8 会提前结束，导致读取线程退出、日志面板停更。
fn pump_lines<R: Read>(
    reader: R,
    output_lines: &std::sync::atomic::AtomicUsize,
    on_line: &(dyn Fn(String) + Send + Sync),
) {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(reader);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                while matches!(buffer.last(), Some(b'\n') | Some(b'\r')) {
                    buffer.pop();
                }
                output_lines.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                on_line(String::from_utf8_lossy(&buffer).into_owned());
            }
            Err(_) => break,
        }
    }
}

pub fn spawn(
    prepared: &Prepared,
    on_line: Arc<dyn Fn(String) + Send + Sync>,
    on_exit: Arc<dyn Fn(Option<i32>) + Send + Sync>,
) -> Result<u32, String> {
    let mut command = Command::new(&prepared.java);
    command
        .args(&prepared.args)
        .current_dir(&prepared.cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut command);
    let mut child = command.spawn().map_err(|e| format!("无法启动 Java：{e}"))?;
    let pid = child.id();
    let output_lines = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let on_line = on_line.clone();
        let output_lines = Arc::clone(&output_lines);
        readers.push(std::thread::spawn(move || {
            pump_lines(stdout, &output_lines, on_line.as_ref());
        }));
    }
    if let Some(stderr) = child.stderr.take() {
        let on_line = on_line.clone();
        let output_lines = Arc::clone(&output_lines);
        readers.push(std::thread::spawn(move || {
            pump_lines(stderr, &output_lines, on_line.as_ref());
        }));
    }
    std::thread::spawn(move || {
        let status = child.wait();
        let code = status.as_ref().ok().and_then(|value| value.code());
        // 等输出线程把最后一批日志交给 on_line，再执行退出回调，避免崩溃检测漏掉末尾的 FATAL 行。
        for handle in readers {
            let _ = handle.join();
        }
        let _ = on_line(format!(
            "[Aurora] 游戏进程已退出：{}",
            status
                .map(|value| value.to_string())
                .unwrap_or_else(|error| error.to_string())
        ));
        // 非零退出但全程没有游戏输出时，给出排查方向而不是只留一个退出码。
        let failed = code.map(|value| value != 0).unwrap_or(true);
        if failed && output_lines.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            let _ = on_line(
                "[Aurora] 进程退出前没有产生任何输出。常见原因：JVM 参数格式错误（例如 -D 缺少 = 值）、                 Java 与实例不兼容、或崩溃发生在日志系统初始化之前；可在实例管理中检查 Java 与内存设置。"
                    .to_string(),
            );
        }
        on_exit(code);
    });
    Ok(pid)
}

pub async fn smoke(ctx: &LaunchContext, seconds: u64) -> Result<String, String> {
    let lines: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let report_lines = lines.clone();
    let prepared = prepare(ctx, &move |message| {
        report_lines.lock().unwrap().push(message.to_string());
    })
    .await?;
    let output = lines.clone();
    let pid = spawn(
        &prepared,
        Arc::new(move |line| {
            let mut output = output.lock().unwrap();
            if output.len() < 400 {
                output.push(line);
            }
        }),
        Arc::new(|_| {}),
    )?;
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    let mut command = Command::new("taskkill");
    command.args(["/PID", &pid.to_string(), "/T", "/F"]);
    hide_console(&mut command);
    let _ = command.output();
    let lines = lines.lock().unwrap().clone();
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jna_version_drops_the_mojang_suffix() {
        // Maven 上没有 `5.19.1-mojang` 这个坐标，aar 要找的是 `-` 前的主干版本。
        let classpath = vec![
            "/game/libraries/org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang.jar".to_string(),
            "/game/libraries/net/java/dev/jna/jna/5.19.1-mojang/jna-5.19.1-mojang.jar".to_string(),
        ];
        assert_eq!(jna_version_from_classpath(&classpath).as_deref(), Some("5.19.1"));
        // 反斜杠（桌面上跑同一段代码时）与没有 jna 两种情况都要有结论。
        let windows = vec!["C:\\game\\libraries\\net\\java\\dev\\jna\\jna\\5.13.0\\jna-5.13.0.jar".to_string()];
        assert_eq!(jna_version_from_classpath(&windows).as_deref(), Some("5.13.0"));
        assert_eq!(jna_version_from_classpath(&[]), None);
    }

    #[test]
    fn jna_aar_candidates_are_plain_maven_paths() {
        let urls = jna_aar_candidates("5.19.1");
        assert_eq!(urls.len(), 3);
        for url in &urls {
            assert!(
                url.ends_with("net/java/dev/jna/jna/5.19.1/jna-5.19.1.aar"),
                "坐标拼错：{url}"
            );
        }
    }

    #[test]
    fn natives_zip_prefers_the_measured_fast_source() {
        // 顺序就是这一条的判据：Gitee 仓库副本在前（真机 1,356,013 B/s），分发站在后
        // （同一台机 33,309 B/s，120 s 下不完 6 MiB）。两条都指向仓里真实存在的路径，
        // 不再摆必 404 的形状断言。
        let urls = android_natives_candidates("arm64-v8a");
        assert_eq!(
            urls,
            vec![
                "https://gitee.com/xcqmtd/aurora-launcher-android/raw/main/server/distribution-site/download/runtimes/android/aurora-natives-arm64-v8a.zip".to_string(),
                "https://aurora.qlm.org.cn/download/runtimes/android/aurora-natives-arm64-v8a.zip".to_string(),
            ]
        );
        for url in android_natives_candidates("armeabi-v7a") {
            assert!(url.ends_with("aurora-natives-armeabi-v7a.zip"), "{url}");
        }
    }

/// 真机验证过的 26.4.1 预检名单：起 JVM 之前要逐个 dlopen 的十颗。顺序按真机 crash report 的 `Loading order` 字段
/// （`OpenAL,SDL,spvc,freetype,OpenGL,shaderc,STB`），`libjnidispatch.so` 再往前——
/// `NativeLibrariesBootstrap.loadLibraries` 第一件正事是无条件 `loadJNA()`，它在
/// `liblwjgl.so` 之前；`liblwjgl_opengl.so` / `liblwjgl_stb.so` 排在 core 之后，
/// 因为 OpenGL 和 STB 是最后两个 loader。
///
/// `liblwjgl_vma.so` 是 test12 真机加进来的：`loadLibraries()` 那八个名字（SDL/OpenGL/OpenAL/
/// STB/freetype/shaderc/spvc/vma）经 `Collections.shuffle` 打乱后逐个 load，vma 也在其中，
/// 缺它当场就是 `UnsatisfiedLinkError: Failed to locate library: liblwjgl_vma.so`，
/// 栈顶 `NativeLibrariesBootstrap.loadVma(…:348)` → `org.lwjgl.util.vma.Vma.<clinit>`。
///
/// 这十颗 loader 六颗致命（只有 `tryLoadingVulkan()` 自己 catch Throwable），所以缺哪颗都
/// 会伪装成「游戏启动失败」。缺库这件事在启动器里就该说清楚：库文件是启动器给的。
const VERIFIED_2641_PRECHECK: &[&str] = &[
    "libjnidispatch.so",
    "libopenal.so",
    "libSDL3.so",
    "libspirv-cross.so",
    "libfreetype.so",
    "liblwjgl.so",
    "libshaderc.so",
    "liblwjgl_opengl.so",
    "liblwjgl_stb.so",
    "liblwjgl_vma.so",
];

    /// 版本 JSON 里 26.4.1 的 LWJGL 模块清单（真机 test24 跑通过的那一份）。
    /// 三张表现在都从这种清单推，所以「推出来的结果」必须等于「真机验证过的那份名单」——
    /// 这条断言就是那件事的凭据，改表的人要是把顺序或名字动了，这里会先响。
    const V2641: &[&str] = &[
        "org.lwjgl:lwjgl:3.4.3-mojang",
        "org.lwjgl:lwjgl-opengl:3.4.3-mojang",
        "org.lwjgl:lwjgl-openal:3.4.3-mojang",
        "org.lwjgl:lwjgl-sdl:3.4.3-mojang",
        "org.lwjgl:lwjgl-stb:3.4.3-mojang",
        "org.lwjgl:lwjgl-freetype:3.4.3-mojang",
        "org.lwjgl:lwjgl-shaderc:3.4.3-mojang",
        "org.lwjgl:lwjgl-spvc:3.4.3-mojang",
        "org.lwjgl:lwjgl-vma:3.4.3-mojang",
        "org.lwjgl:lwjgl-vulkan:3.4.3-mojang",
        "org.lwjgl:lwjgl-jemalloc:3.4.3-mojang",
        "net.java.dev.jna:jna:5.17.0",
        "com.mojang:text2speech:1.18.0",
    ];

    #[test]
    fn native_face_reproduces_the_verified_2641_tables() {
        use crate::android_renderer::WindowBackend;
        let face = android_native_face(
            WindowBackend::from_jars(V2641.iter().copied()),
            V2641.iter().copied(),
        );
        assert_eq!(face.backend, WindowBackend::Sdl);
        assert_eq!(face.precheck, VERIFIED_2641_PRECHECK.to_vec());
        assert_eq!(
            face.bundled,
            vec![
                "liblwjgl.so",
                "liblwjgl_opengl.so",
                "liblwjgl_stb.so",
                "liblwjgl_vma.so",
                "libflite.so",
                "libflite_cmu_us_kal16.so",
            ]
        );
        // 六颗实体库的属性键（spirv_tools 那条算在 shaderc 模块下，所以是六而不是五）。
        assert_eq!(face.libname_keys.len(), 6, "{:?}", face.libname_keys);
        assert!(face.egl_props, "26.3+ 真机验的就是 contextAPI=EGL 这条路");
        // 版本号只进日志，但它来自清单，写错就说明解析换了形状没跟上。
        assert!(face.label.contains("3.4.3-mojang"), "{}", face.label);
    }

    #[test]
    fn native_face_follows_older_generations() {
        use crate::android_renderer::WindowBackend;
        // 1.13.2：lwjgl 3.1.6 + glfw，没有 freetype/shaderc/spvc/vma/vulkan，也没有 sdl。
        let v1132 = [
            "org.lwjgl:lwjgl:3.1.6",
            "org.lwjgl:lwjgl-opengl:3.1.6",
            "org.lwjgl:lwjgl-openal:3.1.6",
            "org.lwjgl:lwjgl-glfw:3.1.6",
            "org.lwjgl:lwjgl-stb:3.1.6",
            "org.lwjgl:lwjgl-jemalloc:3.1.6",
            "net.java.dev.jna:jna:5.13.0",
        ];
        let face = android_native_face(WindowBackend::from_jars(v1132.iter().copied()), v1132.iter().copied());
        assert_eq!(face.backend, WindowBackend::Glfw);
        assert_eq!(
            face.precheck,
            vec![
                "libopenal.so",
                "liblwjgl.so",
                "liblwjgl_opengl.so",
                "liblwjgl_stb.so",
            ],
            "那一代没有 freetype/shaderc/spvc/vma，硬按 26.4.1 的名单拦就是凭空加墙"
        );
        assert!(
            !face.precheck.iter().any(|n| *n == "libjnidispatch.so"),
            "JNA 只在 SDL 那一代是必死项"
        );
        // 窗口层那一颗要随 APK 复制进这个目录——`glfw_candidates` 探的第一站就是它，
        // 名单里没有这颗的话 1.13.2 永远停在「缺窗口层」（26.4.1 那条用例反过来钉它不该出现）。
        assert_eq!(
            face.bundled,
            vec![
                "liblwjgl.so",
                "liblwjgl_opengl.so",
                "liblwjgl_stb.so",
                "libglfw.so",
            ],
            "glfw 那一代的窗口层由我们的 libglfw.so 顶掉 Mojang 那颗 glibc 库"
        );
        assert!(!face.egl_props, "3.1.6 的清单里没有 lwjgl-egl 模块");
        assert_eq!(
            face.libname_keys,
            vec!["org.lwjgl.libname", "org.lwjgl.openal.libname"]
        );

        // 1.7.10 / 1.12.2：LWJGL 2，一个 LWJGL 3 的名字都没有。
        let v1710 = [
            "org.lwjgl.lwjgl:lwjgl:2.9.1",
            "org.lwjgl.lwjgl:lwjgl_util:2.9.1",
            "org.lwjgl.lwjgl:lwjgl-platform:2.9.1:natives-linux",
            "net.java.dev.jna:jna:3.4.0",
        ];
        let face = android_native_face(WindowBackend::from_jars(v1710.iter().copied()), v1710.iter().copied());
        assert_eq!(face.backend, WindowBackend::Lwjgl2);
        assert!(face.precheck.is_empty(), "{:?}", face.precheck);
        assert!(face.bundled.is_empty(), "{:?}", face.bundled);
        assert!(face.libname_keys.is_empty(), "{:?}", face.libname_keys);
        assert!(!face.egl_props);
        // `lwjgl-platform` 的 natives 分类器不能把 `liblwjgl.so` 算进 LWJGL 3 那一代。
        assert!(face.label.starts_with("LWJGL 2.9.1"), "{}", face.label);
    }

    #[test]
    fn lwjgl_core_component_only_for_cross_version_generations() {
        // APK 里那份就是 3.4.3 编的，版本号对得上就别再下一遍（`-mojang` 是 fork 的构建标记，
        // 上游源码树里没这个名字，所以它算同一个版本段）。
        assert!(!lwjgl_core_component_needed("3.4.3"));
        assert!(!lwjgl_core_component_needed("3.4.3-mojang"));
        // 带分类器的那一形也必须认：26.2 的 JSON 里 `org.lwjgl:lwjgl` 只有 `3.4.1:natives-linux`
        // 与 `3.4.1:unsafe`，裸主坐标那条不存在。同理会剥出 3.4.3 而不是当成脏值放弃。
        assert!(lwjgl_core_component_needed("3.4.1:natives-linux"));
        assert_eq!(lwjgl_core_component_stem("3.4.1:natives-linux").as_deref(), Some("3.4.1"));
        assert!(!lwjgl_core_component_needed("3.4.3-mojang:natives-linux"));
        assert_eq!(lwjgl_core_component_stem("3.4.3-mojang:natives-linux").as_deref(), Some("3.4.3"));
        // 逐名实测里每一档都比对照多缺一截，都得现取：3.4.1 缺 4 颗 JNI.invoke*，
        // 3.3.x 缺 40–46 颗 core + 6 颗 stb，3.1.6 的 opengl 缺 1,162 颗。
        for need in ["3.4.1", "3.3.1", "3.3.2", "3.3.3", "3.2.2", "3.1.6"] {
            assert!(lwjgl_core_component_needed(need), "{need} 该取组件包");
        }
        // LWJGL 2 那一代的坐标也叫 `lwjgl`（1.7.10 是 2.9.1），但组件包通道只编 LWJGL 3，
        // 认出去就是下一条永远 404 的 URL。
        for no in ["", "2.9.1", "2.9.4-nightly-20150209", "?", "lwjgl", "3", "3.3.1/../evil"] {
            assert!(!lwjgl_core_component_needed(no), "{no} 不该取组件包");
            assert!(android_lwjgl_core_candidates(no, "arm64-v8a").is_empty());
        }
        // 同一个 tag 的几种写法必须归一到同一个键，否则下载用的 stamp 名与启动前查的对不上。
        for same in [
            "3.3.1",
            "3.3.1:natives-linux",
            "3.3.1-natives-linux",
            "3.3.1-snapshot-20230728",
        ] {
            assert_eq!(
                lwjgl_core_component_stem(same).as_deref(),
                Some("3.3.1"),
                "{same} 该归到 3.3.1"
            );
        }
        assert_eq!(lwjgl_core_component_stem("3.4.3-mojang:natives-linux").as_deref(), Some("3.4.3"));
        assert_eq!(lwjgl_core_component_stem("3."), None);
    }

    #[test]
    fn lwjgl_core_component_urls_and_stamp_are_version_scoped() {
        let urls = android_lwjgl_core_candidates("3.3.1", "arm64-v8a");
        assert_eq!(urls.len(), 2, "快源在前、自家分发站兜底，和 gl4es 同一顺序");
        assert!(urls[0].starts_with("https://gitee.com/"), "{}", urls[0]);
        for url in &urls {
            assert!(url.ends_with("aurora-lwjglcore-3.3.1-arm64-v8a.zip"), "{url}");
        }
        // stamp 带版本号：同一个实例升到别的 MC 版本时，旧 stamp 不能让它以为已经就位。
        assert_eq!(
            lwjgl_core_stamp_name("3.3.1", "arm64-v8a"),
            ".aurora-lwjglcore-3.3.1-arm64-v8a.json"
        );
        assert_ne!(
            lwjgl_core_stamp_name("3.3.1", "arm64-v8a"),
            lwjgl_core_stamp_name("3.2.2", "arm64-v8a")
        );
        // 组件包顶掉的正是随 APK 复制的那三颗，第四颗 vma 不在这张表里（它跟着 VMA 而不是 JNI 面）。
        assert_eq!(
            LWJGL_CORE_COMPONENT_LIBS,
            ["liblwjgl.so", "liblwjgl_opengl.so", "liblwjgl_stb.so"]
        );
        assert!(!LWJGL_CORE_COMPONENT_LIBS.contains(&"liblwjgl_vma.so"));
        let face = android_native_face(
            crate::android_renderer::WindowBackend::from_jars(V2641.iter().copied()),
            V2641.iter().copied(),
        );
        for name in LWJGL_CORE_COMPONENT_LIBS {
            assert!(face.bundled.contains(name), "{name} 不在随 APK 复制的名单里");
        }
    }

    #[test]
    fn lwjgl_core_component_ready_needs_the_matching_stamp() {
        // 目录不存在 → 一律没就位；这一步是 `boot_android` 跳过 APK 复制的唯一依据，
        // 判错方向的话组件包白下一遍，真机看到的还是 3.4.3 那颗。
        let dir = std::env::temp_dir().join(format!(
            "aurora-lwjglcore-stamp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        assert!(!android_lwjgl_core_ready(&dir, "arm64-v8a", "3.3.1"));
        assert!(!android_lwjgl_core_ready(&dir, "arm64-v8a", "2.9.1"));
        std::fs::create_dir_all(&dir).unwrap();
        // 只有 stamp 没有实体文件也不算就位（`component_already_ready` 逐颗看大小）。
        std::fs::write(
            dir.join(lwjgl_core_stamp_name("3.3.1", "arm64-v8a")),
            r#"{"abi":"arm64-v8a","files":[{"name":"liblwjgl.so","size":999999,"sha256":"x"}]}"#,
        )
        .unwrap();
        assert!(
            !android_lwjgl_core_ready(&dir, "arm64-v8a", "3.3.1"),
            "缺文件的 stamp 不该让启动器跳过 APK 那一份"
        );
        // 齐了才算就位：写一颗对得上大小的文件进去。
        std::fs::write(dir.join("liblwjgl.so"), vec![0u8; 999_999]).unwrap();
        assert!(android_lwjgl_core_ready(&dir, "arm64-v8a", "3.3.1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifact_token_reads_both_shapes() {
        // 缺库清单里是 maven 坐标，classpath 里是文件名，两种都要认。
        assert_eq!(artifact_token("org.lwjgl:lwjgl-opengl:3.4.1"), "lwjgl-opengl");
        assert_eq!(
            artifact_token("org.lwjgl:lwjgl:3.4.3-mojang:natives-linux"),
            "lwjgl"
        );
        assert_eq!(
            artifact_token("/repo/org/lwjgl/lwjgl-opengl/3.4.1/lwjgl-opengl-3.4.1.jar"),
            "lwjgl-opengl"
        );
        // 「第一个 -数字」这条不能把 lwjgl3ify 切成 lwjgl：它在 1.20.x 实例里是真的会出现。
        assert_eq!(artifact_token("lwjgl3ify-2.5.jar"), "lwjgl3ify");
        assert_eq!(artifact_token("lwjgl_util-2.9.1.jar"), "lwjgl_util");
    }

    #[test]
    fn lwjgl_lib_props_only_point_at_files_that_exist() {
        let root = std::env::temp_dir().join("aurora-lwjgl-props");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = root.to_string_lossy().to_string();
        let all: Vec<&str> = LWJGL_LIB_PROPS.iter().map(|(prop, _, _)| *prop).collect();
        let props = lwjgl_lib_props(&dir, &all);
        // 空目录里只该剩 DebugLoader 一条：绝对路径属性会把 Library.loadSystem 逼进
        // 「METHOD 1: absolute path，不兜底」那条支路，指向不存在的文件比不发属性更糟。
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].0, "org.lwjgl.util.DebugLoader");

        for name in ["libopenal.so", "libshaderc.so", "liblwjgl.so"] {
            fs::write(root.join(name), b"\x7fELFfake").unwrap();
        }
        let props = lwjgl_lib_props(&dir, &all);
        let got: HashMap<String, String> = props.into_iter().collect();
        assert_eq!(
            got.get("org.lwjgl.openal.libname").map(|s| s.as_str()),
            Some(root.join("libopenal.so").to_string_lossy().as_ref())
        );
        assert_eq!(
            got.get("org.lwjgl.shaderc.spirv_tools.libname"),
            None,
            "没落位的库不该下发属性"
        );
        assert!(got.contains_key("org.lwjgl.libname"));

        // 这一代不认的键，文件在也不下发：LWJGL 2 传空表进来就只剩 DebugLoader，
        // 1.13.2 那类没有 shaderc 模块的清单也一样（属性是给错的，比不给更难查）。
        let none: Vec<&str> = Vec::new();
        assert_eq!(
            lwjgl_lib_props(&dir, &none)
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            vec!["org.lwjgl.util.DebugLoader"]
        );
        let no_shaderc = ["org.lwjgl.libname", "org.lwjgl.openal.libname"];
        let got: Vec<String> = lwjgl_lib_props(&dir, &no_shaderc)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert!(!got.contains(&"org.lwjgl.shaderc.libname".to_string()), "{:?}", got);
        let _ = fs::remove_dir_all(&root);
    }

    /// 按 `*-pack.sh` 的形状现造一份组件包：条目平铺在根上，`manifest.json` 放最后。
    /// `tamper` 把清单里的哈希改错，用来验「整包作废」那条路。
    fn fake_component_zip(entries: &[(&str, &[u8])], abi: &str, tamper: bool) -> Vec<u8> {
        let files: Vec<Value> = entries
            .iter()
            .map(|(name, blob)| {
                serde_json::json!({
                    "name": name,
                    "size": blob.len(),
                    "sha256": if tamper { "0".repeat(64) } else { sha256_hex(blob) },
                })
            })
            .collect();
        let manifest = serde_json::json!({ "abi": abi, "component": "gl4es", "files": files });
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, blob) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(blob).unwrap();
        }
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn renderer_component_pack_lands_where_the_tier_looks() {
        use crate::android_renderer::{prefix_roots, PROFILES};
        let root = std::env::temp_dir().join("aurora-gl4es-pack");
        let _ = fs::remove_dir_all(&root);
        let store = root.join("android-runtime");
        let dir = renderer_lib_dir(&store);
        let stamp = gl4es_stamp_name("arm64-v8a");
        let lib: &[u8] = b"\x7fELF\x02\x01\x00\x00 fake gl4es";
        let lic: &[u8] = b"MIT text";
        let abi = "arm64-v8a";

        let zip = fake_component_zip(&[("libGL.so.1", lib), ("LICENSE.gl4es", lic)], abi, false);
        let report = install_component_zip(&zip, abi, &dir, &stamp, "渲染层组件包").unwrap();
        assert!(report.contains("2 颗"), "{report}");
        assert_eq!(fs::read(dir.join("libGL.so.1")).unwrap(), lib);

        // 这一条就是「落位」这件事的凭据：档位表里 `needs` 的相对路径是照着 `prefix_roots` 的根写的，
        // 装包的目录必须让那颗文件被探到。两边任一边挪动，这里先响——上一版脚本注释写的是
        // `renderer/gl4es/lib`，照那份放文件的话这一档永远探不到，日志只会说「缺桌面 GL」。
        let profile = PROFILES.iter().find(|p| p.id == "gl4es").unwrap();
        let roots = prefix_roots(&store.to_string_lossy(), None);
        for rel in profile.needs {
            assert!(
                roots.iter().any(|r| r.join(rel).is_file()),
                "档位 gl4es 要 {}，装完之后根目录 {:?} 里没有",
                rel,
                roots
            );
        }
        // 环境变量模板里的 `{prefix}` 展开成根目录，不是展开成命中的文件，所以这条也要指同一个文件。
        for (key, template) in profile.env {
            if !template.contains("{prefix}") {
                continue;
            }
            let joined = roots[0].join(template.replace("{prefix}", "").trim_start_matches('/'));
            assert!(joined.is_file(), "{key} 指向 {}", joined.display());
        }
        assert_eq!(
            component_already_ready(&dir, &stamp).map(|(count, total)| (count, total)),
            Some((2, (lib.len() + lic.len()) as u64)),
            "stamp 要最后写，写完才算就位"
        );

        // 哈希对不上：整包作废，既不落文件也不给 stamp（否则下一轮把半套当「已就位」）。
        let dir2 = renderer_lib_dir(&root.join("other"));
        let bad = fake_component_zip(&[("libGL.so.1", lib)], abi, true);
        let err = install_component_zip(&bad, abi, &dir2, &stamp, "渲染层组件包").unwrap_err();
        assert!(err.contains("哈希不符"), "{err}");
        assert!(!dir2.join("libGL.so.1").exists(), "坏包不许留下文件");
        assert!(component_already_ready(&dir2, &stamp).is_none());

        // 条目名带路径的一律拒绝，尤其是 `..`：校验只管内容对不对，不管条目想写到哪儿去。
        for name in ["../evil.so", "lib/evil.so", "sub\\evil.so"] {
            let evil = fake_component_zip(&[(name, lib)], abi, false);
            let err = install_component_zip(&evil, abi, &dir2, &stamp, "渲染层组件包").unwrap_err();
            assert!(err.contains("不安全的条目名"), "{name} → {err}");
            assert!(!root.join("evil.so").exists(), "{name} 落到了目录外面");
        }

        // abi 对不上同样拦：arm 那颗的 ELF 类不同，装进 arm64 的目录只会在预检里伪装成「库损坏」。
        let wrong_abi = fake_component_zip(&[("libGL.so.1", lib)], "armeabi-v7a", false);
        let err = install_component_zip(&wrong_abi, abi, &dir2, &stamp, "渲染层组件包").unwrap_err();
        assert!(err.contains("本机要"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn part_paths_stay_unique_per_target() {
        // 官方运行时清单里 java.exe / java.dll 这类同主名文件会并行下载，
        // 临时名若替换掉原后缀就会撞车（先完成的一方 rename 走，另一方 error 2）。
        let dir = PathBuf::from("runtime/bin");
        let exe = part_path(&dir.join("java.exe"));
        let dll = part_path(&dir.join("java.dll"));
        assert_ne!(exe, dll);
        assert_eq!(exe.file_name().unwrap().to_string_lossy(), "java.exe.aurora.part");
        assert_eq!(dll.file_name().unwrap().to_string_lossy(), "java.dll.aurora.part");
        // 无后缀文件也要有稳定临时名。
        assert_eq!(
            part_path(&PathBuf::from("objects/cd/cd1234")).file_name().unwrap().to_string_lossy(),
            "cd1234.aurora.part"
        );
    }

    #[test]
    fn gc_presets_follow_settings_and_java() {
        // g1：完整预设，实验选项解锁开关必须在前。
        let g1 = gc_preset_args("g1", 21).unwrap();
        assert!(g1.contains(&"-XX:+UseG1GC".to_string()));
        assert!(g1.contains(&"-XX:MaxGCPauseMillis=50".to_string()));
        assert!(g1.contains(&"-Dfml.ignoreInvalidMinecraftCertificates=true".to_string()));
        let unlock = g1
            .iter()
            .position(|arg| arg == "-XX:+UnlockExperimentalVMOptions")
            .unwrap();
        let experimental = g1
            .iter()
            .position(|arg| arg.starts_with("-XX:G1NewSizePercent"))
            .unwrap();
        assert!(unlock < experimental);
        // 内存与启动调优 flags（G1）。
        for flag in [
            "-XX:G1HeapRegionSize=16M",
            "-XX:+ParallelRefProcEnabled",
            "-XX:+UseStringDeduplication",
            "-XX:MetaspaceSize=256M",
            "-XX:+DisableExplicitGC",
        ] {
            assert!(g1.contains(&flag.to_string()), "G1 预设缺少 {flag}");
        }
        // off：不注入。
        assert!(gc_preset_args("off", 21).is_none());
        // zgc：21+ 带 ZGenerational；老 JVM（Java 8）回退 G1。
        let zgc21 = gc_preset_args("zgc", 21).unwrap();
        assert!(zgc21.contains(&"-XX:+UseZGC".to_string()));
        assert!(zgc21.contains(&"-XX:+ZGenerational".to_string()));
        // ZGC 只加 metaspace 预分配，无 G1 专属 flags。
        assert!(zgc21.contains(&"-XX:MetaspaceSize=256M".to_string()));
        assert!(!zgc21.contains(&"-XX:+UseStringDeduplication".to_string()));
        let zgc17 = gc_preset_args("zgc", 17).unwrap();
        assert!(zgc17.contains(&"-XX:+UseZGC".to_string()));
        assert!(!zgc17.contains(&"-XX:+ZGenerational".to_string()));
        assert_eq!(
            gc_preset_args("zgc", 8).unwrap(),
            gc_preset_args("g1", 8).unwrap()
        );
    }

    #[test]
    fn heap_args_scale_with_memory_setting() {
        // -Xms = Xmx/2，夹在 512..2048：默认 4096 → Xms 2048；小内存
        // 1024 → Xms 512；上限 32768 → Xms 2048。
        let args = heap_args(4096);
        assert_eq!(args, vec!["-Xmx4096M".to_string(), "-Xms2048M".to_string()]);
        assert_eq!(heap_args(1024), vec!["-Xmx1024M".to_string(), "-Xms512M".to_string()]);
        assert_eq!(heap_args(32768), vec!["-Xmx32768M".to_string(), "-Xms2048M".to_string()]);
        assert_eq!(heap_args(512), vec!["-Xmx512M".to_string(), "-Xms512M".to_string()]);
    }

    #[test]
    fn pipeline_mode_parsing() {
        assert_eq!(pipeline_of("native"), Pipeline::Native);
        assert_eq!(pipeline_of("compat"), Pipeline::Compat);
        // 未知值一律回落 native（设置项已做白名单归一，这里只是防御）。
        assert_eq!(pipeline_of(""), Pipeline::Native);
        assert_eq!(pipeline_of("whatever"), Pipeline::Native);
    }

    #[test]
    fn maven_path_matches_repository_layout() {
        assert_eq!(
            maven_path("net.fabricmc:fabric-loader:0.16.0"),
            Some("net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar".into())
        );
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.3.1:natives-windows"),
            Some("org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1-natives-windows.jar".into())
        );
        assert_eq!(maven_path("broken"), None);
    }

    #[test]
    fn vanilla_library_items_skip_present_and_denied() {
        // 不断言 os.name 相关的取舍：host_os_name() 随构建机器变，写死 windows/linux
        // 的断言会在另一种 runner 上假失败。这里只测与宿主无关的三条。
        let root = std::env::temp_dir().join("aurora-vanilla-items");
        let libs = root.join("libraries");
        let _ = fs::remove_dir_all(&root);
        let json = r#"{
          "id":"1.21.1",
          "libraries":[
            {"name":"com.mojang:present:1.0","downloads":{"artifact":{"path":"com/mojang/present/1.0/present-1.0.jar","url":"https://libraries.minecraft.net/com/mojang/present/1.0/present-1.0.jar","sha1":"aa","size":7}}},
            {"name":"org.lwjgl:lwjgl:3.4.3-mojang","downloads":{"artifact":{"path":"org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang.jar","url":"https://libraries.minecraft.net/org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang.jar","size":4096}}},
            {"name":"net.java.dev.jna:jna-platform:5.13.0","rules":[{"action":"deny"}]},
            {"name":"io.netty:netty-all:4.1.97.Final"}
          ]
        }"#;
        let present = libs.join("com/mojang/present/1.0/present-1.0.jar");
        fs::create_dir_all(present.parent().unwrap()).unwrap();
        fs::write(&present, b"1234567").unwrap();
        let items = vanilla_library_items(json, &libs).unwrap();
        let names: Vec<String> = items
            .iter()
            .map(|item| {
                item.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert!(
            !names.iter().any(|name| name == "present-1.0.jar"),
            "磁盘上已有的库不该再下一次：{names:?}"
        );
        assert!(
            !names.iter().any(|name| name.contains("jna-platform")),
            "无 os 限定的 deny 规则要生效：{names:?}"
        );
        assert!(names.iter().any(|name| name == "lwjgl-3.4.3-mojang.jar"));
        // 没有 downloads 的库退回 maven 坐标布局，仍然要能落对路径。
        assert!(
            names
                .iter()
                .any(|name| name == "netty-all-4.1.97.Final.jar"),
            "缺 downloads 时应按 maven_path 组装：{names:?}"
        );
        let lwjgl = items
            .iter()
            .find(|item| {
                item.path
                    .file_name()
                    .map(|value| value.to_string_lossy() == "lwjgl-3.4.3-mojang.jar")
                    .unwrap_or(false)
            })
            .unwrap();
        assert_eq!(lwjgl.size, 4096);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mirror_maps_mojang_hosts() {
        assert_eq!(
            mirror_url(
                "https://resources.download.minecraft.net/ab/abcdef",
                "1.20.1"
            ),
            Some("https://bmclapi2.bangbang93.com/assets/ab/abcdef".into())
        );
        assert_eq!(
            mirror_url("https://libraries.minecraft.net/a/b/c.jar", "1.20.1"),
            Some("https://bmclapi2.bangbang93.com/maven/a/b/c.jar".into())
        );
        assert!(mirror_url("https://example.com/a", "1.20.1").is_none());
    }

    #[test]
    fn rules_respect_host_os_and_features() {
        // host_os_name 从这一版起跟着宿主平台走（安卓的 JVM 把 os.name 报成 Linux，
        // 只认 windows 会把 linux 专属库整批判掉），所以断言也必须按宿主算：写死
        // "windows" 的话，同一份正确实现在 GitHub 的 Linux runner 上就是红的。
        let features = HashMap::new();
        let here = host_os_name();
        // Mojang 的 os.name 只有 windows / osx / linux，取一个不是宿主的就够。
        let other = if here == "linux" { "windows" } else { "linux" };
        let rule = |action: &str, name: &str| Rule {
            action: action.into(),
            os: Some(OsRule {
                name: Some(name.into()),
                arch: None,
            }),
            features: None,
        };
        assert!(rules_allow(&Some(vec![rule("allow", here)]), &features));
        assert!(!rules_allow(&Some(vec![rule("allow", other)]), &features));
        assert!(!rules_allow(&Some(vec![rule("disallow", here)]), &features));
        // feature 规则与宿主无关：最后一条匹配的说了算，和官方 launcher 一致。
        let mut demo = HashMap::new();
        demo.insert("is_demo_user".to_string(), true);
        assert!(rules_allow(
            &Some(vec![Rule {
                action: "allow".into(),
                os: None,
                features: Some(demo.clone()),
            }]),
            &demo,
        ));
        assert!(!rules_allow(&Some(vec![Rule {
            action: "allow".into(),
            os: None,
            features: Some(demo),
        }]), &features,));
    }

    #[test]
    fn placeholders_are_replaced() {
        let mut map = HashMap::new();
        map.insert("auth_player_name", "Steve".to_string());
        map.insert("classpath", "a.jar;b.jar".to_string());
        assert_eq!(
            replace_placeholders("--username ${auth_player_name} -cp ${classpath}", &map),
            "--username Steve -cp a.jar;b.jar"
        );
    }

    #[test]
    fn json_provides_client_detection() {
        let mk = |name: &str| Library {
            name: name.into(),
            downloads: None,
            natives: None,
            rules: None,
            extract: None,
            url: None,
        };
        let vanilla = |libs: Vec<Library>| VersionJson {
            inherits_from: None,
            libraries: Some(libs),
            ..Default::default()
        };
        let inherited = |main_class: &str, libs: Vec<Library>| VersionJson {
            inherits_from: Some("1.20.1".into()),
            main_class: Some(main_class.into()),
            libraries: Some(libs),
            ..Default::default()
        };
        // 原版 JSON：需要放原版 jar
        assert!(json_provides_client(&vanilla(vec![mk("com.google.code.gson:gson:2.10")])));
        assert!(json_provides_client(&vanilla(vec![])));
        // Forge/NeoForge/Cleanroom：BootstrapLauncher/modlauncher 自己装配
        // 客户端，原版 jar 绝不能上 classpath（_1._20._1 模块冲突）。
        assert!(!json_provides_client(&inherited(
            "net.minecraftforge.bootstrap.BootstrapLauncher",
            vec![mk("net.minecraftforge:forge:1.20.1-47.4.28:universal")],
        )));
        assert!(!json_provides_client(&inherited(
            "cpw.mods.bootstraplauncher.BootstrapLauncher",
            vec![],
        )));
        assert!(!json_provides_client(&inherited(
            "cpw.mods.modlauncher.Launcher",
            vec![],
        )));
        assert!(!json_provides_client(&inherited(
            "com.cleanroommc.bootstrap.BootstrapLauncher",
            vec![],
        )));
        // Fabric/LegacyFabric（Knot）：游戏定位器扫描 classpath 找原版 jar，
        // 必须放（误当 Forge 处理会导致 couldn't locate the game）。
        assert!(json_provides_client(&inherited(
            "net.fabricmc.loader.impl.launch.knot.KnotClient",
            vec![mk("net.fabricmc:fabric-loader:0.16.0")],
        )));
        assert!(json_provides_client(&inherited(
            "net.fabricmc.loader.impl.launch.knot.KnotClient",
            vec![
                mk("net.fabricmc:fabric-loader:0.16.0"),
                mk("net.minecraft:client:1.20.1"),
            ],
        )));
        // 老 Forge/LiteLoader（Launchwrapper）与 OptiFine（原版 mainClass）
        // 同样需要原版 jar。
        assert!(json_provides_client(&inherited(
            "net.minecraft.launchwrapper.Launch",
            vec![mk("net.minecraftforge:forge:1.12.2-14.23.5.2859")],
        )));
        assert!(json_provides_client(&inherited(
            "net.minecraft.client.main.Main",
            vec![mk("optifine:OptiFine:HD_U_I6")],
        )));
    }

    #[test]
    fn missing_version_json_names_probed_paths() {
        let probed = vec![
            PathBuf::from("D:/aurora/instances/a/game/versions/1.21.1/1.21.1.json"),
            PathBuf::from("D:/aurora/shared/versions/1.21.1/1.21.1.json"),
        ];
        let top = missing_version_message("1.21.1", 0, &probed);
        assert!(top.contains("安装游戏版本或加载器"), "{top}");
        assert!(top.contains("instances/a/game"), "{top}");
        assert!(top.contains("shared/versions"), "{top}");
        let inherited = missing_version_message("1.20.1", 1, &probed);
        assert!(inherited.contains("重新安装依赖它的加载器"), "{inherited}");
        assert!(!inherited.contains("还没装上这个版本"), "{inherited}");
    }

    #[test]
    fn merged_inherited_version_keeps_inherits_from() {
        let mk = |name: &str| Library {
            name: name.into(),
            downloads: None,
            natives: None,
            rules: None,
            extract: None,
            url: None,
        };
        let vanilla = VersionJson {
            id: "1.20.1".into(),
            inherits_from: None,
            libraries: Some(vec![mk("com.google.code.gson:gson:2.10")]),
            ..Default::default()
        };
        let child = VersionJson {
            id: "1.20.1-forge-47.4.28".into(),
            inherits_from: Some("1.20.1".into()),
            main_class: Some("cpw.mods.bootstraplauncher.BootstrapLauncher".into()),
            libraries: Some(vec![mk("net.minecraftforge:forge:1.20.1-47.4.28:universal")]),
            ..Default::default()
        };
        // 真实启动路径是 load_version -> merge_child -> json_provides_client；
        // 合并后必须保留继承标记与 forge 的 mainClass，否则原版 jar 会被
        // 放上 classpath，重新触发 _1._20._1 模块冲突。
        let merged = merge_child(vanilla, child);
        assert_eq!(merged.inherits_from.as_deref(), Some("1.20.1"));
        assert!(!json_provides_client(&merged));
    }

    #[test]
    fn build_classpath_omits_absent_client_jar() {
        let libs = vec![PathBuf::from("C:/libs/a.jar")];
        assert_eq!(
            build_classpath(Some(Path::new("C:/versions/1.20.1/1.20.1.jar")), &libs),
            "C:/versions/1.20.1/1.20.1.jar;C:/libs/a.jar"
        );
        assert_eq!(build_classpath(None, &libs), "C:/libs/a.jar");
    }

    #[test]
    fn mirror_url_at_maps_bmclapi_compatible_layout() {
        let base = "https://mc.elingfeng.com";
        assert_eq!(
            mirror_url_at(base, "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", "1.20.1").as_deref(),
            Some("https://mc.elingfeng.com/mc/game/version_manifest_v2.json")
        );
        assert_eq!(
            mirror_url_at(base, "https://piston-data.mojang.com/v1/objects/abc/client.jar", "1.20.1").as_deref(),
            Some("https://mc.elingfeng.com/v1/objects/abc/client.jar")
        );
        assert_eq!(
            mirror_url_at(base, "https://libraries.minecraft.net/com/google/code/gson/gson/2.10/gson-2.10.jar", "1.20.1").as_deref(),
            Some("https://mc.elingfeng.com/maven/com/google/code/gson/gson/2.10/gson-2.10.jar")
        );
        assert_eq!(
            mirror_url_at(base, "https://maven.minecraftforge.net/maven/net/minecraftforge/forge/1.20.1-47.4.28/forge-1.20.1-47.4.28-installer.jar", "1.20.1").as_deref(),
            Some("https://mc.elingfeng.com/maven/net/minecraftforge/forge/1.20.1-47.4.28/forge-1.20.1-47.4.28-installer.jar")
        );
        // NeoForge 去掉 /releases 前缀
        assert_eq!(
            mirror_url_at(base, "https://maven.neoforged.net/releases/net/neoforged/neoforge/20.4.237/neoforge-20.4.237-installer.jar", "1.20.4").as_deref(),
            Some("https://mc.elingfeng.com/maven/net/neoforged/neoforge/20.4.237/neoforge-20.4.237-installer.jar")
        );
        // assets 双段映射
        assert_eq!(
            mirror_url_at(base, "https://resources.download.minecraft.net/0f/0fabc", "1.20.1").as_deref(),
            Some("https://mc.elingfeng.com/assets/0f/0fabc")
        );
        // 无映射的 host 返回 None
        assert_eq!(mirror_url_at(base, "https://example.com/x", "1.20.1"), None);
    }

    #[test]
    fn candidates_custom_mirror_first_official_fallback() {
        let urls = candidates(
            "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
            "custom:https://mc.elingfeng.com",
            "1.20.1",
        );
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with("https://mc.elingfeng.com/"));
        assert!(urls[1].starts_with("https://piston-meta.mojang.com/"));
        // 不可映射的 host 只剩官方
        let urls = candidates("https://example.com/x", "custom:https://mc.elingfeng.com", "1.20.1");
        assert_eq!(urls, vec!["https://example.com/x".to_string()]);
    }

    #[test]
    fn download_source_pick_prefers_faster_alive_source() {
        use std::time::Duration;
        assert_eq!(pick_download_source(Some(Duration::from_millis(50)), Some(Duration::from_millis(20))), "bmclapi");
        assert_eq!(pick_download_source(Some(Duration::from_millis(20)), Some(Duration::from_millis(50))), "official");
        assert_eq!(pick_download_source(Some(Duration::from_millis(20)), None), "official");
        assert_eq!(pick_download_source(None, Some(Duration::from_millis(20))), "bmclapi");
        assert_eq!(pick_download_source(None, None), "official");
    }

    #[test]
    fn loader_mavens_map_to_bmclapi() {
        let url = "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar";
        assert_eq!(
            mirror_url(url, "1.20.1").as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar")
        );
        let url = "https://maven.neoforged.net/releases/net/neoforged/neoforge/20.4.237/neoforge-20.4.237-installer.jar";
        assert_eq!(
            mirror_url(url, "20.4.237").as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/net/neoforged/neoforge/20.4.237/neoforge-20.4.237-installer.jar")
        );
        // Fabric 的 maven 走 /maven/；meta 端点没有镜像，映射过去只会 404。
        assert_eq!(
            mirror_url("https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.16.14/fabric-loader-0.16.14.jar", "1.21.1").as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/net/fabricmc/fabric-loader/0.16.14/fabric-loader-0.16.14.jar")
        );
        assert_eq!(
            mirror_url(
                "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.14/profile/json",
                "1.21.1"
            ),
            None
        );
        assert_eq!(
            mirror_url("https://maven.legacyfabric.net/net/legacyfabric/legacy-fabric-loader/0.15.11/legacy-fabric-loader-0.15.11.jar", "1.8.9"),
            None
        );
        assert_eq!(
            mirror_url_at("https://mirror.example.com", "https://maven.fabricmc.net/net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar", "1.21.1").as_deref(),
            Some("https://mirror.example.com/maven/net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar")
        );
    }

    #[test]
    fn authlib_args_inject_agent_and_metadata() {
        let info = crate::yggdrasil::LaunchAuthlib {
            jar: PathBuf::from("C:\\aurora\\authlib-injector-1.2.8.jar"),
            server: "https://littleskin.cn/api/yggdrasil/".into(),
            prefetched: "eyJtZXRhIjp7fX0=".into(),
        };
        let args = authlib_args(Some(&info));
        assert_eq!(args.len(), 2);
        assert!(args[0].starts_with("-javaagent:"));
        assert!(args[0].ends_with("authlib-injector-1.2.8.jar=https://littleskin.cn/api/yggdrasil/"));
        assert!(args[1].starts_with("-Dauthlibinjector.yggdrasil.prefetched="));
        assert!(authlib_args(None).is_empty());
    }

    fn scratch_context(name: &str) -> (PathBuf, LaunchContext) {
        let root = std::env::temp_dir().join(format!("aurora-plan-{name}"));
        let _ = fs::remove_dir_all(&root);
        let game_dir = root.join("game");
        let instance_dir = root.join("instance");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&instance_dir).unwrap();
        let context = LaunchContext {
            instance_dir,
            game_dir: game_dir.clone(),
            assets_root: game_dir.join("assets"),
            libraries_root: game_dir.join("libraries"),
            shared_root: None,
            version_id: "26.4.1".into(),
            java: None,
            memory_mb: 1024,
            username: "Steve".into(),
            uuid: "0".repeat(32),
            access_token: "0".into(),
            user_type: "msa".into(),
            client_id: String::new(),
            xuid: String::new(),
            authlib: None,
            ai_args: Vec::new(),
            download_source: "official".into(),
            proxy: String::new(),
            pipeline: "native".into(),
            jvm_optimize: false,
            jvm_gc: "default".into(),
            extra_jvm_args: String::new(),
            extra_game_args: String::new(),
            runtime_root: None,
            runtime_mode: "auto".into(),
            window_width: 1280,
            window_height: 720,
            fullscreen: false,
        };
        (root, context)
    }

    /// Forge/NeoForge 的 `arguments.jvm` 写的是「旗标 + 下一条」两条 token，而进程内 JVM 一条
    /// `JavaVMOption` 只装一个字符串，所以折成 `=`；`-cp` 那一对整对消失，换成 `-Djava.class.path`。
    /// 词表取自本机 `1.20.1-NeoForge_47.1.106.json` 里真实的那几条。
    #[test]
    fn android_jvm_args_folds_jpms_flags_and_replaces_the_classpath() {
        let raw: Vec<String> = [
            "-Djava.library.path=/games/natives",
            "-cp",
            "/games/versions/1.20.1/1.20.1.jar:/libs/fmlcore.jar",
            "-p",
            "/libs/bootstraplauncher-1.1.2.jar:/libs/securejarhandler-2.1.10.jar",
            "--add-modules",
            "ALL-MODULE-PATH",
            "--add-opens",
            "java.base/java.util.jar=cpw.mods.securejarhandler",
            "--add-exports",
            "java.base/sun.security.util=cpw.mods.securejarhandler",
            "-DlegacyClassPath=/libs/fmlcore.jar",
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let out = android_jvm_args(&raw, "/games/a.jar:/games/b.jar");
        assert_eq!(
            out,
            vec![
                "-Djava.library.path=/games/natives".to_string(),
                "--module-path=/libs/bootstraplauncher-1.1.2.jar:/libs/securejarhandler-2.1.10.jar"
                    .to_string(),
                "--add-modules=ALL-MODULE-PATH".to_string(),
                "--add-opens=java.base/java.util.jar=cpw.mods.securejarhandler".to_string(),
                "--add-exports=java.base/sun.security.util=cpw.mods.securejarhandler".to_string(),
                "-DlegacyClassPath=/libs/fmlcore.jar".to_string(),
                "-Djava.class.path=/games/a.jar:/games/b.jar".to_string(),
            ]
        );
        // 已经是 `=` 写法的原样保留；自己已经带 java.class.path 时不重复补。
        let already = android_jvm_args(
            &[
                "--add-opens=java.base/java.lang=ALL-UNNAMED".to_string(),
                "-Djava.class.path=/keep/me.jar".to_string(),
            ],
            "/ignored.jar",
        );
        assert_eq!(
            already,
            vec![
                "--add-opens=java.base/java.lang=ALL-UNNAMED".to_string(),
                "-Djava.class.path=/keep/me.jar".to_string()
            ]
        );
    }

    /// Fabric 26.4 的清单里有一条**值带空格**的 `-D`（`-DFabricMcEmu= net.minecraft...`），
    /// 按空白切开就成了两个错参数。空 classpath 时也不该硬塞一条指向空串的属性。
    #[test]
    fn android_jvm_args_never_splits_a_property_on_whitespace() {
        let raw: Vec<String> = [
            "-XX:+UnlockDiagnosticVMOptions",
            "-XX:-UseBASE64Intrinsics",
            "-DFabricMcEmu= net.minecraft.client.main.Main ",
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let out = android_jvm_args(&raw, "");
        assert_eq!(out, raw);
        assert!(!out.iter().any(|arg| arg.starts_with("-Djava.class.path")));
    }

    /// `-javaagent` 同样折成一条；旗标落在末尾、后面没有值时要把旗标本体留着，
    /// 不能因为「找值没找到」就把它吞掉——那样连报错都看不出少了哪一项。
    #[test]
    fn android_jvm_args_drops_both_heap_forms() {
        // `-Xmx1G` 自己已经完整，再按「带值的开关」吞一发就会把后面的 `-XX:+Foo` 当成
        // 一条裸 JVM 参数递进去；JNI_CreateJavaVM 认不出来就是整个进程起不来（手机上是黑屏）。
        let out = android_jvm_args(
            &[
                "-Xmx1G".to_string(),
                "-XX:+Foo".to_string(),
                "-Xms".to_string(),
                "512m".to_string(),
                "-Dx=y".to_string(),
            ],
            "",
        );
        assert_eq!(out, ["-XX:+Foo", "-Dx=y"]);
    }

    #[test]    fn android_jvm_args_keeps_a_dangling_flag_instead_of_swallowing_it() {
        let out = android_jvm_args(
            &[
                "-javaagent".to_string(),
                "/libs/agent.jar=xuid=1".to_string(),
            ],
            "",
        );
        assert_eq!(out, vec!["-javaagent=/libs/agent.jar=xuid=1".to_string()]);
        assert_eq!(
            android_jvm_args(&["--add-opens".to_string()], ""),
            vec!["--add-opens".to_string()]
        );
    }

    /// 堆大小两种写法都要挡：`-Xmx1G` 连写、`-Xmx` + `1G` 分写。挡不住的话版本 JSON 能把
    /// 启动器按这台机器算出来的上限顶掉，手机上换来的只是一次更好看的 OOM。
    #[test]
    fn android_jvm_args_drops_the_loaders_heap_size() {
        let raw: Vec<String> = ["-Xmx1G", "-Xss1M", "-Xmx", "2G", "-Xms512M"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        assert_eq!(android_jvm_args(&raw, ""), vec!["-Xss1M".to_string()]);
    }

    #[test]
    fn android_plan_lists_gaps_without_touching_network() {
        let (root, ctx) = scratch_context("gaps");
        let version_dir = ctx.game_dir.join("versions").join("26.4.1");
        fs::create_dir_all(&version_dir).unwrap();
        fs::write(
            version_dir.join("26.4.1.json"),
            r#"{
              "id": "26.4.1",
              "mainClass": "net.minecraft.client.main.Main",
              "javaVersion": { "majorVersion": 25, "component": "java-runtime-epsilon" },
              "assetIndex": { "id": "26", "url": "https://example.com/26.json" },
              "arguments": {
                "game": ["--username", "${auth_player_name}", "--assets", "${assets_index_name}"],
                "jvm": ["-Xmx1G"]
              },
              "libraries": [
                { "name": "com.example:here:1.0",
                  "downloads": { "artifact": { "path": "com/example/here/1.0/here-1.0.jar", "url": "https://example.com/a" } } },
                { "name": "com.example:gone:1.0",
                  "downloads": { "artifact": { "path": "com/example/gone/1.0/gone-1.0.jar", "url": "https://example.com/b" } } },
                { "name": "org.lwjgl:lwjgl:3.4.3-mojang",
                  "natives": { "linux": "natives-linux" },
                  "downloads": { "classifiers": { "natives-linux": { "path": "org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang-natives-linux.jar", "url": "https://example.com/c" } } } }
              ],
              "downloads": { "client": { "path": "net/minecraft/client/26.4.1/client-26.4.1.jar", "url": "https://example.com/client" } }
            }"#,
        )
        .unwrap();
        // 只把「磁盘上真有」的那一个 jar 放上去，其余必须出现在 missing 里。
        let here = ctx.libraries_root.join("com/example/here/1.0/here-1.0.jar");
        fs::create_dir_all(here.parent().unwrap()).unwrap();
        fs::write(&here, b"jar").unwrap();

        let plan = plan_android(&ctx).unwrap();
        assert_eq!(plan.main_class, "net.minecraft.client.main.Main");
        assert_eq!(plan.required_java, 25);
        assert_eq!(plan.runtime_component, "java-runtime-epsilon");
        assert_eq!(plan.classpath, vec![here.display().to_string()]);
        assert!(plan.missing.iter().any(|name| name == "com.example:gone:1.0"));
        assert!(plan
            .missing
            .iter()
            .any(|name| name.starts_with("26.4.1.jar（原版客户端）")));
        // Mojang 没提供 android 原生包，只能退到 linux 并把它记成缺口。
        assert_eq!(plan.natives_key, "linux");
        // core 组件包的判据从这里来：jar 在不在磁盘上都得读到版本号（缺的那颗稍后才补），
        // 而 `3.4.3-mojang` 读出来是「不用取」，别在 26.4.1 上凭空多发一次下载。
        assert_eq!(plan.lwjgl_core_version, "3.4.3-mojang");
        assert!(!lwjgl_core_component_needed(&plan.lwjgl_core_version));
        assert!(plan.native_jobs.is_empty());
        assert_eq!(plan.missing_natives, vec!["org.lwjgl:lwjgl:3.4.3-mojang"]);
        assert!(!plan.assets_ready);
        assert_eq!(
            plan.game_args,
            vec!["--username", "Steve", "--assets", "26"]
        );
        // 版本 JSON 里那条 `-Xmx1G` 不能盖掉启动器按这台机器算出来的堆上限，
        // 而 Knot 要读的 `java.class.path` 得补上——这两条都是进程内 JVM 特有的取舍。
        assert!(!plan.jvm_args.iter().any(|arg| arg.starts_with("-Xmx")));
        assert!(plan
            .jvm_args
            .iter()
            .any(|arg| arg.starts_with("-Djava.class.path=")));
        assert!(plan
            .notes
            .iter()
            .any(|note| note.contains("android 原生包") && note.contains("bionic")));
        // JNA 解 native 的那个临时目录必须落在实例里——进程内 JVM 的默认值是
        // `/data/data/com.termux/files/usr/tmp`，没装 Termux 的机上它不存在。
        assert!(plan.tmp_dir.ends_with("tmp"));
        assert!(Path::new(&plan.tmp_dir).starts_with(&ctx.game_dir));
        assert_eq!(unpack_android_natives(&plan, &|_| {}).unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_plan_joins_classpath_with_colon_and_uses_existing_jars() {
        let (root, ctx) = scratch_context("colon");
        let version_dir = ctx.game_dir.join("versions").join("26.4.1");
        fs::create_dir_all(&version_dir).unwrap();
        fs::write(version_dir.join("26.4.1.jar"), b"client").unwrap();
        fs::write(version_dir.join("26.4.1.json"),
            r#"{
              "id": "26.4.1",
              "mainClass": "net.minecraft.client.main.Main",
              "assets": "26",
              "arguments": { "game": ["--classpath", "${classpath}", "--sep", "${classpath_separator}"] },
              "libraries": [
                { "name": "com.example:here:1.0",
                  "downloads": { "artifact": { "path": "com/example/here/1.0/here-1.0.jar", "url": "https://example.com/a" } } },
                { "name": "org.lwjgl:lwjgl:3.4.3-mojang",
                  "natives": { "android": "natives-android" },
                  "downloads": { "classifiers": { "natives-android": { "path": "org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang-natives-android.jar", "url": "https://example.com/c" } } } }
              ],
              "downloads": { "client": { "path": "net/minecraft/client/26.4.1/client-26.4.1.jar", "url": "https://example.com/client" } }
            }"#).unwrap();
        let jar = ctx.libraries_root.join("com/example/here/1.0/here-1.0.jar");
        fs::create_dir_all(jar.parent().unwrap()).unwrap();
        fs::write(&jar, b"jar").unwrap();
        let native = ctx
            .libraries_root
            .join("org/lwjgl/lwjgl/3.4.3-mojang/lwjgl-3.4.3-mojang-natives-android.jar");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        // 空 zip（只有中央目录结束记录）：解出 0 个文件，但这条落盘路径必须走通。
        let mut empty_zip = vec![0u8; 22];
        empty_zip[..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        fs::write(&native, empty_zip).unwrap();
        fs::create_dir_all(ctx.assets_root.join("indexes")).unwrap();
        fs::write(ctx.assets_root.join("indexes").join("26.json"), "{}").unwrap();

        let plan = plan_android(&ctx).unwrap();
        // 加载器给了 android 分类器时不再退回 linux，也不写那条「没有安卓原生库」的提示。
        assert_eq!(plan.natives_key, "android");
        assert!(plan.notes.iter().all(|note| !note.contains("bionic")));
        assert!(plan.assets_ready);
        let joined = format!("{}:{}", version_dir.join("26.4.1.jar").display(), jar.display());
        assert_eq!(plan.game_args, vec!["--classpath", &joined, "--sep", ":"]);
        assert_eq!(plan.native_jobs.len(), 1);
        assert_eq!(
            unpack_android_natives(&plan, &|_| {}).unwrap(),
            1,
            "natives 解压要落在计划里的目录"
        );
        assert!(Path::new(&plan.natives_dir).is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    /// Fabric 26.4.1 的真实清单（`meta.fabricmc.net/v2/versions/loader/26.4.1/0.20.1/profile/json`）
    /// 只有三条 JVM 参数，但 Forge 系那份有 `-cp` 和 `-p`。这里把两种形状放在一起，验的是
    /// 「计划阶段就把它们折好」，不是「运行时再想办法」。
    #[test]
    fn android_plan_carries_loader_jvm_args_into_the_option_vector() {
        let (root, ctx) = scratch_context("loaderjvm");
        let version_dir = ctx.game_dir.join("versions").join("26.4.1");
        fs::create_dir_all(&version_dir).unwrap();
        fs::write(version_dir.join("26.4.1.jar"), b"client").unwrap();
        fs::write(version_dir.join("26.4.1.json"),
            r#"{
              "id": "fabric-loader-0.20.1-26.4.1",
              "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
              "assets": "26",
              "arguments": {
                "game": [],
                "jvm": [
                  "-XX:+UnlockDiagnosticVMOptions",
                  "-DFabricMcEmu= net.minecraft.client.main.Main ",
                  "-cp", "${classpath}",
                  "-p", "${library_directory}/cpw/mods/bootstraplauncher/1.1.2/bootstraplauncher-1.1.2.jar",
                  "--add-opens", "java.base/java.util.jar=cpw.mods.securejarhandler",
                  {"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": ["-XstartOnFirstThread"]},
                  {"rules": [{"action": "allow", "os": {"name": "linux"}}], "value": ["-Djava.net.preferIPv6Addresses=system"]}
                ]
              },
              "libraries": [
                { "name": "net.fabricmc:fabric-loader:0.20.1",
                  "downloads": { "artifact": { "path": "net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar", "url": "https://example.com/l" } } }
              ],
              "downloads": { "client": { "path": "net/minecraft/client/26.4.1/client-26.4.1.jar", "url": "https://example.com/client" } }
            }"#).unwrap();
        let loader = ctx
            .libraries_root
            .join("net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar");
        fs::create_dir_all(loader.parent().unwrap()).unwrap();
        fs::write(&loader, b"jar").unwrap();

        let plan = plan_android(&ctx).unwrap();
        let joined = |arg: &str| plan.jvm_args.iter().any(|item| item == arg);
        assert!(joined("-XX:+UnlockDiagnosticVMOptions"));
        // 带空格的那条必须整串留着（按空白切开会变成两个错参数）。
        assert!(joined("-DFabricMcEmu= net.minecraft.client.main.Main "));
        assert!(plan
            .jvm_args
            .iter()
            .any(|arg| arg.starts_with("--module-path=") && arg.ends_with(".jar")));
        assert!(joined("--add-opens=java.base/java.util.jar=cpw.mods.securejarhandler"));
        // `-cp` 整对丢掉，改由 -Djava.class.path 顶替，并且要写明这一点。
        assert!(!plan.jvm_args.iter().any(|arg| arg == "-cp"));
        assert!(plan
            .jvm_args
            .last()
            .is_some_and(|arg| arg.starts_with("-Djava.class.path=")));
        assert!(plan
            .notes
            .iter()
            .any(|note| note.contains("-cp") && note.contains("java.class.path")));
        let _ = fs::remove_dir_all(&root);
    }
}

