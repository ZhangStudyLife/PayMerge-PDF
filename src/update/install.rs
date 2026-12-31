use super::*;
use std::{
    process::{Child, Command},
    thread,
    time::Instant,
};

#[derive(Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub success: bool,
    pub can_cleanup: bool,
    pub message: String,
}

struct InstallFailure {
    message: String,
    restored: bool,
}

fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    const MAX_RECORD_BYTES: u64 = 512 * 1024;
    let metadata = plain_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return Err(message("升级记录无效或过大"));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(message("升级记录过大"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn read_plan(path: &Path) -> Result<(PathBuf, InstallPlan)> {
    let stage = path.parent().ok_or_else(|| message("升级计划路径无效"))?;
    if !path.ends_with("plan.json") || !plain_metadata(stage)?.is_dir() {
        return Err(message("升级计划路径无效"));
    }
    let stage = stage.canonicalize()?;
    if !stage
        .file_name()
        .is_some_and(|s| s.to_string_lossy().starts_with(STAGE_PREFIX))
    {
        return Err(message("升级暂存目录无效"));
    }
    let mut plan: InstallPlan = read_record(&stage.join("plan.json"))?;
    if !plan.app_dir.is_absolute() {
        return Err(message("升级程序目录无效"));
    }
    plan.app_dir = plan.app_dir.canonicalize()?;
    if stage.parent() != Some(plan.app_dir.as_path()) {
        return Err(message("升级暂存目录必须位于程序目录内"));
    }
    let payload = stage.join("payload");
    if !plain_metadata(&payload)?.is_dir()
        || payload.canonicalize()?.parent() != Some(stage.as_path())
    {
        return Err(message("升级内容路径无效"));
    }
    safe_executable_name(&plan.executable_name)?;
    Version::parse(&plan.version).map_err(|error| message(error.to_string()))?;
    package_file(&plan.files)?;
    Ok((stage, plan))
}

fn install_transaction(
    stage: &Path,
    plan: &InstallPlan,
    verify: impl FnOnce(&Path) -> Result<()>,
) -> std::result::Result<(), InstallFailure> {
    let target = plan.app_dir.join(&plan.executable_name);
    let backup = stage.join("backup").join(MAIN_EXE);
    let payload = stage.join("payload");
    let prepare = || -> Result<String> {
        // The helper is an exact copy of the running EXE, made before the parent exited.
        let original = executable_hash(&stage.join("runner.exe"))?;
        if executable_hash(&target)? != original {
            return Err(message("原程序已改变，已停止升级"));
        }
        // Never claim ownership of a backup from an earlier attempt.
        fs::create_dir(stage.join("backup"))?;
        Ok(original)
    };
    let original = prepare().map_err(|error| InstallFailure {
        message: error.to_string(),
        restored: false,
    })?;

    let check_backup = || -> Result<()> {
        if executable_hash(&backup)? != original {
            return Err(message("升级备份校验失败"));
        }
        Ok(())
    };
    let replace = || -> Result<()> {
        // Keep the installed name present throughout replacement and rollback.
        fs::copy(&target, &backup)?;
        #[cfg(windows)]
        copy_program_access(&target, &backup)?;
        check_backup()?;
        verify_files(&payload, &plan.files)?;
        fs::rename(payload.join(MAIN_EXE), &target)?;
        Ok(())
    };
    replace().map_err(|error| InstallFailure {
        message: format!("替换程序失败：{error}"),
        restored: executable_hash(&target).is_ok_and(|hash| hash == original),
    })?;
    if let Err(error) = verify(&target) {
        let restore = check_backup().and_then(|()| Ok(fs::rename(&backup, &target)?));
        return match restore {
            Ok(()) => Err(InstallFailure {
                message: format!("升级失败，已恢复旧版本：{error}"),
                restored: true,
            }),
            Err(rollback_error) => Err(InstallFailure {
                message: format!(
                    "升级失败：{error}；恢复旧文件失败：{rollback_error}。请检查暂存目录 {}",
                    stage.display()
                ),
                restored: false,
            }),
        };
    }
    Ok(())
}

fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, no console for the updater or verification.
    }
    command
}

fn wait_child(child: &mut Child, timeout: Duration) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(message("新版本启动校验失败"))
            };
        }
        thread::sleep(Duration::from_millis(50));
    }
    child.kill()?;
    let _ = child.wait();
    Err(message("新版本启动校验超时"))
}

#[cfg(windows)]
fn wait_process(pid: u32) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError},
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    if pid == 0 {
        return Ok(());
    }
    // Only wait for the parent/helper. Never terminate a user's running instance.
    unsafe {
        let handle = OpenProcess(0x0010_0000, 0, pid); // SYNCHRONIZE
        if handle.is_null() {
            return if GetLastError() == 87 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error().into())
            };
        }
        let status = WaitForSingleObject(handle, 120_000);
        CloseHandle(handle);
        if status == 0 {
            Ok(())
        } else {
            Err(message("等待程序退出超时，尚未修改安装文件"))
        }
    }
}

#[cfg(not(windows))]
fn wait_process(pid: u32) -> Result<()> {
    if pid == 0 {
        Ok(())
    } else {
        Err(message("安装器运行在 Windows 上"))
    }
}

/// Preserve executable access when files are created on a Windows-mounted Samba share.
/// This copies only the existing program file's DACL, never its ownership or global share settings.
#[cfg(windows)]
pub fn copy_program_access(source: &Path, target: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetFileSecurityW, SetFileSecurityW,
    };
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut needed = 0_u32;
    unsafe {
        GetFileSecurityW(
            source.as_ptr(),
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
        if needed == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut descriptor = vec![0_u32; (needed as usize).div_ceil(4)];
        if GetFileSecurityW(
            source.as_ptr(),
            DACL_SECURITY_INFORMATION,
            descriptor.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ) == 0
            || SetFileSecurityW(
                target.as_ptr(),
                DACL_SECURITY_INFORMATION,
                descriptor.as_mut_ptr().cast(),
            ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

pub fn launch_installer(staged: StagedUpdate, parent_pid: u32, restart: bool) -> Result<Child> {
    let plan_path = staged.write_plan(parent_pid, restart)?;
    let source = staged.app_dir.join(&staged.executable_name);
    let runner = staged.directory.path().join("runner.exe");
    let mut helper = fs::File::create_new(&runner)?;
    std::io::copy(&mut fs::File::open(&source)?, &mut helper)?;
    drop(helper);
    #[cfg(windows)]
    {
        let payload = staged.directory.path().join("payload");
        let incoming = payload.join(MAIN_EXE);
        if !plain_metadata(&payload)?.is_dir() || !plain_metadata(&incoming)?.is_file() {
            return Err(message("升级内容路径无效"));
        }
        copy_program_access(&source, &runner)?;
        copy_program_access(&source, &incoming)?;
    }
    let log = fs::File::create_new(staged.directory.path().join("installer.log"))?;
    let child = hidden(Command::new(&runner).arg("--apply-update").arg(&plan_path))
        .stdout(std::process::Stdio::from(log.try_clone()?))
        .stderr(std::process::Stdio::from(log))
        .spawn()?;
    // Ownership passes to the installer; the restarted application cleans this directory.
    let _ = staged.directory.keep();
    Ok(child)
}

pub fn apply_plan(path: &Path) -> Result<Receipt> {
    let (stage, plan) = read_plan(path)?;
    if std::env::current_exe()?.canonicalize()? != stage.join("runner.exe") {
        return Err(message("升级助手与暂存目录不符"));
    }
    wait_process(plan.parent_pid)?;
    let mut result = fs::File::create_new(stage.join("result.json"))?;
    let outcome = install_transaction(&stage, &plan, |exe| {
        let mut child =
            hidden(Command::new(exe).arg("--verify-install").arg(&plan.version)).spawn()?;
        wait_child(&mut child, Duration::from_secs(20))
    });
    let receipt = match outcome {
        Ok(()) => Receipt {
            success: true,
            can_cleanup: true,
            message: format!("已升级至 v{}", plan.version),
        },
        Err(error) => Receipt {
            success: false,
            can_cleanup: error.restored,
            message: error.message,
        },
    };
    result.write_all(&serde_json::to_vec_pretty(&receipt)?)?;
    drop(result);
    if plan.restart && receipt.can_cleanup {
        Command::new(plan.app_dir.join(&plan.executable_name))
            .arg("--finish-update")
            .arg(&stage)
            .arg(std::process::id().to_string())
            .current_dir(&plan.app_dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
    }
    Ok(receipt)
}

pub fn finish_update(stage: &Path, helper_pid: u32, app_dir: &Path) -> Result<String> {
    let (stage, plan) = read_plan(&stage.join("plan.json"))?;
    if plan.app_dir != app_dir.canonicalize()? {
        return Err(message("升级清理目录与当前程序不符"));
    }
    wait_process(helper_pid)?;
    let receipt: Receipt = read_record(&stage.join("result.json"))?;
    if receipt.can_cleanup {
        let expected = if receipt.success {
            plan.files[0].sha256.clone()
        } else {
            executable_hash(&stage.join("runner.exe"))?
        };
        if executable_hash(&plan.app_dir.join(&plan.executable_name))? != expected {
            return Err(message(format!(
                "当前程序已改变，备份保留在 {}",
                stage.display()
            )));
        }
        fs::remove_dir_all(stage)?;
    }
    Ok(receipt.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, tempfile::TempDir, InstallPlan) {
        let app = tempfile::tempdir().unwrap();
        let stage = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempdir_in(app.path())
            .unwrap();
        fs::create_dir(stage.path().join("payload")).unwrap();
        fs::write(app.path().join("config.json"), b"personal settings").unwrap();
        fs::write(app.path().join("output.pdf"), b"user output").unwrap();
        let executable_name = "合票 工具.exe".to_owned();
        fs::write(app.path().join(&executable_name), b"old executable").unwrap();
        fs::write(stage.path().join("runner.exe"), b"old executable").unwrap();
        let incoming = stage.path().join("payload").join(MAIN_EXE);
        fs::write(&incoming, b"new executable").unwrap();
        let plan = InstallPlan {
            version: "7.3.0".into(),
            app_dir: app.path().canonicalize().unwrap(),
            executable_name,
            parent_pid: 0,
            restart: false,
            files: vec![PackageFile {
                path: MAIN_EXE.into(),
                sha256: hash_file(&incoming).unwrap(),
            }],
        };
        (app, stage, plan)
    }
    #[test]
    fn installation_replaces_only_the_running_executable() {
        let (app, stage, plan) = fixture();
        assert!(install_transaction(stage.path(), &plan, |_| Ok(())).is_ok());
        assert_eq!(
            fs::read(app.path().join(&plan.executable_name)).unwrap(),
            b"new executable"
        );
        assert_eq!(
            fs::read(app.path().join("config.json")).unwrap(),
            b"personal settings"
        );
        assert_eq!(
            fs::read(app.path().join("output.pdf")).unwrap(),
            b"user output"
        );
        assert!(!app.path().join(MAIN_EXE).exists());
    }
    #[test]
    fn failed_startup_restores_the_exact_previous_executable() {
        let (app, stage, plan) = fixture();
        let failure = install_transaction(stage.path(), &plan, |_| Err(message("invalid version")))
            .err()
            .unwrap();
        assert!(failure.restored);
        assert_eq!(
            fs::read(app.path().join(&plan.executable_name)).unwrap(),
            b"old executable"
        );
    }
    #[test]
    fn changed_payload_is_rejected_before_replacement() {
        let (app, stage, plan) = fixture();
        fs::write(stage.path().join("payload").join(MAIN_EXE), b"tampered").unwrap();
        assert!(install_transaction(stage.path(), &plan, |_| Ok(())).is_err());
        assert_eq!(
            fs::read(app.path().join(&plan.executable_name)).unwrap(),
            b"old executable"
        );
    }

    #[test]
    fn stale_update_cannot_replace_or_restart_a_changed_program() {
        let (app, stage, plan) = fixture();
        let target = app.path().join(&plan.executable_name);
        fs::write(&target, b"installed by another instance").unwrap();
        let failure = install_transaction(stage.path(), &plan, |_| Ok(()))
            .err()
            .unwrap();
        assert!(!failure.restored);
        assert_eq!(fs::read(target).unwrap(), b"installed by another instance");
    }

    #[test]
    fn retry_never_grants_cleanup_for_an_earlier_backup() {
        let (_app, stage, plan) = fixture();
        let backup = stage.path().join("backup");
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join(MAIN_EXE), b"earlier backup").unwrap();
        let failure = install_transaction(stage.path(), &plan, |_| Ok(()))
            .err()
            .unwrap();
        assert!(!failure.restored);
        assert_eq!(fs::read(backup.join(MAIN_EXE)).unwrap(), b"earlier backup");
    }

    #[test]
    fn failed_restore_does_not_delete_the_remaining_program() {
        for missing in [true, false] {
            let (app, stage, plan) = fixture();
            let failure = install_transaction(stage.path(), &plan, |_| {
                let backup = stage.path().join("backup").join(MAIN_EXE);
                if missing {
                    fs::remove_file(backup)?;
                } else {
                    fs::write(backup, b"corrupt backup")?;
                }
                Err(message("verification failed"))
            })
            .err()
            .unwrap();
            assert!(!failure.restored);
            assert_eq!(
                fs::read(app.path().join(&plan.executable_name)).unwrap(),
                b"new executable"
            );
        }
    }

    #[test]
    fn oversized_or_misplaced_plan_is_rejected() {
        let (_app, stage, plan) = fixture();
        let mut bytes = serde_json::to_vec(&plan).unwrap();
        let wrong = stage.path().join("other.json");
        fs::write(&wrong, &bytes).unwrap();
        assert!(read_plan(&wrong).is_err());
        let path = stage.path().join("plan.json");
        bytes.resize(1024 * 1024, b' ');
        fs::write(&path, &bytes).unwrap();
        assert!(read_plan(&path).is_err());
    }

    #[test]
    fn cleanup_requires_the_verified_executable_to_still_be_present() {
        let (app, stage, plan) = fixture();
        assert!(install_transaction(stage.path(), &plan, |_| Ok(())).is_ok());
        fs::write(
            stage.path().join("plan.json"),
            serde_json::to_vec(&plan).unwrap(),
        )
        .unwrap();
        fs::write(
            stage.path().join("result.json"),
            br#"{"success":true,"can_cleanup":true,"message":"ok"}"#,
        )
        .unwrap();
        fs::write(app.path().join(&plan.executable_name), b"other program").unwrap();
        assert!(finish_update(stage.path(), 0, app.path()).is_err());
        assert_eq!(
            fs::read(stage.path().join("backup").join(MAIN_EXE)).unwrap(),
            b"old executable"
        );
    }

    #[cfg(windows)]
    #[test]
    fn occupied_executable_is_left_intact() {
        use std::os::windows::fs::OpenOptionsExt;
        let (app, stage, plan) = fixture();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(app.path().join(&plan.executable_name))
            .unwrap();
        assert!(install_transaction(stage.path(), &plan, |_| Ok(())).is_err());
        drop(held);
        assert_eq!(
            fs::read(app.path().join(&plan.executable_name)).unwrap(),
            b"old executable"
        );
    }
}
