# 合票 · PayMerge-PDF

发票、购买记录、支付记录，合成一份 A4 PDF。Rust 原生 Windows 程序，极简水墨界面，**只需一个 EXE**。

[下载 Windows 单文件版](https://github.com/ZhangStudyLife/PayMerge-PDF/releases/latest) · [使用说明](docs/使用说明.md) · [7.2 测试报告](docs/7.2-测试报告.md)

项目原创代码采用 MIT 许可证，允许商用、修改及再分发，分发时须保留版权和许可声明。PDFium、字体及第三方依赖沿用各自的许可证。[MIT License](LICENSE) · [Code signing policy](docs/code-signing.md)

![合票](docs/previews/workspace-ready.png)

## 使用

点击发布说明顶部的下载链接，运行文件名带版本号的 Windows x64 EXE 即可。下方命令示例中的 `PayMerge-PDF.exe` 请替换为实际文件名。

启动后可直接添加材料。首次导出时填写姓名、学号，可在“设置”修改保存位置。单笔报销可直接拖入发票 PDF、购买截图和支付截图。多单共用一张发票时，在“购买记录”和“支付记录”栏分别点击“添加”，每栏都可多选。发票占 A4 上半页，两类截图在下半页按比例缩放、换行。核对票号、金额，点击“合并 PDF”。缺失或冲突的关键字段需要补填并确认；图片型 PDF 通过人工填写完成输出，不包含 OCR。

保留原有多页排布、A4 / 300 DPI / 10 mm 边距、等比缩放和自动命名。文件名为“姓名_学号_金额_票号后四位.pdf”，重名可覆盖、加序号或取消。票据在本地处理，不上传。

## 命令行调用

点击右上角“Agent 自动合并”可复制带当前 EXE 路径和 CLI 用法的提示词，粘贴给本机 Agent 并提供材料目录。`inspect` 识别发票，`merge` 合并发票、购买记录和支付记录。两条命令均可独立运行。agent 可以直接启动子进程并读取 UTF-8 JSON。完整参数、返回字段和退出码见[命令行接口](docs/使用说明.md#命令行接口)。

```powershell
.\PayMerge-PDF.exe inspect --invoice "发票.pdf" | Out-String
.\PayMerge-PDF.exe merge --invoice "发票.pdf" --purchase "购买记录.png" --payment "支付记录.jpg" --output "报销.pdf" | Out-String
```

## 单文件与设置

分发物和程序目录只需要一个 EXE。PDFium、中文字体、毛笔字标题字体和第三方许可均内嵌；运行时将 PDF 引擎校验并加载到用户缓存，配置保存在 `%LOCALAPPDATA%\PayMerge-PDF`。字体及许可在内存中读取，“设置 → 许可”可以查看许可全文。程序目录不需要配套的 DLL、升级器、许可文件或新的 `config.json`；更新暂存会在完成后清理。

旧版 `config.json` 可在第一次启动时从 EXE 旁自动迁移到用户数据目录，保留姓名和输出路径，首次导出时补填学号；旧配置原件不删除。

## 更新

启动时和运行期间每 6 小时检查本仓库正式 GitHub Releases，也可点击“更新”。下载单 EXE、核对 GitHub SHA256 后，点击“重启并升级”。程序复制自身作为临时升级进程，等待旧实例退出后替换原 EXE，并校验新版版本号和内嵌 PDF 引擎；失败时恢复原文件。个人设置和输出 PDF 不参与替换，升级暂存文件完成后清理。支持中文、空格路径及重命名后的 EXE。

7.4 起优先从 GitHub 发布页读取 `update.json`；读取失败时改查 Releases API。附件连接失败时会尝试 GitHub 附件 API，也可以在更新窗口点击“浏览器下载”。主界面的“给个 Star”链接打开项目仓库。

**7.1 及更早版本首次切换到单文件版需要手动下载。** 旧版本采用 ZIP 更新协议；7.2 起可在程序内直接升级。

## 构建与测试

GitHub Actions 在 PR 和 `main` 推送时运行 Linux 检查、Windows CLI 和离屏 GUI 回归测试以及 Rust 供应链审计。正式发版由维护者从 `main` 手动触发，默认预演。发布说明来自 [变更日志](CHANGELOG.md)，正式 Release 附带 SHA-256 和 CycloneDX SBOM。[构建记录](https://github.com/ZhangStudyLife/PayMerge-PDF/actions/workflows/windows.yml) · [发版步骤](CONTRIBUTING.md#正式发版)

本地 Linux x64 构建沿用相同脚本。工具链、依赖缓存、临时文件和构建产物均在项目内。

```bash
bash scripts/setup.sh
source scripts/env.sh
bash scripts/check.sh
bash scripts/build.sh
bash scripts/build-windows-tests.sh
cargo build --locked --target x86_64-pc-windows-gnullvm --examples
```

固定 Rust 1.100.0、LLVM-MinGW 20261117 UCRT、目标 `x86_64-pc-windows-gnullvm`、eframe 0.37.0、pdfium-render 0.9.5、PDFium 8125；其余依赖见 `Cargo.lock`。发布启用优化、LTO 和符号剥离。`scripts/prepare_bundle.py` 在构建前压缩 PDFium、字体和许可，产物为 `dist/PayMerge-PDF-X.Y.Z-windows-x64/PayMerge-PDF.exe`。

Windows 在项目映射目录运行 `scripts/test_windows.ps1` 和 `scripts/test_single_file.ps1 -Source local`。正式发布后可用 `-Source github` 验证实际下载、升级与回滚。脚本将用户数据及运行缓存隔离到项目 `.tmp`，并在结束时清理；无需安装 Windows 编译环境。`PAYMERGE_DATA_DIR` 用于测试隔离，正常运行无需设置。

验证 agent 子进程调用时，在有 `requirements-validation.txt` 所列依赖的 Windows Python 环境执行 `python scripts/test_cli.py <EXE路径>`。脚本在临时目录生成合成票据，检查 JSON、退出码、截图顺序和覆盖行为。

UI 通过 egui_kittest 离屏渲染检查。测试不使用 Computer Use 或系统鼠标键盘注入。真实票据、个人配置及开发缓存不入库。字体来源和子集记录见 `assets/font-source.json` 与 `assets/ink-font-source.json`。
