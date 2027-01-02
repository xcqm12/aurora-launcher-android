use crate::{
    http_client, read_instances, safe_filename, write_atomic, write_instance_meta, write_instances,
};
use serde::Serialize;
use serde_json::Value;
use tauri::{Emitter, Manager};
use sha1::{Digest as Sha1Digest, Sha1};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{Mutex, OnceLock},
    time::Duration,
};

#[derive(Debug, Serialize)]
pub struct LoaderInstallResult {
    pub version_id: String,
    pub installer: String,
    pub log: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoaderProgress {
    pub stage: String,
    pub filename: String,
    pub downloaded: u64,
    pub total: u64,
}

fn emit_loader_progress(
    app: &tauri::AppHandle,
    stage: &str,
    filename: &str,
    downloaded: u64,
    total: u64,
) {
    let _ = app.emit(
        "loader-progress",
        LoaderProgress {
            stage: stage.to_string(),
            filename: filename.to_string(),
            downloaded,
            total,
        },
    );
}

/// 单次安装器子进程尝试的时限：官方安装器内部的网络请求没有超时，
/// 连接僵死时进程会永不退出，这里兜底终止并交给下一次尝试。
const INSTALLER_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(900);

/// 正在进行的加载器安装（按实例互斥，防止两个安装器同时写同一个实例目录）。
static INSTALL_IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// 流式算 sha1：安装器 `outputs` 的校验对象是整颗客户端 jar（26.4.1 是 85 MB），
/// 一次性读进内存等于在手机上白占 85 MB 峰值。
/// 流式算 sha1：安装器 `outputs` 的校验对象是整颗客户端 jar（26.4.1 是 85 MB），
/// 一次性读进内存等于在手机上白占 85 MB 峰值。读不出来要把原话带回去，
/// 否则「产物没生成」和「产物在但读不动」在真机上会被混成同一句。
fn file_sha1(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("打开失败：{e}"))?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buf).map_err(|e| format!("读取失败：{e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// tokio Command 版的 CREATE_NO_WINDOW（lib.rs 的 hide_console 只接受 std Command）。
fn hide_installer_console(command: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

/// 运行安装器子进程并限时；超时终止进程，并把已捕获的（部分）输出带回便于诊断。
/// 任务本身被取消（用户关闭界面等）时由 kill_on_drop 终止子进程，不再留僵尸安装器。
async fn run_installer_with_timeout(
    mut command: tokio::process::Command,
    timeout: Duration,
    what: &str,
) -> Result<Output, String> {
    use tokio::io::AsyncReadExt;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.kill_on_drop(true);
    hide_installer_console(&mut command);
    let mut child = command.spawn().map_err(|e| format!("{what}启动失败：{e}"))?;
    let mut stdout_pipe = child.stdout.take().ok_or("无法读取安装器输出")?;
    let mut stderr_pipe = child.stderr.take().ok_or("无法读取安装器输出")?;
    let stdout_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buffer).await;
        buffer
    });
    let stderr_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buffer).await;
        buffer
    });
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(status) => status.map_err(|e| format!("{what}执行失败：{e}"))?,
        Err(_) => {
            let _ = child.kill().await;
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
            return Err(format!(
                "{what}超时（{} 秒未完成，已终止），日志：{}",
                timeout.as_secs(),
                tail_log(&log, 2000)
            ));
        }
    };
    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// 运行安装器前把 install_profile.json 声明的全部库经镜像候选预置到本地：
/// 官方安装器对已存在且哈希匹配的文件会跳过下载，这样它自身无重试的
/// 内置下载器就不再暴露在网络抖动之下。
async fn predownload_installer_libraries(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    installer: &Path,
    game_dir: &Path,
    source: &str,
    minecraft: &str,
) -> Result<(), String> {
    let file = fs::File::open(installer).map_err(|e| e.to_string())?;
    let mut archive =
        zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let profile: Value = {
        let mut entry = match archive.by_name("install_profile.json") {
            Ok(entry) => entry,
            Err(_) => return Ok(()), // 非 forge 系安装器没有 install_profile，跳过预置
        };
        serde_json::from_reader(&mut entry).map_err(|e| format!("解析安装器元数据失败：{e}"))?
    };
    let Some(libraries) = profile.get("libraries").and_then(Value::as_array) else {
        return Ok(());
    };
    let jobs: Vec<(String, String, Option<String>)> = libraries
        .iter()
        .filter_map(|lib| {
            let artifact = lib.get("downloads")?.get("artifact")?;
            let url = artifact.get("url")?.as_str()?;
            let path = artifact.get("path")?.as_str()?;
            if url.is_empty() || path.is_empty() {
                return None;
            }
            Some((
                url.to_string(),
                path.to_string(),
                artifact
                    .get("sha1")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            ))
        })
        .collect();
    for (index, (url, path, sha1)) in jobs.iter().enumerate() {
        let target = game_dir.join("libraries").join(path);
        let valid = match sha1 {
            Some(expected) => file_sha1(&target)
                .map(|hash| hash == expected.to_lowercase())
                .unwrap_or(false),
            None => target.exists(),
        };
        if valid {
            continue;
        }
        let urls = crate::launch::candidates(url, source, minecraft);
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        emit_loader_progress(app, "预置安装库", &name, index as u64, jobs.len() as u64);
        download_to_progressing(app, client, &urls, &target, sha1.as_deref(), 0, "预置安装库", &name)
            .await?;
    }
    Ok(())
}

/// `download_to` with `loader-progress` events every 256 KiB; the largest
/// candidate response's content-length is used as the total.
async fn download_to_progressing(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    urls: &[String],
    target: &Path,
    sha1: Option<&str>,
    size: u64,
    stage: &str,
    filename: &str,
) -> Result<(), String> {
    if target.exists() {
        if size == 0 {
            return Ok(());
        }
        if let Ok(meta) = fs::metadata(target) {
            if meta.len() == size {
                return Ok(());
            }
        }
    }
    let mut last = String::new();
    for url in urls {
        // 每个地址独立重试：网络抖动/代理断流在传输中途才暴露。
        let bytes = crate::download_bytes_retry(
            || client.get(url),
            "下载",
            crate::DOWNLOAD_ATTEMPTS,
            |downloaded, total| emit_loader_progress(app, stage, filename, downloaded, total),
        )
        .await;
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => {
                last = format!("{url}: {error}");
                continue;
            }
        };
        if size > 0 && bytes.len() as u64 != size {
            last = format!("{url}: 文件大小校验失败（{} / {size} 字节）", bytes.len());
            continue;
        }
        if let Some(expected) = sha1 {
            if hex::encode(Sha1::digest(&bytes)) != expected.to_lowercase() {
                last = format!("{url}: SHA-1 校验失败");
                continue;
            }
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        return write_atomic(target, &bytes);
    }
    Err(format!("下载失败：{last}"))
}

/// OptiFine 官网反爬需要特定 UA 与 Referer；带重试的文本抓取。
async fn optifine_get_text(
    client: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
) -> Result<String, String> {
    let bytes = crate::download_bytes_retry(
        || {
            let mut builder = client.get(url).header("User-Agent", OPTIFINE_UA);
            if let Some(referer) = referer {
                builder = builder.header("Referer", referer);
            }
            builder
        },
        "OptiFine 官网",
        crate::DOWNLOAD_ATTEMPTS,
        |_, _| {},
    )
    .await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    // 加载器元数据/版本 JSON 也可能中途断流；统一走重试下载。
    crate::download_bytes_retry(
        || client.get(url),
        "请求",
        crate::DOWNLOAD_ATTEMPTS,
        |_, _| {},
    )
    .await
}

/// Try each candidate URL in order (mirror first when the source says so).
///
/// 每个候选的错都要留在消息里：真机上「组件：所有下载源都失败：…」只看得到最后那条
/// 404，而根因是第一条分发站在 45 s 整体超时里没下完——两者混成一句话就没法判断该修哪个。
pub(crate) async fn fetch_first(client: &reqwest::Client, urls: &[String]) -> Result<Vec<u8>, String> {
    let mut errs: Vec<String> = Vec::with_capacity(urls.len());
    for url in urls {
        match fetch(client, url).await {
            Ok(bytes) => return Ok(bytes),
            Err(error) => errs.push(format!("{url}: {error}")),
        }
    }
    if errs.is_empty() {
        Err("没有可用的下载源".to_string())
    } else {
        Err(format!("{} 个下载源都失败：{}", errs.len(), errs.join(" ； ")))
    }
}

async fn ensure_vanilla(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    game_dir: &Path,
    version: &str,
    source: &str,
) -> Result<(), String> {
    let version_dir = game_dir.join("versions").join(version);
    let json_path = version_dir.join(format!("{version}.json"));
    let jar_path = version_dir.join(format!("{version}.jar"));
    if !json_path.exists() {
        let manifest_bytes = fetch_first(
            client,
            &crate::launch::candidates(
                "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                source,
                version,
            ),
        )
        .await
        .map_err(|e| format!("获取版本清单失败：{e}"))?;
        let manifest: Value =
            serde_json::from_slice(&manifest_bytes).map_err(|e| e.to_string())?;
        let url = manifest
            .get("versions")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .find(|item| item.get("id").and_then(|value| value.as_str()) == Some(version))
            .and_then(|item| item.get("url"))
            .and_then(|value| value.as_str())
            .ok_or_else(|| format!("Mojang 清单中找不到版本 {version}"))?;
        let bytes = fetch_first(
            client,
            &crate::launch::candidates(url, source, version),
        )
        .await?;
        fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;
        write_atomic(&json_path, &bytes)?;
    }
    if !jar_path.exists() {
        let text = fs::read_to_string(&json_path).map_err(|e| e.to_string())?;
        let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let download = json
            .get("downloads")
            .and_then(|value| value.get("client"))
            .ok_or_else(|| "版本 JSON 缺少 client 下载信息".to_string())?;
        let url = download
            .get("url")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "client 下载地址缺失".to_string())?;
        let sha1 = download.get("sha1").and_then(|value| value.as_str());
        let size = download
            .get("size")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        download_to_progressing(
            app,
            client,
            &crate::launch::candidates(url, source, version),
            &jar_path,
            sha1,
            size,
            "下载 MC 本体",
            &format!("{version}.jar"),
        )
        .await?;
    }
    let profiles = game_dir.join("launcher_profiles.json");
    if !profiles.exists() {
        fs::create_dir_all(game_dir).map_err(|e| e.to_string())?;
        fs::write(profiles, br#"{"profiles":{},"settings":{},"version":3}"#)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn fabric_meta_loader_url(loader: &str, minecraft: &str) -> String {
    let base = if loader == "fabric" {
        "https://meta.fabricmc.net"
    } else {
        "https://meta.legacyfabric.net"
    };
    format!("{base}/v2/versions/loader/{minecraft}")
}

/// 从 Fabric meta 的版本列表里挑要装的版本号：优先第一条 `loader.stable == true`，
/// 一个 stable 都没有时退回列表首项（列表本身按新到旧排）。
fn latest_loader_from_meta(values: &[Value]) -> Option<String> {
    let version_of = |item: &Value| {
        item.get("loader")?
            .get("version")?
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    values
        .iter()
        .find(|item| {
            item.get("loader")
                .and_then(|loader| loader.get("stable"))
                .and_then(Value::as_bool)
                == Some(true)
        })
        .or_else(|| values.first())
        .and_then(version_of)
}

async fn installer_url(
    client: &reqwest::Client,
    loader: &str,
    minecraft: &str,
    version: &str,
) -> Result<String, String> {
    match loader {
        "fabric" | "legacyfabric" => {
            let base = if loader == "fabric" {
                "https://meta.fabricmc.net"
            } else {
                "https://meta.legacyfabric.net"
            };
            let raw = fetch(&client, &format!("{base}/v2/versions/installer")).await?;
            let values: Vec<Value> = serde_json::from_slice(&raw)
                .map_err(|e| format!("安装器版本列表解析失败：{e}"))?;
            let chosen = values
                .iter()
                .find(|value| value.get("stable").and_then(|item| item.as_bool()) == Some(true))
                .or_else(|| values.first())
                .ok_or_else(|| "安装器版本列表为空".to_string())?;
            if let Some(url) = chosen.get("url").and_then(|value| value.as_str()) {
                return Ok(url.to_string());
            }
            let installer_version = chosen
                .get("version")
                .and_then(|value| value.as_str())
                .ok_or_else(|| "安装器版本缺失".to_string())?;
            if loader == "fabric" {
                Ok(format!(
                    "https://maven.fabricmc.net/net/fabricmc/fabric-installer/{installer_version}/fabric-installer-{installer_version}.jar"
                ))
            } else {
                Ok(format!(
                    "https://maven.legacyfabric.net/net/legacyfabric/fabric-installer/{installer_version}/fabric-installer-{installer_version}.jar"
                ))
            }
        }
        "forge" => Ok(format!(
            "https://maven.minecraftforge.net/net/minecraftforge/forge/{minecraft}-{version}/forge-{minecraft}-{version}-installer.jar"
        )),
        "neoforge" => Ok(format!(
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar"
        )),
        "cleanroom" => {
            let raw = crate::download_bytes_retry(
                || {
                    crate::github_api_request(
                        &client,
                        "https://api.github.com/repos/CleanroomMC/Cleanroom/releases/latest",
                    )
                },
                "获取 Cleanroom 发布信息",
                crate::DOWNLOAD_ATTEMPTS,
                |_, _| {},
            )
            .await?;
            let release: Value = serde_json::from_slice(&raw)
                .map_err(|e| format!("Cleanroom 发布信息解析失败：{e}"))?;
            release
                .get("assets")
                .and_then(|value| value.as_array())
                .into_iter()
                .flatten()
                .find(|asset| {
                    asset
                        .get("name")
                        .and_then(|value| value.as_str())
                        .map(|name| name.ends_with("installer.jar"))
                        .unwrap_or(false)
                })
                .and_then(|asset| asset.get("browser_download_url"))
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .ok_or_else(|| "Cleanroom 发布中找不到 installer.jar".to_string())
        }
        _ => Err("该加载器不支持自动安装".into()),
    }
}

fn allowed_installer_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let host = parsed.host_str().unwrap_or_default();
    matches!(
        host,
        "maven.fabricmc.net"
            | "maven.legacyfabric.net"
            | "maven.minecraftforge.net"
            | "maven.neoforged.net"
            | "github.com"
            | "objects.githubusercontent.com"
    ) || host.ends_with(".forgecdn.net")
        || host.ends_with(".fabricmc.net")
        || host.ends_with(".neoforged.net")
        || host.ends_with(".minecraftforge.net")
}

fn find_installed_version(game_dir: &Path, loader: &str, version: &str) -> Option<String> {
    let versions = game_dir.join("versions");
    let mut best: Option<(u64, String)> = None;
    let entries = fs::read_dir(&versions).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let json = path.join(format!("{name}.json"));
        if !json.exists() {
            continue;
        }
        let matches = match loader {
            "fabric" | "legacyfabric" => name.contains("fabric-loader") && name.contains(version),
            "forge" => (name.contains("forge") || name.contains("Forge")) && name.contains(version),
            "neoforge" => name.to_lowercase().contains("neoforge") && name.contains(version),
            "cleanroom" => name.to_lowercase().contains("cleanroom"),
            "optifine" => name.contains("OptiFine") && name.contains(version),
            "liteloader" => name.contains("LiteLoader") && name.contains(version),
            _ => false,
        };
        if !matches {
            continue;
        }
        let modified = fs::metadata(&json)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        if best
            .as_ref()
            .map(|(best_time, _)| modified > *best_time)
            .unwrap_or(true)
        {
            best = Some((modified, name));
        }
    }
    best.map(|(_, name)| name)
}

pub async fn install(
    app: tauri::AppHandle,
    instance_id: String,
    loader: String,
    version: String,
) -> Result<LoaderInstallResult, String> {
    // 游戏进程占用 game 目录时安装器会失败或装出半截版本，先拦住。
    if let Some(state) = app.try_state::<crate::LaunchState>() {
        let active = state
            .status
            .lock()
            .ok()
            .and_then(|status| status.get(&instance_id).cloned())
            .map(|value| value == "running" || value == "preparing")
            .unwrap_or(false);
        if active {
            return Err("实例正在运行，请先退出游戏再更新或降级加载器".into());
        }
    }
    let in_flight = INSTALL_IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
    let acquired = {
        let mut guard = in_flight.lock().map_err(|_| "安装状态读取失败".to_string())?;
        guard.insert(instance_id.clone())
    };
    if !acquired {
        return Err("该实例已有安装任务正在进行，请等待完成后再试".into());
    }
    let result = install_inner(app, instance_id.clone(), loader, version).await;
    if let Err(error) = &result {
        // 界面提示是转瞬即逝的 toast，装失败的原因必须留在 logcat 里才能事后取证。
        println!("[aurora-boot] 安装失败：{error}");
    }
    if let Ok(mut guard) = in_flight.lock() {
        guard.remove(&instance_id);
    }
    result
}

/// Fabric / LegacyFabric 的官方安装器只做两件事：把 meta 上的 launcher profile
/// 落盘，再抓 profile 里列的那几个 maven 库。APK 里 exec 不了 java，桌面端也可能
/// 没装 Java，所以这里直接照抄它的产物（id 形如 `fabric-loader-0.16.14-1.21.1`）。
async fn install_fabric_profile(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    instance_id: &str,
    loader: &str,
    game_dir: &Path,
    minecraft: &str,
    version: &str,
    source: &str,
) -> Result<LoaderInstallResult, String> {
    let (meta, maven) = if loader == "fabric" {
        ("https://meta.fabricmc.net", "https://maven.fabricmc.net")
    } else {
        (
            "https://meta.legacyfabric.net",
            "https://maven.legacyfabric.net",
        )
    };
    let profile_url = format!("{meta}/v2/versions/loader/{minecraft}/{version}/profile/json");
    if !allowed_installer_url(&profile_url) {
        return Err("版本清单来源不在官方白名单内".into());
    }
    emit_loader_progress(app, "读取版本清单", &format!("{loader}-{version}.json"), 0, 1);
    let raw = fetch_first(
        client,
        &crate::launch::candidates(&profile_url, source, minecraft),
    )
    .await
    .map_err(|e| format!("拉取 {loader} 版本清单失败：{e}"))?;
    let profile: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("{loader} 版本清单解析失败：{e}"))?;
    let id = validate_fabric_profile(&profile, minecraft)?;
    fs::create_dir_all(game_dir.join("versions").join(&id)).map_err(|e| e.to_string())?;
    let json_path = game_dir
        .join("versions")
        .join(&id)
        .join(format!("{id}.json"));
    write_atomic(
        &json_path,
        &serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?,
    )?;
    let mut log = format!("写入版本清单：{}\n", json_path.display());

    let libraries = match profile.get("libraries").and_then(Value::as_array) {
        Some(values) => values.clone(),
        None => Vec::new(),
    };
    let total = libraries.len() as u64;
    for (index, library) in libraries.iter().enumerate() {
        let name = match library.get("name").and_then(Value::as_str) {
            Some(name) => name,
            None => continue,
        };
        let relative = match crate::launch::maven_path(name) {
            Some(value) => value,
            None => continue,
        };
        let target = game_dir.join("libraries").join(&relative);
        if target.exists() {
            continue;
        }
        let base = match library.get("url").and_then(Value::as_str) {
            Some(url) if !url.trim().is_empty() => url.to_string(),
            _ => format!("{maven}/"),
        };
        let url = format!("{}/{}", base.trim_end_matches('/'), relative);
        emit_loader_progress(app, "下载加载器库", name, index as u64 + 1, total);
        download_to_progressing(
            app,
            client,
            &crate::launch::candidates(&url, source, minecraft),
            &target,
            None,
            0,
            "下载加载器库",
            name,
        )
        .await
        .map_err(|e| format!("{name} 下载失败：{e}"))?;
        log.push_str(&format!("已下载 {name}\n"));
    }
    update_instance_loader(app, instance_id, version, &id)?;
    Ok(LoaderInstallResult {
        version_id: id,
        installer: json_path.display().to_string(),
        log: tail_log(&log, 4000),
    })
}

/// 清单落盘前先自证身份：id 或基版本错了会把实例的启动版本整体带偏，之后只在
/// `load_version` 报「找不到版本 JSON」，很难回溯到安装这一步。
fn validate_fabric_profile(profile: &Value, minecraft: &str) -> Result<String, String> {
    let id = profile
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "版本清单缺少 id".to_string())?
        .to_string();
    match profile.get("inheritsFrom").and_then(Value::as_str) {
        Some(parent) if parent == minecraft => {}
        Some(parent) => {
            return Err(format!("版本清单的基版本是 {parent}，与实例的 {minecraft} 不符"))
        }
        None => return Err("版本清单没有 inheritsFrom".into()),
    }
    if profile
        .get("mainClass")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
    {
        return Err("版本清单缺少 mainClass".into());
    }
    let count = profile
        .get("libraries")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    if count == 0 {
        return Err("版本清单的 libraries 为空".into());
    }
    Ok(id)
}

/// 把原版游戏本体装进实例：版本 JSON → client jar → 启动计划要读的那批库。
/// 安卓 APK 起不了子进程、也没有官方安装器可跑，所以「安装包」页面的 Minecraft 档
/// 此前只有一句「链路仍在开发中」，进程内启动必然卡在找不到版本 JSON。这里补的就是这一步。
/// 库的取舍交给 `launch::vanilla_library_items`，与启动计划同一套规则，装完立刻能被读到。
async fn install_vanilla(
    app: tauri::AppHandle,
    instance_id: String,
    version: String,
) -> Result<LoaderInstallResult, String> {
    let instance = read_instances(&app)?
        .into_iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    let minecraft = instance.minecraft_version.clone();
    let wanted = version.trim();
    if !wanted.is_empty() && wanted != minecraft {
        return Err(format!(
            "实例「{}」是原版 {minecraft}，不能往里下 {wanted}；请先切到匹配的实例",
            instance.name
        ));
    }
    let game_dir = PathBuf::from(&instance.directory).join("game");
    let client = http_client(&app)?;
    let source =
        crate::launch::resolve_download_source(&client, &crate::read_settings(&app).download_source)
            .await;
    ensure_vanilla(&app, &client, &game_dir, &minecraft, &source).await?;
    let json_path = game_dir
        .join("versions")
        .join(&minecraft)
        .join(format!("{minecraft}.json"));
    let text = fs::read_to_string(&json_path).map_err(|e| e.to_string())?;
    let items = crate::launch::vanilla_library_items(&text, &game_dir.join("libraries"))?;
    let total = items.len() as u64;
    let mut log = format!(
        "版本清单：{}\n本体 jar：{}\n",
        json_path.display(),
        game_dir
            .join("versions")
            .join(&minecraft)
            .join(format!("{minecraft}.jar"))
            .display()
    );
    if total == 0 {
        log.push_str("库已齐，无需下载。\n");
    }
    for (index, item) in items.iter().enumerate() {
        let name = item
            .path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("library")
            .to_string();
        emit_loader_progress(&app, "下载原版库", &name, index as u64 + 1, total);
        download_to_progressing(
            &app,
            &client,
            &crate::launch::candidates(&item.url, &source, &minecraft),
            &item.path,
            item.sha1.as_deref(),
            item.size,
            "下载原版库",
            &name,
        )
        .await
        .map_err(|e| format!("{name} 下载失败：{e}"))?;
        log.push_str(&format!("已下载 {name}\n"));
    }
    Ok(LoaderInstallResult {
        version_id: minecraft,
        installer: json_path.display().to_string(),
        log: tail_log(&log, 4000),
    })
}

/// 手机里没有可执行的 `java`，官方安装器只能靠子进程跑，所以 forge / neoforge / cleanroom
/// 以前在手机上永远装不上（`let java = java?` 直接断在这儿）。这条路把安装器 jar 里那份
/// `install_profile.json` 自己读一遍，按官方安装器同样的规则把 processor 的 main 搬进
/// 进程内 JVM 执行——那些工具生成的东西（`*-client.jar`、重命名后的 MC jar）在镜像上
/// 下载不到，跳过它们就等于装不上。
///
/// 刻意**不**调安装器自己的 `SimpleInstaller.main`：它在收尾时 `System.exit`
/// （1.20.1 那颗 jar 反编译里有两处），进程内 JVM 一 exit 整个启动器就跟着没了。
/// 也刻意不让 Java 侧发一个网络请求：重打包 JRE 里没有 `cacerts`，Java 的 HTTPS 只会报
/// `unable to find valid certification path`，所以每一颗库都由我们经镜像候选先落盘。
struct InProcInstall<'a> {
    app: &'a tauri::AppHandle,
    client: &'a reqwest::Client,
    instance_id: &'a str,
    loader: &'a str,
    version: &'a str,
    requested_empty: bool,
    game_dir: &'a Path,
    minecraft: &'a str,
    installer: &'a Path,
    source: &'a str,
}

async fn install_with_inproc_java(ctx: InProcInstall<'_>) -> Result<LoaderInstallResult, String> {
    let raw = installer_entry(ctx.installer, "install_profile.json")
        .ok_or_else(|| "安装器里没有 install_profile.json，认不出它的结构".to_string())?;
    let profile: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("解析 install_profile.json 失败：{e}"))?;
    let json_name = profile
        .get("json")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("version.json")
        .trim_start_matches('/')
        .to_string();
    let child: Value = {
        let bytes = installer_entry(ctx.installer, &json_name)
            .ok_or_else(|| format!("安装器里没有 {json_name}"))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("解析 {json_name} 失败：{e}"))?
    };
    let id = child
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{json_name} 里没有 id"))?
        .to_string();
    let libraries = ctx.game_dir.join("libraries");
    let scratch = ctx
        .installer
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.game_dir.to_path_buf());
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;

    // 安装器把 `net.minecraftforge:forge:<ver>` 那颗 shim jar 直接打在 jar 里，镜像上没有，
    // 官方安装器叫这一步 "extract to local repo"。少铺这一步，启动时会缺一个库。
    let seeded = extract_installer_maven(ctx.installer, &libraries)?;
    let mut log = format!(
        "{} 安装器已认下：profile id {id}，铺出安装器自带库 {seeded} 颗\n",
        ctx.installer.file_name().and_then(os_name).unwrap_or_default()
    );

    // 装完就在同一个界面里点「启动」是常态，而一个进程只能有一个 JVM：谁先建起来，谁的参数
    // 就一路用到底。所以 Java 档位必须跟原版计划算出来的那一档一致（MC 26.4.1 要的是 Java 25）；
    // 装在 21 上、游戏要 25，等于白跑一趟，还要用户重开启动器才看得见区别。
    let required = json_java_major(&child)
        .or_else(|| vanilla_java_major(ctx.game_dir, ctx.minecraft))
        .unwrap_or(21);
    log.push_str(&format!("安装按 Java {required} 跑（与原版计划同一档）\n"));

    let map = installer_placeholders(&ctx, &profile, &libraries, &scratch, &mut log)?;
    // 有些 data 项指向的库既不在安装器里、也不在镜像上（比如 server 侧才生成的
    // `net.minecraft:client:<ver>`），客户端用不到就不拦，缺了再说。
    let processors = processors_for_side(&profile, "client");
    if processors.is_empty() {
        return Err(format!(
            "{} 的这个版本没有客户端侧的 processor，但也没有可直接下载的成品——手机这条路暂时接不了",
            ctx.loader
        ));
    }
    let total = processors.len();
    for (index, processor) in processors.iter().enumerate() {
        let jar_coord = processor
            .get("jar")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("第 {} 个安装步骤没有 jar", index + 1))?;
        emit_loader_progress(ctx.app, "补齐安装工具", jar_coord, index as u64 + 1, total as u64);
        let mut classpath = Vec::new();
        classpath.push(
            ensure_repo_library(&ctx, jar_coord, &libraries, &mut log)
                .await?
                .display()
                .to_string(),
        );
        let jar_path = classpath[0].clone();
        if let Some(deps) = processor.get("classpath").and_then(Value::as_array) {
            for dep in deps {
                let Some(coord) = dep.as_str().map(str::trim).filter(|value| !value.is_empty())
                else {
                    continue;
                };
                classpath.push(
                    ensure_repo_library(&ctx, coord, &libraries, &mut log)
                        .await?
                        .display()
                        .to_string(),
                );
            }
        }
        let main_class = manifest_main_class(Path::new(&jar_path))
            .ok_or_else(|| format!("{jar_coord} 的清单里没有 Main-Class，无法进程内执行"))?;
        let args: Vec<String> = processor
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let args = substitute_tokens(&args, &map)?;
        println!(
            "[aurora-boot] 安装步骤 {}/{}：{main_class} {}",
            index + 1,
            total,
            args.join(" ")
        );
        let app = ctx.app.clone();
        let main_for_log = main_class.clone();
        let step_started = std::time::Instant::now();
        let text = tokio::task::spawn_blocking(move || {
            crate::android_boot::run_java_headless(
                &app,
                required,
                &classpath,
                &main_class,
                &args,
                &[],
            )
        })
        .await
        .map_err(|e| format!("安装步骤线程失败：{e}"))??;
        // 耗时只当参考，判据是下面那条 sha1：26.4.1 的 1351 条补丁在真机上 4.4 s 就跑完，
        // 产物 85 MB 且 sha1 与宿主逐字节相同，所以「个位数秒」不等于「没走完」。
        println!(
            "[aurora-boot] 安装步骤 {}/{} 返回，用了 {:.1}s",
            index + 1,
            total,
            step_started.elapsed().as_secs_f64()
        );
        log.push_str(&format!("{main_for_log} ✓ {}\n", last_line(&text)));
        // profile 自带的 `outputs` 是「这颗产物应该长成什么样」唯一的官方口径
        // （`{"{PATCHED}": "{PATCHED_SHA}"}`），对不上就是白跑，别把半截 jar 留给启动。
        if let Some(outputs) = processor.get("outputs").and_then(Value::as_object) {
            for (path_token, sha_token) in outputs {
                let path = substitute_tokens(&[path_token.clone()], &map)?
                    .pop()
                    .unwrap_or_default();
                // `to_string()` 会把 JSON 的引号一起带出来（`"{PATCHED_SHA}"` 变成 16 个字符），
                // 替换完token 后首尾那对字面 `"` 留在串上，sha1 就永远对不上——26.4.1 那颗
                // 已经字节正确（f665d229…）却被判失败的产物就是这么来的。取字符串值本身。
                let expected = substitute_tokens(&[sha_token.as_str().unwrap_or_default().to_string()], &map)?
                    .pop()
                    .unwrap_or_default()
                    .trim_matches(|c: char| c == '\'' || c == '"')
                    .to_lowercase();
                if expected.is_empty() {
                    continue;
                }
                let name = Path::new(&path)
                    .file_name()
                    .and_then(os_name)
                    .unwrap_or_default();
                // 界面日志会随页面切走丢掉，sha1 这条终局判据必须留在 logcat 里，
                // 否则「跑完了」和「跑对了」在真机上没法分开取证。
                match file_sha1(Path::new(&path)) {
                    Ok(actual) if actual == expected => {
                        println!("[aurora-boot] 产物校验 ✓ {name} sha1 {actual}");
                        log.push_str(&format!("产物校验 ✓ {name} sha1 {actual}\n"));
                    }
                    Ok(actual) => {
                        println!("[aurora-boot] 产物校验 ✗ {name} sha1 {actual}（安装器期望 {expected}）");
                        return Err(format!(
                            "安装步骤跑完了，但 {name} 的 sha1 是 {actual}，安装器期望 {expected}"
                        ));
                    }
                    Err(error) => {
                        println!("[aurora-boot] 产物校验 ✗ {name} 读不出来：{error}");
                        return Err(format!("安装步骤跑完了，但产物 {path} 读不出来：{error}"));
                    }
                }
            }
        }
    }

    let version_dir = ctx.game_dir.join("versions").join(&id);
    fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;
    let json_path = version_dir.join(format!("{id}.json"));
    write_atomic(
        &json_path,
        &serde_json::to_vec_pretty(&child).map_err(|e| e.to_string())?,
    )?;
    log.insert_str(0, &format!("写入版本清单：{}\n", json_path.display()));
    println!("[aurora-boot] 写入版本清单：{}", json_path.display());
    update_instance_loader(ctx.app, ctx.instance_id, ctx.version, &id)?;
    if ctx.requested_empty {
        log = format!(
            "版本留空，已取 {} 最新稳定版 {}\n{}",
            ctx.loader, ctx.version, log
        );
    }
    Ok(LoaderInstallResult {
        version_id: id,
        installer: json_path.display().to_string(),
        log: tail_log(&log, 4000),
    })
}

/// 从安装器 jar 里读一个条目。安装器就是普通 zip，`install_profile.json`、`version.json`、
/// `data/client.lzma`、`maven/**` 全在里面。
fn installer_entry(jar: &Path, name: &str) -> Option<Vec<u8>> {
    let file = fs::File::open(jar).ok()?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
    let mut entry = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut entry, &mut buf).ok()?;
    Some(buf)
}

/// 把安装器 jar 里的 `maven/**` 铺到库目录。已经在那儿的文件不覆盖——
/// 上一次安装跑完的产物（`*-client.jar`）比安装器里那份旧的更该留着。
fn extract_installer_maven(jar: &Path, libraries: &Path) -> Result<usize, String> {
    let file = fs::File::open(jar).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let mut count = 0usize;
    for index in 0..archive.len() {
        let mut entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let name = entry.name().to_string();
        let Some(rel) = name.strip_prefix("maven/") else {
            continue;
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        let target = libraries.join(rel);
        if target.exists() {
            continue;
        }
        let mut buf = Vec::new();
        if std::io::Read::read_to_end(&mut entry, &mut buf).is_err() {
            continue;
        }
        write_atomic(&target, &buf)?;
        count += 1;
    }
    Ok(count) }

/// 占位符表：官方安装器硬编码的那几个，加上 `data` 里每一项。
/// `data` 的值有三种写法——`[坐标]` 是库目录里的文件，`/xxx` 是安装器 jar 内部的条目，
/// `'文本'` 是字面量。解释错了，Java 只会回一句看不出所以然的 `FileNotFoundException`。
fn installer_placeholders(
    ctx: &InProcInstall<'_>,
    profile: &Value,
    libraries: &Path,
    scratch: &Path,
    log: &mut String,
) -> Result<BTreeMap<String, String>, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let vanilla_jar = ctx
        .game_dir
        .join("versions")
        .join(ctx.minecraft)
        .join(format!("{}.jar", ctx.minecraft));
    let put = |map: &mut BTreeMap<String, String>, key: &str, value: &Path| {
        map.insert(key.to_string(), value.display().to_string());
    };
    put(&mut map, "ROOT", ctx.game_dir);
    put(&mut map, "INSTALLER", ctx.installer);
    put(&mut map, "LIBRARY_DIR", libraries);
    put(&mut map, "MINECRAFT_JAR", &vanilla_jar);
    put(&mut map, "MINECRAFT_CLIENT", &vanilla_jar);
    put(&mut map, "JAR_DIR", libraries);
    map.insert("SIDE".to_string(), "client".to_string());
    // 官方安装器里 client 这一侧的路径前缀是空串，server 才是 "server/"。
    map.insert("SIDEPATH".to_string(), String::new());
    map.insert(
        "NAME".to_string(),
        profile
            .get("profile")
            .and_then(Value::as_str)
            .unwrap_or("forge")
            .to_string(),
    );
    map.insert(
        "VERSION".to_string(),
        profile
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    );
    map.insert(
        "MINECRAFT_VERSION".to_string(),
        ctx.minecraft.to_string(),
    );
    let data = match profile.get("data").and_then(Value::as_object) {
        Some(values) => values.clone(),
        None => Default::default(),
    };
    for (key, entry) in data {
        let Some(token) = installer_data_value(&entry, "client") else {
            continue;
        };
        let token = token.trim().to_string();
        let value = if let Some(coord) = token
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        {
            match installer_coord_path(coord) {
                Some(rel) => libraries.join(rel).display().to_string(),
                None => continue,
            }
        } else if let Some(inner) = token.strip_prefix('/') {
            // `BINPATCH = /data/client.lzma`：这颗只在安装器 jar 里，得先搬到磁盘，
            // Java 工具只认文件路径。
            let name = inner.rsplit('/').next().unwrap_or(inner);
            let target = scratch.join(format!("aurora-{}-{name}", ctx.loader));
            if !target.exists() {
                let bytes = installer_entry(ctx.installer, inner)
                    .ok_or_else(|| format!("安装器里没有 {inner}（占位符 {key}）"))?;
                write_atomic(&target, &bytes)?;
                log.push_str(&format!("取出 {inner}（{} B）\n", bytes.len()));
            }
            target.display().to_string()
        } else {
            token.trim_matches('\'').to_string()
        };
        map.insert(key, value);
    }
    Ok(map)
}

/// `data[KEY]` 有两种形状：`{"client": "…", "server": "…"}` 和裸字符串。
fn installer_data_value(entry: &Value, side: &str) -> Option<String> {
    match entry {
        Value::String(text) => Some(text.clone()),
        Value::Object(map) => map
            .get(side)
            .or_else(|| map.get("common"))
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// Maven 坐标 → 仓库相对路径，认安装器写法 `group:artifact:version:classifier@ext`。
/// `launch::maven_path` 只会发 `.jar` 尾巴，而 data 里有 `@zip`/`@txt`，差一个后缀
/// 就是去要一个 404。
fn installer_coord_path(coord: &str) -> Option<String> {
    let cleaned = coord
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_matches('\'');
    let (body, ext) = match cleaned.split_once('@') {
        Some((body, ext)) if !ext.trim().is_empty() => (body, ext.trim().to_string()),
        _ => (cleaned, "jar".to_string()),
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 3 || parts[0].is_empty() || parts[1].is_empty() || parts[2].is_empty() {
        return None;
    }
    let stem = match parts.get(3).map(|value| value.trim()).filter(|value| !value.is_empty()) {
        Some(classifier) => format!("{}-{}-{}", parts[1], parts[2], classifier),
        None => format!("{}-{}", parts[1], parts[2]),
    };
    Some(format!(
        "{}/{}/{}/{}.{}",
        parts[0].replace('.', "/"),
        parts[1],
        parts[2],
        stem,
        ext
    ))
}

/// 只留下这一侧要跑的步骤：`sides` 缺省表示两侧都跑。MC 26.4.1 那颗 Forge 的四个
/// installertools 步骤全标着 `server`，客户端只剩 binarypatcher 一步——按 `sides` 过滤
/// 正是这一步在手机上可行的原因。
fn processors_for_side(profile: &Value, side: &str) -> Vec<Value> {
    profile
        .get("processors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|processor| {
            match processor.get("sides").and_then(Value::as_array) {
                Some(sides) => sides.iter().filter_map(Value::as_str).any(|value| value == side),
                None => true,
            }
        })
        .cloned()
        .collect()
}

/// 替换 `{KEY}`。认不出的全大写占位符直接报错，而不是原样递给 Java——留着一个
/// `{MC_SLIM}` 只会换来一句看不出所以然的报错。
fn substitute_tokens(items: &[String], map: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let mut text = raw.clone();
        for (key, value) in map {
            let token = format!("{{{key}}}");
            if text.contains(&token) {
                text = text.replace(&token, value);
            }
        }
        if let Some(start) = text.find('{') {
            let rest = &text[start..];
            if let Some(end) = rest.find('}') {
                let inner = &rest[1..end];
                if inner.len() > 1 && inner.chars().all(|c| c.is_uppercase() || c == '_') {
                    return Err(format!(
                        "安装器参数里有没认出的占位符 {{{inner}}}（原文 {raw}）"
                    ));
                }
            }
        }
        out.push(text);
    }
    Ok(out)
}

/// 读 jar 清单的 `Main-Class`。
fn manifest_main_class(jar: &Path) -> Option<String> {
    let bytes = installer_entry(jar, "META-INF/MANIFEST.MF")?;
    main_class_from_manifest(&String::from_utf8_lossy(&bytes))
}

/// 清单里超过 72 字节的值会折行，续行以一个空格开头；不拼回去，长类名就会被截断。
fn main_class_from_manifest(raw: &str) -> Option<String> {
    let text = raw.replace("\r\n", "\n");
    let mut logical: Vec<String> = Vec::new();
    for line in text.lines() {
        match line.strip_prefix(' ') {
            Some(rest) if !logical.is_empty() => logical.last_mut()?.push_str(rest),
            _ => logical.push(line.to_string()),
        }
    }
    logical
        .iter()
        .find_map(|row| row.strip_prefix("Main-Class:"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 版本 JSON 里的 `javaVersion.majorVersion`；没写就当没写，交给上一层兜底。
fn json_java_major(value: &Value) -> Option<u32> {
    value
        .get("javaVersion")
        .and_then(|item| item.get("majorVersion"))
        .and_then(Value::as_u64)
        .map(|major| major as u32)
}

/// 加载器自己的 JSON 经常不带 javaVersion（Forge 26.4.1 那份就没有），照抄原版的。
fn vanilla_java_major(game_dir: &Path, minecraft: &str) -> Option<u32> {
    let raw = fs::read(
        game_dir
            .join("versions")
            .join(minecraft)
            .join(format!("{minecraft}.json")),
    )
    .ok()?;
    json_java_major(&serde_json::from_slice(&raw).ok()?)
}

fn last_line(text: &str) -> &str {
    text.trim_end()
        .rsplit(" → ")
        .next()
        .unwrap_or(text.trim())
}

fn os_name(value: &std::ffi::OsStr) -> Option<String> {
    Some(value.to_string_lossy().to_string())
}

/// 安装器要用的一颗库：先认库目录里已有的（安装器自带、上一次下载留的），没有就按
/// 「Forge 官方 → NeoForge 官方 → Maven 中央」三个源各试镜像候选。这三颗源都在 Java 侧
/// 够不着的地方（没 `cacerts`），只能由我们自己下。
async fn ensure_repo_library(
    ctx: &InProcInstall<'_>,
    coord: &str,
    libraries: &Path,
    log: &mut String,
) -> Result<PathBuf, String> {
    let rel = installer_coord_path(coord).ok_or_else(|| format!("认不出坐标 {coord}"))?;
    let target = libraries.join(&rel);
    if target.is_file() {
        return Ok(target);
    }
    let mut failures = Vec::new();
    for base in [
        "https://maven.minecraftforge.net/",
        "https://maven.neoforged.net/releases/",
        "https://repo1.maven.org/maven2/",
    ] {
        let urls = crate::launch::candidates(&format!("{base}{rel}"), ctx.source, ctx.minecraft);
        match download_to_progressing(
            ctx.app,
            ctx.client,
            &urls,
            &target,
            None,
            0,
            "补齐安装工具",
            coord,
        )
        .await
        {
            Ok(()) => {
                log.push_str(&format!("补安装工具 {coord} ✓（{base}）\n"));
                return Ok(target);
            }
            Err(err) => {
                fs::remove_file(&target).ok();
                failures.push(format!("{base}：{}", tail_log(&err, 160)));
            }
        }
    }
    Err(format!(
        "{coord} 三个源都没拉到（{} 条候选）：{}",
        failures.len(),
        failures.last().cloned().unwrap_or_default()
    ))
}

async fn install_inner(
    app: tauri::AppHandle,
    instance_id: String,
    loader: String,
    version: String,
) -> Result<LoaderInstallResult, String> {
    if loader == "vanilla" {
        return install_vanilla(app, instance_id, version).await;
    }
    if loader == "optifine" {
        return install_optifine(app, instance_id, version).await;
    }
    if loader == "liteloader" {
        return install_liteloader(app, instance_id).await;
    }
    if !matches!(
        loader.as_str(),
        "fabric" | "legacyfabric" | "forge" | "neoforge" | "cleanroom"
    ) {
        return Err("该加载器没有可用的自动安装方式，请使用官方页面手动导入".into());
    }
    let instance = read_instances(&app)?
        .into_iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    let game_dir = PathBuf::from(&instance.directory).join("game");
    let minecraft = instance.minecraft_version.clone();
    let client = http_client(&app)?;
    // 界面上那句「可留空，自动安装最新稳定版」得在后端兑现，否则管理页的按钮写着
    // 「自动安装」、点下去回一句「加载器版本不能为空」。手机上敲不进版本号，只能由我们取。
    let requested = version.trim().to_string();
    let version = match requested.as_str() {
        "" => match loader.as_str() {
            "fabric" | "legacyfabric" => {
                let raw = fetch(&client, &fabric_meta_loader_url(&loader, &minecraft)).await?;
                let values: Vec<Value> = serde_json::from_slice(&raw)
                    .map_err(|e| format!("加载器版本列表解析失败：{e}"))?;
                latest_loader_from_meta(&values).ok_or_else(|| {
                    format!("{} 的 {loader} 版本列表里没有稳定版", minecraft)
                })?
            }
            _ => return Err("加载器版本不能为空".into()),
        },
        given => given.to_string(),
    };
    if requested.is_empty() {
        // 只把这句写进安装日志的话，下库一断网就连「取到了哪个版本」都留不下；
        // 手机上点一次自动安装要等几分钟，先落到 logcat 才有可核对的回执。
        println!("[aurora-boot] 加载器版本留空：已取 {loader} 的 {minecraft} 最新稳定版 {version}");
    }
    let source = crate::launch::resolve_download_source(&client, &crate::read_settings(&app).download_source)
        .await;
    ensure_vanilla(&app, &client, &game_dir, &minecraft, &source).await?;
    // 没有可执行 JVM 时（APK 必然如此，桌面端也可能没装 Java），Fabric 走 meta 的
    // profile 接口自己落盘，不再依赖 `java -jar installer`。
    let java = crate::launch::find_java(instance.java_path.as_deref(), 8);
    if matches!(loader.as_str(), "fabric" | "legacyfabric")
        && (cfg!(target_os = "android") || java.is_err())
    {
        let mut result = install_fabric_profile(
            &app,
            &client,
            &instance_id,
            &loader,
            &game_dir,
            &minecraft,
            &version,
            &source,
        )
        .await?;
        if requested.is_empty() {
            result.log = format!(
                "版本留空，已取 {} 最新稳定版 {version}\n{}",
                loader, result.log
            );
        }
        return Ok(result);
    }
    let url = installer_url(&client, &loader, &minecraft, &version).await?;
    if !allowed_installer_url(&url) {
        return Err("安装器来源不在官方白名单内".into());
    }
    let file_name = reqwest::Url::parse(&url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .and_then(|segments| segments.last())
                .map(str::to_string)
        })
        .and_then(|name| safe_filename(&name))
        .unwrap_or_else(|| format!("{loader}-installer.jar"));
    let installer = PathBuf::from(&instance.directory)
        .join("downloads")
        .join(&file_name);
    // 安装器 jar 是 5–50 MB 的单文件，共用客户端的 45s 整体超时会在慢链路上把它掐成半截，
    // 而 zip 读到一半只会报「认不出结构」，看不出是断流。大文件一律走放宽超时的客户端。
    let big = crate::http_client_long(&app, 600)?;
    let installer_urls = crate::launch::candidates(&url, &source, &minecraft);
    download_to_progressing(
        &app,
        &big,
        &installer_urls,
        &installer,
        None,
        0,
        "下载安装器",
        &file_name,
    )
    .await?;
    emit_loader_progress(&app, "校验安装器", &file_name, 1, 1);

    // 先把安装器要用的库全部经镜像候选预置好，官方安装器见到本地文件
    // 哈希匹配就会跳过下载，绕开它内部无重试、无超时的下载器。
    if matches!(loader.as_str(), "forge" | "neoforge" | "cleanroom") {
        predownload_installer_libraries(
            &app,
            &big,
            &installer,
            &game_dir,
            &source,
            &minecraft,
        )
        .await?;
    }

    // 手机里没有可执行的 `java`，官方安装器只能靠进程内 JVM 一步步搬；桌面端照旧
    // 起子进程走那条已经跑了很多年的路。用 `cfg!` 而不是 `#[cfg]`，两边都参与编译。
    if cfg!(target_os = "android") && matches!(loader.as_str(), "forge" | "neoforge" | "cleanroom")
    {
        return install_with_inproc_java(InProcInstall {
            app: &app,
            client: &big,
            instance_id: &instance_id,
            loader: &loader,
            version: &version,
            requested_empty: requested.is_empty(),
            game_dir: &game_dir,
            minecraft: &minecraft,
            installer: &installer,
            source: &source,
        })
        .await;
    }

    let java = java?;
    let build_command = |attempt: u32| {
        let mut command = tokio::process::Command::new(&java);
        command.current_dir(&game_dir);
        match loader.as_str() {
            "fabric" | "legacyfabric" => {
                command
                    .arg("-jar")
                    .arg(&installer)
                    .arg("client")
                    .arg("-dir")
                    .arg(&game_dir)
                    .arg("-mcversion")
                    .arg(&minecraft)
                    .arg("-loader")
                    .arg(&version);
            }
            "forge" | "neoforge" => {
                command
                    .arg("-jar")
                    .arg(&installer)
                    .arg("--installClient")
                    .arg(&game_dir);
            }
            "cleanroom" => {
                command
                    .arg("-jar")
                    .arg(&installer)
                    .arg("--directory")
                    .arg(&game_dir)
                    .arg("--yes")
                    .arg("--no-gui");
            }
            _ => {}
        }
        let _ = attempt;
        command
    };
    let mut combined_log = String::new();
    let output = {
        let mut output = None;
        let mut last_error: Option<String> = None;
        for attempt in 1..=3 {
            emit_loader_progress(
                &app,
                "运行安装器",
                &file_name,
                attempt as u64,
                3,
            );
            let result =
                match run_installer_with_timeout(
                    build_command(attempt),
                    INSTALLER_ATTEMPT_TIMEOUT,
                    "安装器",
                )
                .await
                {
                    Ok(result) => result,
                    Err(error) => {
                        combined_log
                            .push_str(&format!("--- 第 {attempt} 次尝试 ---\n{error}\n"));
                        last_error = Some(error);
                        continue;
                    }
                };
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            combined_log.push_str(&format!("--- 第 {attempt} 次尝试 ---
{log}
"));
            if result.status.success() {
                output = Some(result);
                break;
            }
            if attempt < 3 {
                let failed = failed_libraries_from_log(&log);
                if !failed.is_empty() {
                    let source_hint = source.as_str();
                    let total = failed.len() as u64;
                    for (index, name) in failed.iter().enumerate() {
                        emit_loader_progress(
                            &app,
                            "预下载缺失库",
                            name,
                            index as u64,
                            total,
                        );
                    }
                    let lines = predownload_failed_libraries(
                        &client,
                        &game_dir,
                        &failed,
                        source_hint,
                    )
                    .await;
                    combined_log.push_str(&lines);
                }
            } else {
                output = Some(result);
            }
        }
        output.ok_or_else(|| last_error.unwrap_or_else(|| "安装器未产生输出".to_string()))?
    };
    let log = combined_log.clone();
    if !output.status.success() {
        return Err(format!(
            "安装器退出码 {}（已自动重试 3 次），日志：{}",
            output.status.code().unwrap_or(-1),
            tail_log(&log, 3000)
        ));
    }
    let version_id = find_installed_version(&game_dir, &loader, &version)
        .ok_or_else(|| "安装器完成，但没有找到新生成的版本 JSON".to_string())?;

    let mut all = read_instances(&app)?;
    if let Some(item) = all.iter_mut().find(|item| item.id == instance_id) {
        item.loader_version = Some(version.clone());
        item.launch_version_id = Some(version_id.clone());
        item.state = "ready".into();
        let updated = item.clone();
        write_instance_meta(&updated)?;
    }
    write_instances(&app, &all)?;
    Ok(LoaderInstallResult {
        version_id,
        installer: installer.display().to_string(),
        log: log
            .chars()
            .rev()
            .take(8000)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
    })
}

async fn install_optifine(
    app: tauri::AppHandle,
    instance_id: String,
    version: String,
) -> Result<LoaderInstallResult, String> {
    let instance = read_instances(&app)?
        .into_iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    let game_dir = PathBuf::from(&instance.directory).join("game");
    let minecraft = instance.minecraft_version.clone();
    let client = http_client(&app)?;
    let source = crate::launch::resolve_download_source(&client, &crate::read_settings(&app).download_source).await;
    ensure_vanilla(&app, &client, &game_dir, &minecraft, &source).await?;

    let name = if version.trim().is_empty() {
        // 参考 PCL：版本列表优先 BMCLAPI JSON（稳定），失败回退官网 HTML 解析。
        match optifine_versions_bmclapi(&client, &minecraft).await {
            Some(versions) => versions
                .first()
                .cloned()
                .ok_or_else(|| format!("OptiFine 没有适配 {minecraft} 的版本"))?,
            None => {
                let html = optifine_get_text(
                    &client,
                    "https://optifine.net/downloads",
                    Some("https://optifine.net"),
                )
                .await?;
                optifine_versions_for_page(&html, &minecraft)
                    .first()
                    .cloned()
                    .ok_or_else(|| format!("OptiFine 官网没有找到适配 {minecraft} 的版本"))?
            }
        }
    } else {
        normalize_optifine_name(&version)
    };
    if !name.starts_with(&format!("OptiFine_{minecraft}_")) {
        return Err(format!("OptiFine 版本 {name} 不匹配 Minecraft {minecraft}"));
    }

    let token = optifine_download_token(&client, &name).await?;
    let bytes = crate::download_bytes_retry(
        || {
            client
                .get(format!(
                    "https://optifine.net/downloadx?f={name}.jar&x={token}"
                ))
                .header("User-Agent", OPTIFINE_UA)
                .header("Referer", format!("https://optifine.net/adloadx?f={name}.jar"))
        },
        "下载 OptiFine 安装器",
        crate::DOWNLOAD_ATTEMPTS,
        |downloaded, total| {
            emit_loader_progress(&app, "下载 OptiFine 安装器", &format!("{name}.jar"), downloaded, total)
        },
    )
    .await?;
    if bytes.len() > OPTIFINE_MAX_BYTES {
        return Err("OptiFine 安装器体积异常".into());
    }
    verify_jar_contains(&bytes, "optifine/Installer.class")?;
    let downloads = PathBuf::from(&instance.directory).join("downloads");
    let installer = downloads.join(format!("{name}.jar"));
    write_atomic(&installer, &bytes)?;
    let driver = downloads.join("AuroraOptiFineDriver.class");
    write_atomic(&driver, OPTIFINE_DRIVER)?;

    let java = crate::launch::find_java(instance.java_path.as_deref(), 8)?;
    let separator = if cfg!(windows) { ";" } else { ":" };
    let mut command = tokio::process::Command::new(&java);
    command
        .arg("-cp")
        .arg(format!(
            "{}{separator}{}",
            installer.display(),
            driver.display()
        ))
        .arg("AuroraOptiFineDriver")
        .arg(&game_dir);
    let output = run_installer_with_timeout(
        command,
        INSTALLER_ATTEMPT_TIMEOUT,
        "OptiFine 安装器",
    )
    .await?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "OptiFine 安装器退出码 {}，日志：{}",
            output.status.code().unwrap_or(-1),
            tail_log(&log, 2000)
        ));
    }
    let edition = name
        .trim_start_matches(&format!("OptiFine_{minecraft}_"))
        .to_string();
    let mut result = finish_install(
        &app,
        &instance_id,
        &game_dir,
        "optifine",
        &minecraft,
        &name,
        &installer,
        &log,
    )?;
    result.installer = edition;
    Ok(result)
}

/// Read `timestamp`/`buildNumber` out of a small maven-metadata.xml.
fn snapshot_file_name(metadata_xml: &str) -> Option<String> {
    let between = |tag: &str| -> Option<String> {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let start = metadata_xml.find(&open)? + open.len();
        let end = metadata_xml[start..].find(&close)? + start;
        Some(metadata_xml[start..end].trim().to_string())
    };
    let timestamp = between("timestamp")?;
    let build = between("buildNumber")?;
    Some(format!("{timestamp}-{build}"))
}

fn library_repo_base(name: &str, declared: Option<&str>) -> String {
    if let Some(url) = declared {
        if !url.trim().is_empty() {
            return url.trim_end_matches('/').to_string();
        }
    }
    if name.starts_with("org.spongepowered:") {
        SPONGE_REPO.to_string()
    } else if name.starts_with("org.ow2.asm:") {
        MAVEN_CENTRAL.to_string()
    } else {
        "https://libraries.minecraft.net".to_string()
    }
}

fn maven_relative_path(name: &str) -> String {
    let parts: Vec<&str> = name.split(':').collect();
    let (group, artifact, version) = match parts.as_slice() {
        [group, artifact, version] => (*group, *artifact, *version),
        _ => return String::new(),
    };
    format!(
        "{}/{}/{}/{}-{}.jar",
        group.replace('.', "/"),
        artifact,
        version,
        artifact,
        version
    )
}

async fn install_liteloader(
    app: tauri::AppHandle,
    instance_id: String,
) -> Result<LoaderInstallResult, String> {
    let instance = read_instances(&app)?
        .into_iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    let game_dir = PathBuf::from(&instance.directory).join("game");
    let minecraft = instance.minecraft_version.clone();
    let client = http_client(&app)?;
    let source = crate::launch::resolve_download_source(&client, &crate::read_settings(&app).download_source).await;
    ensure_vanilla(&app, &client, &game_dir, &minecraft, &source).await?;

    let raw = fetch(&client, LITELOADER_META).await?;
    let meta: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("LiteLoader 元数据解析失败：{e}"))?;
    let node = meta
        .pointer(&format!("/versions/{minecraft}"))
        .cloned()
        .ok_or_else(|| format!("LiteLoader 官方最高支持 1.12.2，没有适配 {minecraft} 的版本"))?;
    let artifact = node
        .pointer("/snapshots/com.mumfrey:liteloader")
        .and_then(|value| value.as_object())
        .ok_or_else(|| "LiteLoader 元数据缺少构建信息".to_string())?;
    let version_str = artifact
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or("SNAPSHOT")
        .to_string();
    let md5_expected = artifact
        .get("md5")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    let mut log = String::new();

    // Resolve the timestamped snapshot file name via maven-metadata.xml.
    let metadata_url = format!(
        "{LITELOADER_REPO}com/mumfrey/liteloader/{version_str}/maven-metadata.xml"
    );
    // metadata.xml 拿不到就回退到固定名；重试交给 fetch。
    let core_name = match fetch(&client, &metadata_url).await {
        Ok(xml) => match snapshot_file_name(&String::from_utf8_lossy(&xml)) {
            Some(snapshot) => format!("liteloader-{minecraft}-{snapshot}.jar"),
            None => format!("liteloader-{version_str}.jar"),
        },
        Err(_) => format!("liteloader-{version_str}.jar"),
    };
    let core_url = format!("{LITELOADER_REPO}com/mumfrey/liteloader/{version_str}/{core_name}");
    let core_bytes = fetch(&client, &core_url).await?;
    if !verify_jar_contains(
        &core_bytes,
        "com/mumfrey/liteloader/launch/LiteLoaderTweaker.class",
    )? {
        return Err("下载的 LiteLoader 核心 JAR 缺少 LiteLoaderTweaker，已中止".into());
    }
    {
        use md5::Digest as Md5Digest;
        let actual = hex::encode(md5::Md5::digest(&core_bytes));
        if !md5_expected.is_empty() && actual != md5_expected.to_lowercase() {
            log.push_str(&format!(
                "注意：官方元数据 md5（{md5_expected}）与实际（{actual}）不一致，已按“有效 JAR 且包含 Tweaker”放行。\n"
            ));
        }
    }

    // Collect the libraries the official installer would write into the
    // profile: the core artifact plus everything listed under snapshots.
    let mut libraries: Vec<(String, Option<String>)> = vec![(
        format!("com.mumfrey:liteloader:{version_str}"),
        Some(LITELOADER_REPO.to_string()),
    )];
    if let Some(list) = node
        .pointer("/snapshots/libraries")
        .and_then(|value| value.as_array())
    {
        for item in list {
            if let Some(name) = item.get("name").and_then(|value| value.as_str()) {
                let url = item
                    .get("url")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
                if !libraries.iter().any(|(existing, _)| existing == name) {
                    libraries.push((name.to_string(), url));
                }
            }
        }
    }
    if let Some(list) = artifact
        .get("libraries")
        .and_then(|value| value.as_array())
    {
        for item in list {
            if let Some(name) = item.get("name").and_then(|value| value.as_str()) {
                if !libraries.iter().any(|(existing, _)| existing == name) {
                    libraries.push((name.to_string(), None));
                }
            }
        }
    }

    // Pre-download every dependency into its maven path; snapshot artifacts
    // are stored under the plain -SNAPSHOT file name the JSON references.
    for (name, declared) in &libraries {
        if name == &format!("com.mumfrey:liteloader:{version_str}") {
            continue;
        }
        let base = library_repo_base(name, declared.as_deref());
        let relative = maven_relative_path(name);
        let target = game_dir.join("libraries").join(&relative);
        if target.exists() {
            continue;
        }
        if name.ends_with("-SNAPSHOT") {
            let metadata_url = format!(
                "{base}/{}/maven-metadata.xml",
                relative
                    .rsplit_once('/')
                    .map(|(dir, _)| dir)
                    .unwrap_or_default()
            );
            let xml = match fetch(&client, &metadata_url).await {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => String::new(),
            };
            let snapshot = snapshot_file_name(&xml)
                .ok_or_else(|| format!("无法解析快照依赖 {name}（{metadata_url}）"))?;
            let parts: Vec<&str> = name.split(':').collect();
            if parts.len() != 3 {
                return Err(format!("无法解析依赖坐标 {name}"));
            }
            let real_url = format!(
                "{base}/{}/{}/{}-{}-{}.jar",
                parts[0].replace('.', "/"),
                parts[2],
                parts[1],
                parts[2],
                snapshot
            );
            let bytes = fetch(&client, &real_url).await?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            write_atomic(&target, &bytes)?;
            log.push_str(&format!("已下载 {name}（快照 {snapshot}）\n"));
            continue;
        }
        let bytes = fetch(&client, &format!("{base}/{relative}")).await?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        write_atomic(&target, &bytes)?;
        log.push_str(&format!("已下载 {name}\n"));
    }

    // Store the core jar under the -SNAPSHOT path the version JSON references.
    let core_relative =
        format!("com/mumfrey/liteloader/{version_str}/liteloader-{version_str}.jar");
    let core_target = game_dir.join("libraries").join(&core_relative);
    if !core_target.exists() {
        if let Some(parent) = core_target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        write_atomic(&core_target, &core_bytes)?;
    }

    // Build the launchwrapper version JSON the way the official installer does.
    let parent_path = game_dir
        .join("versions")
        .join(&minecraft)
        .join(format!("{minecraft}.json"));
    let parent_text =
        fs::read_to_string(&parent_path).map_err(|e| format!("读取原版版本 JSON 失败：{e}"))?;
    let parent: Value = serde_json::from_str(&parent_text).map_err(|e| e.to_string())?;
    let parent_args = parent
        .get("minecraftArguments")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    let id = format!("{minecraft}-LiteLoader");
    let mut child_libraries = Vec::new();
    for (name, declared) in &libraries {
        let mut entry = serde_json::json!({ "name": name });
        match declared {
            Some(url) => entry["url"] = serde_json::json!(url),
            None => {
                let base = library_repo_base(name, None);
                if base != "https://libraries.minecraft.net" {
                    entry["url"] = serde_json::json!(format!("{base}/"));
                }
            }
        }
        child_libraries.push(entry);
    }
    let child = serde_json::json!({
        "id": id,
        "inheritsFrom": minecraft,
        "releaseTime": "2017-11-28T00:00:00+00:00",
        "time": "2017-11-28T00:00:00+00:00",
        "type": "release",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "minecraftArguments": format!(
            "--tweakClass com.mumfrey.liteloader.launch.LiteLoaderTweaker {parent_args}"
        ),
        "libraries": child_libraries,
    });
    let version_dir = game_dir.join("versions").join(&id);
    fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;
    let version_json = version_dir.join(format!("{id}.json"));
    let version_bytes = serde_json::to_vec_pretty(&child).map_err(|e| e.to_string())?;
    write_atomic(&version_json, &version_bytes)?;

    let installer = game_dir.join("libraries").join(&core_relative);
    finish_install(
        &app,
        &instance_id,
        &game_dir,
        "liteloader",
        &minecraft,
        artifact
            .get("build")
            .and_then(|value| value.as_str())
            .unwrap_or(&version_str),
        &installer,
        &log,
    )
}

const OPTIFINE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AuroraLauncher";
const OPTIFINE_MAX_BYTES: usize = 40 * 1024 * 1024;
const OPTIFINE_DRIVER: &[u8] = include_bytes!("../resources/AuroraOptiFineDriver.class");
const LITELOADER_META: &str = "http://dl.liteloader.com/versions/versions.json";
const LITELOADER_REPO: &str = "http://repo.mumfrey.com/content/repositories/snapshots/";
const SPONGE_REPO: &str = "https://repo.spongepowered.org/maven/";
const MAVEN_CENTRAL: &str = "https://repo1.maven.org/maven2/";

/// Normalize an OptiFine build identifier: accept `OptiFine_1.20.1_HD_U_I6`,
/// `OptiFine_1.20.1_HD_U_I6.jar` or `preview_...`; returns the jar file stem.
pub(crate) fn normalize_optifine_name(value: &str) -> String {
    value
        .trim()
        .trim_end_matches(".jar")
        .trim_start_matches("preview_")
        .trim_start_matches('/')
        .to_string()
}

/// Extract `OptiFine_<mc>_<edition>` candidates from the official downloads
/// page (`adloadx?f=<name>.jar` links), newest first.
pub(crate) fn optifine_names_from_page(html: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in html.split("adloadx?f=") {
        let end = match part.find('"').or_else(|| part.find('\'')) {
            Some(index) => index,
            None => continue,
        };
        let raw = &part[..end];
        let name = raw.split('&').next().unwrap_or(raw);
        if !name.ends_with(".jar") {
            continue;
        }
        let normalized = normalize_optifine_name(name);
        if normalized.starts_with("OptiFine_") && !names.contains(&normalized) {
            names.push(normalized);
        }
    }
    names
}

/// OptiFine 版本列表，BMCLAPI（与 PCL 一致的做法）：官网 HTML 反爬不稳定，
/// BMCLAPI 提供 JSON 列表；失败返回 None 由调用方回退官网解析。
async fn optifine_versions_bmclapi(
    client: &reqwest::Client,
    minecraft: &str,
) -> Option<Vec<String>> {
    let raw = crate::download_bytes_retry(
        || client.get("https://bmclapi2.bangbang93.com/optifine/versionList"),
        "OptiFine 版本列表（BMCLAPI）",
        crate::DOWNLOAD_ATTEMPTS,
        |_, _| {},
    )
    .await
    .ok()?;
    let values: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let list = values.as_array()?;
    let mut versions: Vec<String> = list
        .iter()
        .filter_map(|entry| {
            let mc = entry.get("mcversion")?.as_str()?;
            if mc != minecraft {
                return None;
            }
            // 预览版不自动推荐；手动填名字仍可用（normalize_optifine_name）。
            let patch = entry.get("patch")?.as_str()?;
            if patch.contains("pre") {
                return None;
            }
            let kind = entry.get("type")?.as_str()?;
            Some(format!("OptiFine_{mc}_{kind}_{patch}"))
        })
        .collect();
    versions.reverse();
    if versions.is_empty() {
        None
    } else {
        Some(versions)
    }
}

pub(crate) fn optifine_versions_for_page(html: &str, minecraft: &str) -> Vec<String> {
    let prefix = format!("OptiFine_{minecraft}_");
    let mut versions: Vec<String> = optifine_names_from_page(html)
        .into_iter()
        .filter(|name| name.starts_with(&prefix))
        .collect();
    versions.reverse();
    versions
}

async fn optifine_download_token(client: &reqwest::Client, name: &str) -> Result<String, String> {
    // 与 PCL 同样的流程：adloadx 广告页生成一次性 token，解析后拼 downloadx。
    let html = optifine_get_text(
        client,
        &format!("https://optifine.net/adloadx?f={name}.jar"),
        Some("https://optifine.net/downloads"),
    )
    .await?;
    let needle = format!("downloadx?f={name}.jar&x=");
    let start = html
        .find(&needle)
        .ok_or_else(|| "OptiFine 下载页中没有生成下载链接".to_string())?
        + needle.len();
    let rest = &html[start..];
    let token: String = rest
        .chars()
        .take_while(|item| item.is_ascii_hexdigit())
        .collect();
    if token.is_empty() {
        return Err("OptiFine 下载令牌解析失败".into());
    }
    Ok(token)
}

fn verify_jar_contains(bytes: &[u8], entry: &str) -> Result<bool, String> {
    if bytes.len() < 4 || &bytes[..2] != b"PK" {
        return Err("下载内容不是有效的 JAR 文件".into());
    }
    let cursor = std::io::Cursor::new(bytes.to_vec());
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| format!("JAR 解析失败：{e}"))?;
    for index in 0..archive.len() {
        if archive
            .by_index(index)
            .map(|file| file.name() == entry)
            .unwrap_or(false)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn update_instance_loader(
    app: &tauri::AppHandle,
    instance_id: &str,
    loader_version: &str,
    version_id: &str,
) -> Result<(), String> {
    let mut all = read_instances(app)?;
    if let Some(item) = all.iter_mut().find(|item| item.id == instance_id) {
        item.loader_version = Some(loader_version.to_string());
        item.launch_version_id = Some(version_id.to_string());
        item.state = "ready".into();
        let updated = item.clone();
        write_instance_meta(&updated)?;
    }
    write_instances(app, &all)
}

/// Parse the `These libraries failed to download` section the Forge/NeoForge
/// installer prints on failure; returns `group:artifact:version[:classifier]`
/// coordinates.
fn failed_libraries_from_log(log: &str) -> Vec<String> {
    let Some(position) = log.find("These libraries failed to download") else {
        return Vec::new();
    };
    let tail = &log[position..];
    let mut libs = Vec::new();
    for line in tail.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() || line.contains("There was an error") {
            continue;
        }
        let parts: Vec<&str> = line.split(':').collect();
        if !matches!(parts.len(), 3 | 4) {
            continue;
        }
        if parts.iter().any(|part| {
            part.is_empty()
                || !part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        }) {
            continue;
        }
        if !libs.iter().any(|existing| existing == line) {
            libs.push(line.to_string());
        }
    }
    libs
}

/// Maven repo path for a coordinate, tolerating an optional classifier.
fn maven_relative_full(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(':').collect();
    match parts.as_slice() {
        [group, artifact, version] => Some(format!(
            "{}/{}/{}/{}-{}.jar",
            group.replace('.', "/"),
            artifact,
            version,
            artifact,
            version
        )),
        [group, artifact, version, classifier] => Some(format!(
            "{}/{}/{}/{}-{}-{}.jar",
            group.replace('.', "/"),
            artifact,
            version,
            artifact,
            version,
            classifier
        )),
        _ => None,
    }
}

/// Pre-download libraries the installer could not fetch, from mirrors the
/// installer itself does not know about (BMCLAPI, Sponge repo, Maven Central).
/// The installer verifies checksums itself, so a wrong file is simply deleted
/// by the next attempt.
async fn predownload_failed_libraries(
    client: &reqwest::Client,
    game_dir: &Path,
    libs: &[String],
    source: &str,
) -> String {
    let mut report = String::new();
    for name in libs {
        let Some(relative) = maven_relative_full(name) else {
            continue;
        };
        let target = game_dir.join("libraries").join(&relative);
        if target.exists() {
            report.push_str(&format!("预下载跳过（已存在）：{name}
"));
            continue;
        }
        let mut candidates: Vec<String> = vec![
            format!("https://bmclapi2.bangbang93.com/maven/{relative}"),
            format!("https://libraries.minecraft.net/{relative}"),
        ];
        if name.starts_with("org.spongepowered:") {
            candidates.push(format!("https://repo.spongepowered.org/maven/{relative}"));
        }
        candidates.push(format!("https://repo1.maven.org/maven2/{relative}"));
        if source == "bmclapi" || source == "auto" {
            // keep mirror-first ordering above; official fallback last
        } else {
            candidates.reverse();
        }
        let mut downloaded = false;
        for url in &candidates {
            match fetch(client, url).await {
                Ok(bytes) => {
                    if bytes.len() < 4 || &bytes[..2] != b"PK" {
                        report.push_str(&format!("预下载 {name}：{} 不是有效 JAR
", url));
                        continue;
                    }
                    if let Some(parent) = target.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if write_atomic(&target, &bytes).is_ok() {
                        report.push_str(&format!("预下载 {} 成功（{}）
", name, url));
                        downloaded = true;
                        break;
                    }
                }
                Err(error) => {
                    report.push_str(&format!("预下载 {name}：{url} → {error}
"));
                }
            }
        }
        if !downloaded {
            report.push_str(&format!("预下载 {name} 全部来源失败，交由安装器重试
"));
        }
    }
    report
}

fn tail_log(log: &str, limit: usize) -> String {
    log.chars().rev().take(limit).collect::<String>().chars().rev().collect()
}

fn finish_install(
    app: &tauri::AppHandle,
    instance_id: &str,
    game_dir: &Path,
    loader: &str,
    minecraft: &str,
    loader_version: &str,
    installer: &Path,
    log: &str,
) -> Result<LoaderInstallResult, String> {
    let version_id = find_installed_version(game_dir, loader, minecraft)
        .ok_or_else(|| format!("安装完成，但没有在 versions 中找到 {loader} 版本目录。日志：{log}"))?;
    update_instance_loader(app, instance_id, loader_version, &version_id)?;
    Ok(LoaderInstallResult {
        version_id,
        installer: installer.display().to_string(),
        log: tail_log(log, 8000),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_loader_version_takes_the_latest_stable() {
        // meta 的列表按新到旧排，且最新的不一定 stable：0.21.0 是候选版，0.20.1 才是稳定版。
        let values: Vec<Value> = serde_json::json!([
            {"loader": {"version": "0.21.0", "stable": false}},
            {"loader": {"version": "0.20.1", "stable": true}},
            {"loader": {"version": "0.19.3", "stable": true}},
        ])
        .as_array()
        .unwrap()
        .clone();
        assert_eq!(latest_loader_from_meta(&values).as_deref(), Some("0.20.1"));
        // 一个 stable 都没有时退回首项，而不是报「列表为空」。
        let none: Vec<Value> = serde_json::json!([{"loader": {"version": "1.2.3"}}])
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(latest_loader_from_meta(&none).as_deref(), Some("1.2.3"));
        assert_eq!(latest_loader_from_meta(&[]), None);
        // 版本字段缺失/空白不能被当成有效答案。
        let broken: Vec<Value> = serde_json::json!([{"loader": {"version": "  ", "stable": true}}])
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(latest_loader_from_meta(&broken), None);
    }

    #[test]
    fn legacy_fabric_has_its_own_meta_host() {
        assert_eq!(
            fabric_meta_loader_url("fabric", "26.4.1"),
            "https://meta.fabricmc.net/v2/versions/loader/26.4.1"
        );
        assert_eq!(
            fabric_meta_loader_url("legacyfabric", "1.8.9"),
            "https://meta.legacyfabric.net/v2/versions/loader/1.8.9"
        );
    }

    #[test]
    fn fabric_profile_must_match_the_instance_version() {
        let good: Value = serde_json::json!({
            "id": "fabric-loader-0.16.14-1.21.1",
            "inheritsFrom": "1.21.1",
            "releaseTime": "2024-01-01T00:00:00+00:00",
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [
                { "name": "net.fabricmc:fabric-loader:0.16.14", "url": "https://maven.fabricmc.net/" },
                { "name": "net.fabricmc:intermediary:1.21.1", "url": "https://maven.fabricmc.net/" }
            ],
        });
        assert_eq!(
            validate_fabric_profile(&good, "1.21.1").unwrap(),
            "fabric-loader-0.16.14-1.21.1"
        );
        // 基版本对不上就把错误挡在安装阶段，而不是启动时只剩一句「找不到版本 JSON」。
        let mut other = good.clone();
        other["inheritsFrom"] = serde_json::json!("1.20.1");
        assert!(validate_fabric_profile(&other, "1.21.1")
            .unwrap_err()
            .contains("1.20.1"));
        let mut empty = good.clone();
        empty["libraries"] = serde_json::json!([]);
        assert!(validate_fabric_profile(&empty, "1.21.1").is_err());
        let mut no_main = good.clone();
        no_main
            .as_object_mut()
            .expect("object")
            .remove("mainClass");
        assert!(validate_fabric_profile(&no_main, "1.21.1").is_err());
    }

    #[test]
    fn optifine_names_are_extracted_newest_first() {
        let html = r#"
            <a href='adloadx?f=OptiFine_1.20.1_HD_U_I6.jar&x=abc'>I6</a>
            <a href="adloadx?f=preview_OptiFine_1.20.1_HD_U_I7_pre.jar">pre</a>
            <a href="adloadx?f=OptiFine_1.19.4_HD_U_I4.jar&x=zz">old</a>
        "#;
        let names = optifine_names_from_page(html);
        assert_eq!(
            names,
            vec![
                "OptiFine_1.20.1_HD_U_I6".to_string(),
                "OptiFine_1.20.1_HD_U_I7_pre".to_string(),
                "OptiFine_1.19.4_HD_U_I4".to_string(),
            ]
        );
        let for_mc = optifine_versions_for_page(html, "1.20.1");
        assert_eq!(
            for_mc,
            vec![
                "OptiFine_1.20.1_HD_U_I7_pre".to_string(),
                "OptiFine_1.20.1_HD_U_I6".to_string(),
            ]
        );
        assert!(optifine_versions_for_page(html, "1.21.9").is_empty());
    }

    #[test]
    fn optifine_names_are_normalized() {
        assert_eq!(
            normalize_optifine_name("OptiFine_1.20.1_HD_U_I6.jar"),
            "OptiFine_1.20.1_HD_U_I6"
        );
        assert_eq!(
            normalize_optifine_name("preview_OptiFine_1.20.1_HD_U_I7_pre.jar"),
            "OptiFine_1.20.1_HD_U_I7_pre"
        );
    }

    #[test]
    fn snapshot_names_are_parsed_from_metadata() {
        let xml = r#"<metadata><versioning><snapshot>
            <timestamp>20171128.144431</timestamp>
            <buildNumber>4</buildNumber>
        </snapshot></versioning></metadata>"#;
        assert_eq!(
            snapshot_file_name(xml).as_deref(),
            Some("20171128.144431-4")
        );
        assert_eq!(snapshot_file_name("<broken>"), None);
    }

    #[test]
    fn maven_paths_and_repo_bases_are_resolved() {
        assert_eq!(
            maven_relative_path("com.mumfrey:liteloader:1.12.2-SNAPSHOT"),
            "com/mumfrey/liteloader/1.12.2-SNAPSHOT/liteloader-1.12.2-SNAPSHOT.jar"
        );
        assert_eq!(
            library_repo_base("org.spongepowered:mixin:0.7.4-SNAPSHOT", None),
            SPONGE_REPO
        );
        assert_eq!(
            library_repo_base("org.ow2.asm:asm-all:5.2", None),
            MAVEN_CENTRAL
        );
        assert_eq!(
            library_repo_base("net.minecraft:launchwrapper:1.12", None),
            "https://libraries.minecraft.net"
        );
        assert_eq!(
            library_repo_base("net.minecraft:launchwrapper:1.12", Some("http://ignored/")),
            "http://ignored"
        );
    }

    #[test]
    fn failed_libraries_are_parsed_from_installer_log() {
        let log = r#"Downloading library from https://maven.creeperhost.net/trove/trove/1.0.2/trove-1.0.2.jar
Download failed: Checksum invalid, deleting file: Expected: 112b40 Actual: null
These libraries failed to download. Try again.
org.spongepowered:mixin:0.8.5
There was an error during installation"#;
        assert_eq!(
            failed_libraries_from_log(log),
            vec!["org.spongepowered:mixin:0.8.5".to_string()]
        );
        let multi = "These libraries failed to download. Try again.
org.ow2.asm:asm:7.1
net.minecraftforge:mergetool:1.1.9:fat
";
        assert_eq!(
            failed_libraries_from_log(multi),
            vec![
                "org.ow2.asm:asm:7.1".to_string(),
                "net.minecraftforge:mergetool:1.1.9:fat".to_string(),
            ]
        );
        assert!(failed_libraries_from_log("all good").is_empty());
        assert!(failed_libraries_from_log("These libraries failed to download. Try again.
not a lib").is_empty());
    }

    #[test]
    fn maven_paths_support_classifiers() {
        assert_eq!(
            maven_relative_full("org.spongepowered:mixin:0.8.5").as_deref(),
            Some("org/spongepowered/mixin/0.8.5/mixin-0.8.5.jar")
        );
        assert_eq!(
            maven_relative_full("net.minecraftforge:mergetool:1.1.9:fat").as_deref(),
            Some("net/minecraftforge/mergetool/1.1.9/mergetool-1.1.9-fat.jar")
        );
        assert_eq!(maven_relative_full("bad"), None);
    }

    #[test]
    fn jar_content_check_rejects_non_archive() {
        assert!(verify_jar_contains(b"not a jar", "x").is_err());
        // A valid empty zip (EOCD only) parses but has no entries.
        let empty_zip = b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(!verify_jar_contains(empty_zip, "x").unwrap_or(true));
    }
/// 从真机那轮要用的 f2641-ip.json 里抄下来的 install_profile.json（安装器原样，只把与服务端有关的
/// 参数尾巴剪短）。这条夹具锁的是官方写法，改动前先看它。
const FORGE_2641_PROFILE: &str = r#"
{"version":"26.4.1-forge-68.0.4","minecraft":"26.4.1","json":"/version.json",
 "processors":[{"sides":["server"],"jar":"net.minecraftforge:installertools:1.4.6","classpath":["net.sf.jopt-simple:jopt-simple:6.0-alpha-3","com.google.code.gson:gson:2.10.1","de.siegmar:fastcsv:2.2.2","net.minecraftforge:srgutils:0.6.2","org.ow2.asm:asm-commons:9.10.1","org.ow2.asm:asm-tree:9.10.1","org.ow2.asm:asm:9.10.1"],"args":["--task","EXTRACT_FILES"]},
  {"sides":["server"],"jar":"net.minecraftforge:installertools:1.4.6","classpath":["net.sf.jopt-simple:jopt-simple:6.0-alpha-3","com.google.code.gson:gson:2.10.1","de.siegmar:fastcsv:2.2.2","net.minecraftforge:srgutils:0.6.2","org.ow2.asm:asm-commons:9.10.1","org.ow2.asm:asm-tree:9.10.1","org.ow2.asm:asm:9.10.1"],"args":["--task","BUNDLER_EXTRACT"]},
  {"sides":["server"],"jar":"net.minecraftforge:installertools:1.4.6","classpath":["net.sf.jopt-simple:jopt-simple:6.0-alpha-3","com.google.code.gson:gson:2.10.1","de.siegmar:fastcsv:2.2.2","net.minecraftforge:srgutils:0.6.2","org.ow2.asm:asm-commons:9.10.1","org.ow2.asm:asm-tree:9.10.1","org.ow2.asm:asm:9.10.1"],"args":["--task","BUNDLER_EXTRACT"],"outputs":{"{MC_UNPACKED}":"{MC_UNPACKED_SHA}"}},
  {"sides":["server"],"jar":"net.minecraftforge:binarypatcher:1.3.4","classpath":["net.minecraftforge:hash-utils:0.2.3","net.minecraftforge:srgutils:0.6.6","net.sf.jopt-simple:jopt-simple:6.0-alpha-3","com.github.jponge:lzma-java:1.3","com.nothome:javaxdelta:2.0.1","trove:trove:1.0.2"],"args":["--clean","{MC_UNPACKED}"],"outputs":{"{PATCHED}":"{PATCHED_SHA}"}},
  {"sides":["client"],"jar":"net.minecraftforge:binarypatcher:1.3.4","classpath":["net.minecraftforge:hash-utils:0.2.3","net.minecraftforge:srgutils:0.6.6","net.sf.jopt-simple:jopt-simple:6.0-alpha-3","com.github.jponge:lzma-java:1.3","com.nothome:javaxdelta:2.0.1","trove:trove:1.0.2"],"args":["--clean","{MINECRAFT_JAR}","--output","{PATCHED}","--apply","{BINPATCH}","--data","--unpatched","--store","--marker",".forge_patched_minecraft"],"outputs":{"{PATCHED}":"{PATCHED_SHA}"}}],"data":{"MC_UNPACKED":{"client":"[net.minecraft:client:26.4.1]","server":"[net.minecraft:server:26.4.1:unpacked]"},"MC_UNPACKED_SHA":{"client":"'c51ee711a01fe08367403248f57ab6be85b372ac'","server":"'02a06e10db9a4f714e4e1ea2d77b68fa41cbc615'"},"BINPATCH":{"client":"/data/client.lzma","server":"/data/server.lzma"},"PATCHED":{"client":"[net.minecraftforge:forge:26.4.1-68.0.4:client]","server":"[net.minecraftforge:forge:26.4.1-68.0.4:server]"},"PATCHED_SHA":{"client":"'f665d229b83c07c8dea0ea784d7de6c609c7ce2d'","server":"'e2f2eca3182d214edb05bff58de08c625a34481d'"}}}
"#;

/// 从真机那轮要用的 nf211-ip.json 里抄下来的 install_profile.json（安装器原样，只把与服务端有关的
/// 参数尾巴剪短）。这条夹具锁的是官方写法，改动前先看它。
const NEOFORGE_211_PROFILE: &str = r#"
{"version":"neoforge-21.1.77","minecraft":"1.21.1","json":"/version.json",
 "processors":[{"sides":["server"],"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","EXTRACT_FILES"]},
  {"sides":["server"],"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","BUNDLER_EXTRACT"]},
  {"sides":["server"],"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","BUNDLER_EXTRACT"]},
  {"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","MCP_DATA"]},
  {"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","DOWNLOAD_MOJMAPS"]},
  {"jar":"net.neoforged.installertools:installertools:2.1.2","classpath":["net.neoforged.installertools:installertools:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.md-5:SpecialSource:1.11.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.google.code.gson:gson:2.8.9@jar","de.siegmar:fastcsv:2.0.0@jar","org.ow2.asm:asm-commons:9.3@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","com.google.guava:guava:20.0@jar","com.opencsv:opencsv:4.4@jar","org.ow2.asm:asm-analysis:9.3@jar","org.ow2.asm:asm-tree:9.3@jar","org.ow2.asm:asm:9.3@jar","org.apache.commons:commons-text:1.3@jar","org.apache.commons:commons-lang3:3.8.1@jar","commons-beanutils:commons-beanutils:1.9.3@jar","org.apache.commons:commons-collections4:4.2@jar","commons-logging:commons-logging:1.2@jar","commons-collections:commons-collections:3.2.2@jar"],"args":["--task","MERGE_MAPPING"]},
  {"sides":["client"],"jar":"net.neoforged.installertools:jarsplitter:2.1.2","classpath":["net.neoforged.installertools:jarsplitter:2.1.2@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","net.neoforged:srgutils:1.0.0@jar","net.neoforged.installertools:cli-utils:2.1.2@jar"],"args":["--input","{MINECRAFT_JAR}","--slim","{MC_SLIM}","--extra","{MC_EXTRA}","--srg","{MERGED_MAPPINGS}"]},
  {"sides":["server"],"jar":"net.neoforged.installertools:jarsplitter:2.1.2","classpath":["net.neoforged.installertools:jarsplitter:2.1.2@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","net.neoforged:srgutils:1.0.0@jar","net.neoforged.installertools:cli-utils:2.1.2@jar"],"args":["--input","{MC_UNPACKED}"]},
  {"jar":"net.neoforged:AutoRenamingTool:2.0.3:all","classpath":["net.neoforged:AutoRenamingTool:2.0.3:all@jar","net.sf.jopt-simple:jopt-simple:6.0-alpha-3@jar","org.ow2.asm:asm-commons:9.5@jar","org.ow2.asm:asm-tree:9.5@jar","org.ow2.asm:asm:9.5@jar","net.neoforged.javadoctor:gson-io:2.0.17@jar","net.neoforged:srgutils:1.0.0@jar","net.neoforged.installertools:cli-utils:2.1.4@jar","net.neoforged.javadoctor:spec:2.0.17@jar","com.google.code.gson:gson:2.10.1@jar"],"args":["--input","{MC_SLIM}"]},
  {"jar":"net.neoforged.installertools:binarypatcher:2.1.2","classpath":["net.neoforged.installertools:binarypatcher:2.1.2@jar","net.neoforged:srgutils:1.0.0@jar","net.sf.jopt-simple:jopt-simple:5.0.4@jar","com.github.jponge:lzma-java:1.3@jar","com.nothome:javaxdelta:2.0.1@jar","net.neoforged.installertools:cli-utils:2.1.2@jar","trove:trove:1.0.2@jar"],"args":["--clean","{MC_SRG}"]}],"data":{"MC_SLIM":{"client":"[net.minecraft:client:1.21.1-20240808.144430:slim]","server":"[net.minecraft:server:1.21.1-20240808.144430:slim]"},"MC_UNPACKED":{"client":"[net.minecraft:client:1.21.1-20240808.144430:unpacked]","server":"[net.minecraft:server:1.21.1-20240808.144430:unpacked]"},"MERGED_MAPPINGS":{"client":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings-merged@txt]","server":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings-merged@txt]"},"BINPATCH":{"client":"/data/client.lzma","server":"/data/server.lzma"},"MCP_VERSION":{"client":"'1.21.1-20240808.144430'","server":"'1.21.1-20240808.144430'"},"MAPPINGS":{"client":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings@txt]","server":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings@txt]"},"MC_EXTRA":{"client":"[net.minecraft:client:1.21.1-20240808.144430:extra]","server":"[net.minecraft:server:1.21.1-20240808.144430:extra]"},"MOJMAPS":{"client":"[net.minecraft:client:1.21.1-20240808.144430:mappings@txt]","server":"[net.minecraft:server:1.21.1-20240808.144430:mappings@txt]"},"PATCHED":{"client":"[net.neoforged:neoforge:21.1.77:client]","server":"[net.neoforged:neoforge:21.1.77:server]"},"MC_SRG":{"client":"[net.minecraft:client:1.21.1-20240808.144430:srg]","server":"[net.minecraft:server:1.21.1-20240808.144430:srg]"}}}
"#;


    #[test]
    fn installer_coord_paths_match_the_maven_layout() {
        assert_eq!(
            installer_coord_path("net.minecraftforge:binarypatcher:1.3.4").as_deref(),
            Some("net/minecraftforge/binarypatcher/1.3.4/binarypatcher-1.3.4.jar")
        );
        // 没有点的老 groupId、带 classifier 的 @zip、@txt，少认一种就是去要一个 404。
        assert_eq!(
            installer_coord_path("trove:trove:1.0.2").as_deref(),
            Some("trove/trove/1.0.2/trove-1.0.2.jar")
        );
        assert_eq!(
            installer_coord_path("net.neoforged:neoform:1.21.1-20240808.144430@zip").as_deref(),
            Some("net/neoforged/neoform/1.21.1-20240808.144430/neoform-1.21.1-20240808.144430.zip")
        );
        assert_eq!(
            installer_coord_path("de.oceanlabs.mcp:mcp_config:1.18.2-20220404.173914:mappings@txt")
                .as_deref(),
            Some("de/oceanlabs/mcp/mcp_config/1.18.2-20220404.173914/mcp_config-1.18.2-20220404.173914-mappings.txt")
        );
        assert_eq!(installer_coord_path("net.minecraftforge:forge:26.4.1-68.0.4:client").as_deref(),
            Some("net/minecraftforge/forge/26.4.1-68.0.4/forge-26.4.1-68.0.4-client.jar"));
        assert_eq!(installer_coord_path("只写了个名字"), None);
    }

    #[test]
    fn client_side_processors_drop_the_server_steps() {
        // MC 26.4.1 的 Forge 68.0.4 五步里只有 binarypatcher 标着 client——这一步能在手机上跑完，
        // 客户端安装就成立；四步 installertools 全是 server 侧的产物（run.sh、libraries 里的 unix_args）。
        let profile: Value = serde_json::from_str(FORGE_2641_PROFILE).unwrap();
        let client = processors_for_side(&profile, "client");
        assert_eq!(client.len(), 1, "客户端侧应当只剩一步");
        assert_eq!(client[0]["jar"].as_str(), Some("net.minecraftforge:binarypatcher:1.3.4"));
        assert_eq!(
            client[0]["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>(),
            [
                "--clean",
                "{MINECRAFT_JAR}",
                "--output",
                "{PATCHED}",
                "--apply",
                "{BINPATCH}",
                "--data",
                "--unpatched",
                "--store",
                "--marker",
                ".forge_patched_minecraft"
            ]
        );
        assert_eq!(client[0]["outputs"]["{PATCHED}"].as_str(), Some("{PATCHED_SHA}"));

        // NeoForge 反过来：六步与 sides 无关（缺一步就得不到重命名后的 jar），三步纯服务端的要滤掉。
        let neo: Value = serde_json::from_str(NEOFORGE_211_PROFILE).unwrap();
        let neo = processors_for_side(&neo, "client");
        assert_eq!(neo.len(), 6);
        assert_eq!(neo[5]["jar"].as_str(), Some("net.neoforged.installertools:binarypatcher:2.1.2"));
    }

    #[test]
    fn patched_output_has_an_official_sha_to_check_against() {
        // 安装器自带的 sha1 是唯一能证明「这颗 85 MB 的 jar 真是补丁打完了」的口径；
        // 对不上就把安装判失败，别让启动去猜一个半截 jar。
        let profile: Value = serde_json::from_str(FORGE_2641_PROFILE).unwrap();
        let data = profile.get("data").unwrap();
        assert_eq!(
            installer_data_value(&data["PATCHED"], "client").as_deref(),
            Some("[net.minecraftforge:forge:26.4.1-68.0.4:client]")
        );
        assert_eq!(
            installer_data_value(&data["PATCHED_SHA"], "client").as_deref(),
            Some("'f665d229b83c07c8dea0ea784d7de6c609c7ce2d'")
        );
        // 补丁文件只在安装器 jar 里，写法是绝对条目名而不是坐标。
        assert_eq!(installer_data_value(&data["BINPATCH"], "client").as_deref(), Some("/data/client.lzma"));
        assert_eq!(installer_data_value(&data["MC_UNPACKED"], "server").as_deref(),
            Some("[net.minecraft:server:26.4.1:unpacked]"));
        assert_eq!(installer_data_value(&serde_json::json!("裸字符串"), "client").as_deref(), Some("裸字符串"));
        assert_eq!(installer_data_value(&serde_json::json!({"common": "两侧都用"}), "client").as_deref(), Some("两侧都用"));
        assert_eq!(installer_data_value(&serde_json::json!(true), "client"), None);
    }

    #[test]
    fn placeholder_substitution_fails_loudly_on_unknown_tokens() {
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        map.insert("PATCHED".to_string(), "/lib/forge-client.jar".to_string());
        map.insert("PATCHED_SHA".to_string(), "f665d229".to_string());
        let out = substitute_tokens(
            &["--output".to_string(), "{PATCHED}".to_string(), "{PATCHED_SHA}".to_string()],
            &map,
        )
        .unwrap();
        assert_eq!(out, ["--output", "/lib/forge-client.jar", "f665d229"]);
        // 认不出的全大写占位符必须当场报错：留到 Java 里只剩一句 FileNotFoundException。
        let err = substitute_tokens(&["{MC_SLIM}".to_string()], &map).unwrap_err();
        assert!(err.contains("{MC_SLIM}"), "报错要说出是哪个占位符：{err}");
        // 工具自己要用的写法（小写、带点）不该被当成漏替换。
        assert_eq!(
            substitute_tokens(&["run-{side}.sh".to_string(), "--store".to_string()], &map).unwrap(),
            ["run-{side}.sh", "--store"]
        );
    }

    #[test]
    fn java_tier_comes_from_the_version_json_when_present() {
        // MC 26.4.1 的原版 JSON 写的是 java-runtime-epsilon / majorVersion 25，
        // 而 Forge 生成的那份干脆没有这个字段——照抄原版才不会装在另一档 Java 上。
        assert_eq!(
            json_java_major(&serde_json::json!({"javaVersion": {"majorVersion": 25, "component": "java-runtime-epsilon"}})),
            Some(25)
        );
        assert_eq!(json_java_major(&serde_json::json!({})), None);
        assert_eq!(json_java_major(&serde_json::json!({"javaVersion": "25"})), None);
    }

    #[test]
    fn manifest_main_class_unwraps_folded_lines() {
        // 清单里超过 72 字节的值会折行，续行以一个空格开头；不拼回去主类名就是残的。
        assert_eq!(
            main_class_from_manifest(
                "Manifest-Version: 1.0\r\nMain-Class: net.minecraftforge.binarypatcher.Cons\r\n oleTool\r\n\r\n"
            )
            .as_deref(),
            Some("net.minecraftforge.binarypatcher.ConsoleTool")
        );
        assert_eq!(main_class_from_manifest("Main-Class: x\r\n\r\n").as_deref(), Some("x"));
        assert_eq!(main_class_from_manifest("Main-Class:\r\n"), None);
        assert_eq!(main_class_from_manifest("Manifest-Version: 1.0\n"), None);
    }
}
