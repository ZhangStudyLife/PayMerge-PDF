# 合票 · PayMerge-PDF

把一张或多页发票、购买记录和支付记录合成一份 A4 PDF。**Windows x64 单文件程序，票据识别和合并全程在本机完成。**

[下载 Windows 单文件版](https://github.com/ZhangStudyLife/PayMerge-PDF/releases/latest) · [使用说明](docs/使用说明.md) · [7.7 测试报告](docs/7.7-测试报告.md) · [变更日志](CHANGELOG.md)

![合票工作区](docs/previews/workspace-ready.png)

## 合并报销材料

1. 运行带版本号的 EXE，拖入发票 PDF、购买记录和支付记录。两类截图各至少一张，支持 PNG 和 JPEG。多单共用一张发票时，可以分栏多选。
2. 核对票号和价税合计。扫描页、缺失字段和冲突值需要核对原件并确认。可选“核对截图金额”，分别比较购买实付和支付记录合计。
3. 点击“合并 PDF”。首次导出填写姓名、学号和保存位置。文件名为 `姓名_学号_金额_票号后四位.pdf`，重名时可覆盖、加序号或取消。

多页发票按原顺序排版。最后一页发票放在 A4 上半页，下半页先排购买记录，再排支付记录。每组按添加顺序等比缩放和换行。输出按 A4、300 DPI、约 10 mm 边距排版，原始文件保留。

## 本机识别

- 文字型 PDF 优先按版面位置读取票号、日期、销售方和金额。大写金额和小写金额按分核对，差一分也会显示冲突。
- 扫描页可读取发票二维码中的票号和日期，并尝试使用 Windows 已安装的简体中文 OCR。没有相应语言包时仍可手动补填。程序不下载识别模型，不调用在线识别服务。
- 截图金额核对由用户主动触发。发现重复截图、多个实付金额或无法判断的记录时，保留原件供复核。核对结果不会改写发票金额。

## 命令行调用

将下方的 `PayMerge-PDF.exe` 换成实际文件名。先用 `inspect` 读取 UTF-8 JSON。当 `requires_confirmation` 为 `true` 时，核对原件后再给 `merge` 加上 `--confirm`，必要时用 `--number` 和 `--amount` 补齐字段。

```powershell
.\PayMerge-PDF.exe inspect --invoice "发票.pdf" | Out-String
.\PayMerge-PDF.exe inspect --invoice "发票.pdf" --purchase "购买记录.png" --payment "支付记录.jpg" | Out-String
.\PayMerge-PDF.exe merge --invoice "发票.pdf" --purchase "购买记录.png" --payment "支付记录.jpg" --output "报销.pdf" | Out-String
```

两类截图参数均可重复。只读发票文字层时加 `--no-ocr`。完整参数、返回字段和退出码见[命令行接口](docs/使用说明.md#命令行接口)。桌面上的“Agent 自动合并”可以复制适用于当前程序和目录的提示词。提示词含个人信息，请只交给可信的本地 Agent。

## 单文件、设置和更新

程序内嵌 PDFium、中文字体、毛笔标题字体和许可文本。首次使用时在用户缓存中校验并加载 PDF 引擎，生僻字按需加载。“设置 → 许可”可查看第三方许可。配置及缓存位于 `%LOCALAPPDATA%\PayMerge-PDF`。第一次运行可从 EXE 旁迁移旧版 `config.json`，原文件保留。

**7.7 起默认关闭自动检查更新。** 点击“更新”可查询本仓库的正式 GitHub Releases。在设置中主动开启自动检查后，程序在启动时及每 6 小时检查一次。更新时核对文件长度和 SHA-256，再验证新版版本号和 PDF 引擎。若升级失败，程序会尝试回滚，无法确认恢复成功时保留备份。个人设置和已生成的 PDF 不参与替换。

7.1 及更早版本需手动下载单文件版。7.2 起可在程序内升级。通过包管理器安装的用户请通过原渠道升级。

## 构建与测试

GitHub Actions 在 PR 和 `main` 推送时运行 Linux 检查、Windows CLI、原生库和离屏界面测试、升级回滚以及 Rust 供应链审计。维护者从 `main` 手动发版，默认预演。正式发布包含 SHA-256 文件、CycloneDX SBOM 和应用内更新清单。[构建记录](https://github.com/ZhangStudyLife/PayMerge-PDF/actions/workflows/windows.yml) · [发版步骤](CONTRIBUTING.md#正式发版)

在 Linux x64 上交叉构建。Ubuntu 24.04 需安装 `build-essential`、`curl`、`python3`、`xz-utils`、`pkg-config` 和 `libssl-dev`。Linux 验证使用系统 OpenSSL，Windows 客户端使用系统 TLS。项目脚本准备 Rust、LLVM-MinGW 和 Zstandard 1.6.0，构建缓存默认留在项目内。

```bash
bash scripts/setup.sh
source scripts/env.sh
bash scripts/check.sh
bash scripts/build.sh
bash scripts/build-windows-tests.sh --lib --bin paymerge-pdf --test core
cargo build --locked --target x86_64-pc-windows-gnullvm --examples
```

固定 Rust 1.100.0、LLVM-MinGW 20261117 UCRT、目标 `x86_64-pc-windows-gnullvm`、eframe 0.37.0、pdfium-render 0.9.8 和 PDFium 8244。其余版本见 `Cargo.lock`。发布启用 LTO、符号剥离和路径重映射。产物为 `dist/PayMerge-PDF-X.Y.Z-windows-x64/PayMerge-PDF.exe`。

在 Windows 映射到同一构建目录后运行 `scripts/test_windows.ps1` 和 `scripts/test_single_file.ps1 -Source local`。Python 3.12 安装 `requirements-validation.txt` 中的验证依赖后，可运行 `python scripts/test_cli.py <EXE路径>` 和 `python scripts/benchmark_windows.py <EXE路径>`。具备中文 OCR 的 Windows 环境还可按[测试报告](docs/7.7-测试报告.md#复测)复测扫描件。测试使用合成数据及独立缓存，普通用户无需安装 Python 或设置 `PAYMERGE_DATA_DIR`。

界面验证使用 egui_kittest 离屏渲染，不操作实际桌面。重新生成文档预览图时，给测试构建命令加上 `--features previews`，再在 Windows 指定 `PAYMERGE_PREVIEW_DIR` 并运行原生测试。真实票据、个人配置和开发缓存不入库。

## 许可

原创代码采用 [MIT 许可证](LICENSE)，允许商用、修改和再分发，分发时须保留版权和许可声明。PDFium、字体和第三方依赖沿用各自的许可证。字体来源及构建过程见 [Noto Sans SC 来源](assets/font-source.json)、[字形拆分脚本](scripts/build_fonts.py)和[标题字体来源](assets/ink-font-source.json)。另见[代码签名策略](docs/code-signing.md)。
