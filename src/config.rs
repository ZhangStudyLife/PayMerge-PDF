use crate::{Result, message};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub name: String,
    pub student_id: String,
    pub output_path_absolute: String,
    pub output_path_relative: String,
    pub auto_check_updates: bool,
}

impl Config {
    pub fn load_migrated(app_dir: &Path, data_dir: &Path) -> Result<Self> {
        if let Some(config) = Self::read_existing(data_dir)? {
            return Ok(config);
        }
        let Some(config) = Self::read_existing(app_dir)? else {
            return Ok(Self::default());
        };
        // Another instance may already have saved settings while we read the legacy file.
        let temp = config.prepare_file(data_dir)?;
        match temp.persist_noclobber(data_dir.join("config.json")) {
            Ok(_) => Ok(config),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                Self::load(data_dir)
            }
            Err(err) => Err(err.error.into()),
        }
    }

    pub fn load(app_dir: &Path) -> Result<Self> {
        Ok(Self::read_existing(app_dir)?.unwrap_or_default())
    }

    fn read_existing(dir: &Path) -> Result<Option<Self>> {
        let file = match fs::File::open(dir.join("config.json")) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(message("配置文件过大"));
        }
        // Legacy UTF-8 files written by Windows PowerShell can have a byte-order mark.
        let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        Ok(Some(serde_json::from_slice(json)?))
    }

    pub fn configured(&self) -> bool {
        valid_personal(&self.name) && valid_personal(&self.student_id)
    }

    pub fn set_output(&mut self, output: &str, app_dir: &Path) {
        if output.is_empty() {
            self.output_path_absolute.clear();
            self.output_path_relative.clear();
        } else {
            let output = Path::new(output);
            let absolute = if output.is_absolute() {
                output.to_path_buf()
            } else {
                app_dir.join(output)
            };
            self.output_path_absolute = absolute.to_string_lossy().into_owned();
            self.output_path_relative = pathdiff::diff_paths(absolute, app_dir)
                .filter(|path| is_relative_output(path))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
    }

    pub fn save(&self, app_dir: &Path) -> Result<()> {
        self.prepare_file(app_dir)?
            .persist(app_dir.join("config.json"))
            .map_err(|e| e.error)?;
        Ok(())
    }

    fn prepare_file(&self, dir: &Path) -> Result<tempfile::NamedTempFile> {
        for (value, label) in [(&self.name, "姓名"), (&self.student_id, "学号")] {
            if !value.is_empty() {
                validate_personal(value, label)?;
            }
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(message("配置文件过大"));
        }
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        Ok(temp)
    }

    pub fn output_directory(&self, app_dir: &Path) -> Result<PathBuf> {
        if self.output_path_absolute.is_empty() && self.output_path_relative.is_empty() {
            return Ok(app_dir.to_path_buf());
        }
        let absolute = Path::new(&self.output_path_absolute);
        if absolute.is_absolute() && absolute.is_dir() {
            return Ok(absolute.to_path_buf());
        }
        let relative = Path::new(&self.output_path_relative);
        if is_relative_output(relative) {
            let output = app_dir.join(relative);
            if output.is_dir() {
                return Ok(output);
            }
        }
        Err(message("配置的输出路径无效，请在“设置”中重新选择"))
    }

    pub fn output_for_edit(&self, app_dir: &Path) -> String {
        if self.output_path_absolute.is_empty() {
            return self.output_path_relative.clone();
        }
        self.output_directory(app_dir)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| self.output_path_absolute.clone())
    }
}

fn is_relative_output(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Normal(_) | Component::CurDir | Component::ParentDir)
    )
}

fn valid_personal(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '_' || ('\u{4e00}'..='\u{9fa5}').contains(&c)
        })
}

pub fn validate_personal(text: &str, label: &str) -> Result<()> {
    if !valid_personal(text) {
        return Err(message(format!(
            "{label}只能包含中文、英文、数字和下划线，且不能为空"
        )));
    }
    Ok(())
}

pub fn numbered_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    for index in 1.. {
        let candidate = path.with_file_name(format!("{stem}_{index}.{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_private_config_must_not_fall_back_to_the_exe_directory() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        fs::create_dir_all(data.join("config.json")).unwrap();
        assert!(Config::load_migrated(root.path(), &data).is_err());
        assert!(data.join("config.json").is_dir());
    }

    #[test]
    fn invalid_absolute_path_does_not_redirect_output_to_the_working_directory() {
        let app = tempfile::tempdir().unwrap();
        fs::create_dir(app.path().join("报销单")).unwrap();
        let config = Config {
            output_path_absolute: ".".into(),
            output_path_relative: "报销单".into(),
            ..Default::default()
        };
        let output = app.path().join("报销单");
        assert_eq!(config.output_directory(app.path()).unwrap(), output);
        assert_eq!(config.output_for_edit(app.path()), output.to_string_lossy());
    }

    #[test]
    fn editing_legacy_settings_keeps_the_relative_output_and_default_blank() {
        let app = tempfile::tempdir().unwrap();
        let data = app.path().join("data");
        assert!(Config::default().output_for_edit(app.path()).is_empty());
        fs::create_dir(app.path().join("输出")).unwrap();
        fs::write(
            app.path().join("config.json"),
            "\u{feff}{\"name\":\"测试\",\"output_path_relative\":\"输出\"}",
        )
        .unwrap();
        let mut config = Config::load_migrated(app.path(), &data).unwrap();
        assert!(!config.auto_check_updates);
        config.auto_check_updates = true;
        config.student_id = "001".into();
        config.set_output(&config.output_for_edit(app.path()), app.path());
        config.save(&data).unwrap();
        let saved = Config::load(&data).unwrap();
        assert!(saved.configured());
        assert!(saved.auto_check_updates);
        assert_eq!(
            saved.output_directory(app.path()).unwrap(),
            app.path().join("输出")
        );
    }

    #[test]
    fn oversized_settings_cannot_replace_or_be_loaded_as_a_private_config() {
        let app = tempfile::tempdir().unwrap();
        let path = app.path().join("config.json");
        fs::write(&path, b"{}").unwrap();
        let config = Config {
            output_path_relative: "x".repeat(MAX_CONFIG_BYTES),
            ..Default::default()
        };
        assert!(config.save(app.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(Config::load(app.path()).is_err());
    }
}
