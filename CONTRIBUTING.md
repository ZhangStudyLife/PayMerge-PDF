# 贡献指南

## 提交改动

从 `main` 创建分支并通过 PR 提交。PR 写清改动、验证结果和待验证场景。复现问题时使用合成 PDF、截图和配置。安全漏洞通过私密渠道报告，见 [安全政策](SECURITY.md)。

本地构建步骤见 [README](README.md#构建与测试)。CI 运行 Linux 检查、Windows 单文件 EXE 的合成票据 CLI 测试、Windows 离屏 GUI 测试及 Rust 供应链检查。通过 GitHub Actions 的作业日志查看失败详情。

## 正式发版

1. 在发版 PR 中同步更新 `Cargo.toml` 和 `Cargo.lock` 的项目版本，把 `CHANGELOG.md` 中要发布的内容移到 `## [X.Y.Z] - YYYY-MM-DD`。
2. 合入 `main` 后，打开 Actions 中的 **Publish Windows release**，选择 `main` 并输入 `X.Y.Z`。首次运行保留 `publish` 关闭，从工作流产物下载预演的 EXE、SHA-256、SBOM 和发布说明。
3. 核对预演结果后重新运行工作流并打开 `publish`。已配置 SignPath 时，维护者在 SignPath 批准本次签名。正式发布后用上一正式版验证应用内下载和升级。
4. 在 Release 附件中核对两个 EXE、`.exe.sha256`、`.cdx.json` 和 `update.json`。失败后可重跑同一提交的工作流以续传草稿。

## WinGet 与 Scoop

`packaging/winget` 和 `packaging/scoop` 存放首版清单样例。首次提交使用已通过供应链检查且带校验文件的正式 Release，更新清单中的版本、URL 和 SHA-256。WinGet 清单提交到 `microsoft/winget-pkgs` 的 `manifests/z/ZhangStudyLife/PayMerge-PDF/X.Y.Z/`，Scoop 清单提交到 `ScoopInstaller/Extras` 的 `bucket/paymerge-pdf.json`。两个清单使用同一个 Windows x64 Release 附件。

WinGet 首版入库后，为专用 GitHub 提交账号生成有效期有限的 classic PAT，范围选择 `public_repo`。将其保存为 Actions secret `WINGET_CREATE_GITHUB_TOKEN`。**Update WinGet manifest** 每天检查正式 Release，可手动运行进行预演。确认清单通过验证后，勾选 `submit` 可立即提交更新 PR。Scoop Extras 按清单的 `checkver` 和 `autoupdate` 更新，哈希来自 Release 的 `.sha256` 文件。
