//! Verified single-executable GitHub updates.
mod install;
use crate::{Result, message};
#[cfg(windows)]
pub use install::copy_program_access;
pub use install::{apply_plan, finish_update, launch_installer};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    io::{BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub const REPOSITORY: &str = "ZhangStudyLife/PayMerge-PDF";
pub const REPOSITORY_URL: &str = "https://github.com/ZhangStudyLife/PayMerge-PDF";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
pub const MAIN_EXE: &str = "PayMerge-PDF.exe";
pub const STAGE_PREFIX: &str = ".paymerge-update-";
const MAX_DOWNLOAD_SIZE: u64 = 256 * 1024 * 1024;
const MAX_RELEASE_SIZE: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub download_url: String,
    pub asset_id: Option<u64>,
    pub sha256: String,
    pub size: u64,
}
#[derive(Deserialize)]
struct GithubAsset {
    id: Option<u64>,
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}
#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<GithubAsset>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PackageFile {
    pub path: String,
    pub sha256: String,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct InstallPlan {
    pub version: String,
    pub app_dir: PathBuf,
    pub executable_name: String,
    pub parent_pid: u32,
    pub restart: bool,
    pub files: Vec<PackageFile>,
}
#[derive(Debug)]
pub struct StagedUpdate {
    pub directory: tempfile::TempDir,
    pub version: String,
    pub app_dir: PathBuf,
    pub executable_name: String,
    pub files: Vec<PackageFile>,
}
impl StagedUpdate {
    pub fn write_plan(&self, parent_pid: u32, restart: bool) -> Result<PathBuf> {
        let path = self.directory.path().join("plan.json");
        let plan = InstallPlan {
            version: self.version.clone(),
            app_dir: self.app_dir.clone(),
            executable_name: self.executable_name.clone(),
            parent_pid,
            restart,
            files: self.files.clone(),
        };
        fs::File::create_new(&path)?.write_all(&serde_json::to_vec_pretty(&plan)?)?;
        Ok(path)
    }
}
pub fn asset_name(_version: &str) -> String {
    MAIN_EXE.into()
}
fn client(timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(45)))
        .user_agent(format!("PayMerge-PDF/{CURRENT_VERSION}"))
        .build()
        .into()
}
pub fn release_from_json(json: &[u8], current: &str) -> Result<Option<ReleaseInfo>> {
    let release: GithubRelease = serde_json::from_slice(json)?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&release.tag_name),
    )
    .map_err(|error| message(error.to_string()))?;
    let current = Version::parse(current).map_err(|error| message(error.to_string()))?;
    if !version.pre.is_empty() || version <= current {
        return Ok(None);
    }
    let name = asset_name(&version.to_string());
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| message("新版尚未提供单文件 EXE"))?;
    let expected = format!(
        "{REPOSITORY_URL}/releases/download/{}/{name}",
        release.tag_name
    );
    if asset.browser_download_url != expected {
        return Err(message("更新地址与本仓库不一致"));
    }
    let sha256 = asset
        .digest
        .and_then(|digest| digest.strip_prefix("sha256:").map(str::to_owned))
        .filter(|hash| valid_hash(hash))
        .ok_or_else(|| message("更新摘要暂不可用，请稍后重试"))?;
    validate_size(asset.size)?;
    Ok(Some(ReleaseInfo {
        version: version.to_string(),
        notes: release.body.unwrap_or_default(),
        download_url: asset.browser_download_url,
        asset_id: asset.id,
        sha256: sha256.to_lowercase(),
        size: asset.size,
    }))
}
pub fn check_latest(current: &str) -> Result<Option<ReleaseInfo>> {
    let agent = client(Duration::from_secs(25));
    let manifest = format!("{REPOSITORY_URL}/releases/latest/download/update.json");
    let primary = agent
        .get(&manifest)
        .call()
        .map_err(|error| message(error.to_string()))
        .and_then(|response| read_release(response, current));
    let first_error = match primary {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    let api = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    match agent
        .get(&api)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2026-03-10")
        .call()
    {
        Ok(response) => read_release(response, current),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(error) => Err(message(format!(
            "无法检查更新。发布清单：{first_error}；GitHub API：{error}"
        ))),
    }
}

fn read_release(
    mut response: ureq::http::Response<ureq::Body>,
    current: &str,
) -> Result<Option<ReleaseInfo>> {
    if response
        .body()
        .content_length()
        .is_some_and(|size| size > MAX_RELEASE_SIZE)
    {
        return Err(message("更新响应过大"));
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_RELEASE_SIZE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RELEASE_SIZE {
        return Err(message("更新响应过大"));
    }
    release_from_json(&bytes, current)
}

fn validate_size(size: u64) -> Result<()> {
    if !(2..=MAX_DOWNLOAD_SIZE).contains(&size) {
        return Err(message("更新文件大小无效"));
    }
    Ok(())
}

fn new_stage(version: &str, executable: &Path) -> Result<StagedUpdate> {
    Version::parse(version).map_err(|error| message(error.to_string()))?;
    let executable = executable.canonicalize()?;
    let app_dir = executable
        .parent()
        .ok_or_else(|| message("程序目录无效"))?
        .to_owned();
    let executable_name = executable
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| message("程序文件名无效"))?
        .to_owned();
    safe_executable_name(&executable_name)?;
    let directory = tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .tempdir_in(&app_dir)?;
    fs::create_dir(directory.path().join("payload"))?;
    Ok(StagedUpdate {
        directory,
        version: version.into(),
        app_dir,
        executable_name,
        files: Vec::new(),
    })
}
fn finish_stage(mut staged: StagedUpdate, sha256: String) -> Result<StagedUpdate> {
    let path = staged.directory.path().join("payload").join(MAIN_EXE);
    let mut signature = [0_u8; 2];
    fs::File::open(&path)?.read_exact(&mut signature)?;
    if signature != *b"MZ" {
        return Err(message("下载内容不是 Windows 程序"));
    }
    staged.files.push(PackageFile {
        path: MAIN_EXE.into(),
        sha256,
    });
    verify_files(&staged.directory.path().join("payload"), &staged.files)?;
    Ok(staged)
}
pub fn download_update(
    release: &ReleaseInfo,
    executable: &Path,
    progress: impl FnMut(u64, u64),
) -> Result<StagedUpdate> {
    validate_size(release.size)?;
    let agent = client(Duration::from_secs(15 * 60));
    let response = match agent.get(&release.download_url).call() {
        Ok(response) => response,
        Err(first_error) => {
            let id = release
                .asset_id
                .ok_or_else(|| message(format!("下载失败：{first_error}")))?;
            let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/assets/{id}");
            agent
                .get(&url)
                .header("Accept", "application/octet-stream")
                .call()
                .map_err(|error| {
                    message(format!(
                        "下载失败。发布附件：{first_error}；GitHub API：{error}"
                    ))
                })?
        }
    };
    stage_download(response.into_body(), release, executable, progress)
}

fn stage_download(
    mut body: ureq::Body,
    release: &ReleaseInfo,
    executable: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<StagedUpdate> {
    if body
        .content_length()
        .is_some_and(|size| size != release.size)
    {
        return Err(message("下载长度与发布记录不一致"));
    }
    let staged = new_stage(&release.version, executable)?;
    let path = staged.directory.path().join("payload").join(MAIN_EXE);
    let mut output = BufWriter::with_capacity(64 * 1024, fs::File::create_new(path)?);
    let mut reader = body.as_reader().take(release.size + 1);
    let mut hash = Sha256::new();
    let mut bytes = 0_u64;
    // The desktop queues one repaint per callback. Bound it even on very short reads.
    let interval = release.size.div_ceil(200);
    let mut reported = 0;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > release.size {
            return Err(message("下载长度与发布记录不一致"));
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        if bytes < release.size && bytes - reported >= interval {
            progress(bytes, release.size);
            reported = bytes;
        }
    }
    if bytes != release.size {
        return Err(message("下载长度与发布记录不一致"));
    }
    let digest = digest_hex(&hash.finalize());
    if digest != release.sha256 {
        return Err(message("SHA256 校验失败，当前版本未更改"));
    }
    output.flush()?;
    drop(output);
    let staged = finish_stage(staged, digest)?;
    progress(bytes, release.size);
    Ok(staged)
}
pub fn stage_local_executable(
    source: &Path,
    version: &str,
    installed: &Path,
) -> Result<StagedUpdate> {
    let staged = new_stage(version, installed)?;
    validate_size(fs::metadata(source)?.len())?;
    fs::copy(
        source,
        staged.directory.path().join("payload").join(MAIN_EXE),
    )?;
    finish_stage(staged, hash_file(source)?)
}
fn safe_executable_name(path: &str) -> Result<()> {
    if path.is_empty()
        || path.contains(['\\', '/', ':', '\0'])
        || path.ends_with(['.', ' '])
        || !path.to_ascii_lowercase().ends_with(".exe")
        || !matches!(
            Path::new(path).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        )
    {
        return Err(message("升级目标文件名无效"));
    }
    Ok(())
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}
pub(crate) fn digest_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").expect("writing to a string cannot fail");
    }
    hex
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut source = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(digest_hex(&hash.finalize()))
}
fn package_file(files: &[PackageFile]) -> Result<&PackageFile> {
    match files {
        [file] if file.path == MAIN_EXE && valid_hash(&file.sha256) => Ok(file),
        _ => Err(message("升级内容只能包含主程序")),
    }
}

fn verify_files(root: &Path, files: &[PackageFile]) -> Result<()> {
    let file = package_file(files)?;
    if executable_hash(&root.join(MAIN_EXE))? != file.sha256 {
        return Err(message("升级程序校验失败"));
    }
    Ok(())
}

fn executable_hash(path: &Path) -> Result<String> {
    let metadata = plain_metadata(path)?;
    if !metadata.is_file() {
        return Err(message("升级程序路径无效"));
    }
    validate_size(metadata.len())?;
    hash_file(path)
}

fn plain_metadata(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if metadata.file_type().is_symlink() || reparse {
        return Err(message("升级路径不允许符号链接或目录联接"));
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_hex_preserves_leading_zeroes() {
        assert_eq!(digest_hex(&[0x00, 0x0a, 0x1f, 0xff]), "000a1fff");
    }

    #[test]
    fn sha256_matches_known_vector() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(digest_hex(&Sha256::digest(b"abc")), expected);

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sample.bin");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(hash_file(&path).unwrap(), expected);
    }

    fn release(version: &str) -> serde_json::Value {
        serde_json::json!({"tag_name":format!("v{version}"),"body":"更新","assets":[{"name":MAIN_EXE,"browser_download_url":format!("{REPOSITORY_URL}/releases/download/v{version}/{MAIN_EXE}"),"size":4096,"digest":format!("sha256:{}","a".repeat(64))}]})
    }
    #[test]
    fn release_checks_version_and_requires_owned_single_executable_and_digest() {
        assert!(
            release_from_json(&serde_json::to_vec(&release("7.10.0")).unwrap(), "7.9.0")
                .unwrap()
                .is_some()
        );
        assert!(
            release_from_json(&serde_json::to_vec(&release("7.2.0")).unwrap(), "7.2.0")
                .unwrap()
                .is_none()
        );
        assert!(
            release_from_json(
                &serde_json::to_vec(&release("7.3.0-beta.1")).unwrap(),
                "7.2.0"
            )
            .unwrap()
            .is_none()
        );
        let mut data = release("7.3.0");
        data["draft"] = true.into();
        assert!(
            release_from_json(&serde_json::to_vec(&data).unwrap(), "7.2.0")
                .unwrap()
                .is_none()
        );
        let mut data = release("7.3.0");
        data["assets"][0]["digest"] = serde_json::Value::Null;
        assert!(release_from_json(&serde_json::to_vec(&data).unwrap(), "7.2.0").is_err());
        data["assets"][0]["digest"] = format!("sha256:{}", "a".repeat(64)).into();
        data["assets"][0]["browser_download_url"] = "https://example.org/app.exe".into();
        assert!(release_from_json(&serde_json::to_vec(&data).unwrap(), "7.2.0").is_err());
        let mut data = release("7.3.0");
        for size in [0, MAX_DOWNLOAD_SIZE + 1] {
            data["assets"][0]["size"] = size.into();
            assert!(release_from_json(&serde_json::to_vec(&data).unwrap(), "7.2.0").is_err());
        }
    }

    #[test]
    fn partial_oversized_and_corrupt_downloads_leave_no_files_or_completion_event() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("合票.exe");
        fs::write(&installed, b"old").unwrap();
        let info = release_from_json(&serde_json::to_vec(&release("7.3.0")).unwrap(), "7.2.0")
            .unwrap()
            .unwrap();
        for body in [
            ureq::Body::builder().data(b"wrong length"),
            ureq::Body::builder().reader(&b"short stream"[..]),
            ureq::Body::builder().reader(std::io::repeat(0)),
            ureq::Body::builder().data(vec![0; info.size as usize]),
        ] {
            let result = stage_download(body, &info, &installed, |done, total| {
                assert!(done < total);
            });
            assert!(result.is_err());
            assert_eq!(fs::read(&installed).unwrap(), b"old");
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn fragmented_download_reports_bounded_progress_and_completes_after_verification() {
        struct Fragments(std::io::Cursor<Vec<u8>>);
        impl Read for Fragments {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(&mut buf[..1])
            }
        }

        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("合票.exe");
        fs::write(&installed, b"old").unwrap();
        let mut info = release_from_json(&serde_json::to_vec(&release("7.3.0")).unwrap(), "7.2.0")
            .unwrap()
            .unwrap();
        let mut payload = vec![0; info.size as usize];
        payload[..2].copy_from_slice(b"MZ");
        info.sha256 = digest_hex(&Sha256::digest(&payload));
        let body = ureq::Body::builder().reader(Fragments(std::io::Cursor::new(payload)));
        let mut events = Vec::new();
        let staged = stage_download(body, &info, &installed, |done, total| {
            assert_eq!(total, info.size);
            events.push(done);
        })
        .unwrap();
        assert!(events.len() <= 200 && events.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(events.last(), Some(&info.size));
        assert_eq!(staged.files[0].sha256, info.sha256);
    }

    #[test]
    fn single_executable_staging_validates_pe_and_preserves_renamed_destination() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("合票 工具.exe");
        fs::write(&installed, b"old executable").unwrap();
        let new = root.path().join("download.exe");
        fs::write(&new, b"MZ new executable").unwrap();
        let staged = stage_local_executable(&new, "7.3.0", &installed).unwrap();
        assert_eq!(staged.executable_name, "合票 工具.exe");
        assert_eq!(staged.files.len(), 1);
        drop(staged);
        fs::write(&new, b"not an executable").unwrap();
        assert!(stage_local_executable(&new, "7.3.0", &installed).is_err());
        for name in [
            "../config.exe",
            "C:bad.exe",
            "x\\bad.exe",
            "output.pdf",
            "..",
        ] {
            assert!(safe_executable_name(name).is_err());
        }
        assert_eq!(fs::read(&installed).unwrap(), b"old executable");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
