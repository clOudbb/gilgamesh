# Project Scripts

| 入口 | 用途 | 运行目录与参数 | 输出和影响 |
| --- | --- | --- | --- |
| [check.sh](check.sh) | 依次执行 Rust 格式检查、Clippy、测试和构建 | 根目录执行 `sh scripts/check.sh`；脚本自行切换到项目根目录，无参数 | 失败时立即退出；构建和测试写入 `target/`；不修改源码格式 |
| [run.sh](run.sh) / [dev.py](dev.py) | 增量构建并启动开发版 | `./scripts/run.sh`，Windows PowerShell 用 `py -3 scripts/dev.py` | 更新 `target/desktop/` 内的应用。加 `--build-only` 只构建，`--path` 只打印路径。 |

macOS 和 Windows 的 [CI](../.github/workflows/ci.yml) 都运行 `check.sh`。使用 rustup 安装[项目工具链](../rust-toolchain.toml)指定的 Rust stable、rustfmt 和 Clippy。首次构建可能需要下载依赖。如果 [Cargo.lock](../Cargo.lock) 缺失或与 [Cargo.toml](../Cargo.toml) 不一致，`--locked` 会让检查失败。

Windows 本地可使用 Git Bash 运行脚本，也可在项目根目录用 PowerShell 依次执行以下命令。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo build --workspace --all-targets --all-features --locked
```

以上检查只覆盖 Rust 工程。下方的打包流程会额外验证内置下载引擎。

## 本地开发

需要 Rust stable、Python 3.11–3.14 及本机编译工具。macOS 使用 Xcode 命令行工具，Windows 使用 MSVC 和 Windows SDK。macOS 及 Windows Git Bash 可在项目根目录执行以下命令。

```sh
./scripts/run.sh
./scripts/run.sh --build-only
./scripts/run.sh --path
```

每次启动前运行 Cargo 的 dev 构建。首次构建或[后端版本](../Backends.toml)、[Python 依赖清单](engines/gallery_dl/requirements.txt)、构建模块改变时，脚本在临时虚拟环境中安装依赖并用 PyInstaller 生成 gallery-dl。只改 Rust 时复用已有引擎，构建产物没变则直接启动。开发版不加载 Sparkle 或 WinSparkle。

macOS 应用位于 `target/desktop/Gilgamesh.app`，Windows 可执行文件位于 `target/desktop/Gilgamesh/Gilgamesh.exe`。先退出运行中的旧实例，再启动新版本。编译或组装失败会保留上一份应用，并停止启动。开发版和发行版默认使用相同的应用数据目录，可通过 `GILGAMESH_DATA_DIR` 指定独立的绝对路径。

运行 `python3 -m unittest discover -s scripts` 可离线测试开发版复用、发版检查和构建失败时的行为，Windows 用 `py -3 -m unittest discover -s scripts`。

## 下载引擎版本检查

在根目录编辑 [Backends.toml](../Backends.toml) 的精确版本，运行 `python3 scripts/backends.py lock`。工具从 Google 官方 Release 获取两端的 Magika，校对发布摘要并记录归档及可执行文件的字节数和 SHA-256。核对来源、版本、大小和摘要后一起提交清单与 [Backends.lock](../Backends.lock)。Magika 允许固定到指定的 2.x RC，交付前在双端验证 CLI。运行 `python3 scripts/backends.py check` 离线检查一致性，常规构建不会联网刷新锁文件。Rust 构建只内嵌目标平台的安装信息，开发与发行脚本根据同一把锁安装 gallery-dl 和独立固定的 Python 依赖。

打标签前在准备发布的分支运行 [Prepare desktop update](../.github/workflows/updates.yml)，默认模式 `check` 只把报告写入运行摘要。也可以随时在本地运行 `python3 scripts/check_engines.py`，Windows 用 `py -3 scripts/check_engines.py`。查询只需要 Python 标准库。

报告遍历[随应用交付的引擎](engines/__init__.py)。gallery-dl 以 PyPI 有未撤回文件的三段数字正式版为准，按数字比较版本。报告从最近 30 条 GitHub 发布记录中摘选变更，按关键词提示复测范围。完整变更请打开各版本链接核对。查不到上游时显示 `Check failed`，缺少说明时显示 `Notes unavailable`。均可重试或保留已锁定版本。无效的本地版本声明会阻止构建。

1. **保持版本**。选择 `build-pinned` 即可验证当前提交。每次构建前都会重新生成报告。发现新版也不会改写文件或安装候选版本。
2. **选择升级**。逐个检查相关的站点、授权、默认值和归档变更，修改对应引擎的精确版本。修改后按上面的步骤重新生成锁文件。外部调试 CLI 也必须匹配。配置修订与依赖版本分别管理。
3. **验证决定**。运行 Rust、Python 检查和下方本机打包。提交选定的版本及必要适配，在两端通过验证后再创建标签。兼容性检查失败时先核对旧任务、同步与筛选行为，修复或保留原版本。

新增引擎时在 [Rust 入口](../src/engines/mod.rs) 注册适配器，在 [Python 入口](engines/__init__.py) 登记对应模块，提供锁文件声明、更新查询、运行目录、打包和验证逻辑。发行构建所需的 Python 清单由 [requirements-build.txt](requirements-build.txt) 引入。不要在 UI、任务核心或发版工作流里追加站点判断。

## 本机发行打包与验收

支持 macOS Apple Silicon 和 Windows x64。发行构建需在仓库根目录新建专用虚拟环境，已有其他用途的环境请另选目录。

```sh
python3 -m venv .venv
.venv/bin/python scripts/backends.py install
.venv/bin/python scripts/package.py
```

Windows PowerShell 可使用以下命令。

```powershell
py -3 -m venv .venv
.venv\Scripts\python.exe scripts/backends.py install
.venv\Scripts\python.exe scripts/package.py
```

脚本编译 release，按原版 `gallery_dl/__main__.py` 打包 onedir 引擎，收集源码和许可。验证通过后将带版本号的 ZIP 写入 `dist/`，同版本同平台的文件会被替换。临时打包目录自动清理。macOS 生成临时签名的 `Gilgamesh.app`，引擎在 `Contents/Resources/engine`。Windows 使用 `Gilgamesh.exe` 同级的 `engine`。解压后保留整个目录。此步骤不进行公证、正式签名、上传或发布。PR 和手动触发的 CI 都在两个平台执行此过程。

打包会检查可执行文件的精确版本、旧版归档样例和 X 作者页来源分派。可运行 `python3 scripts/check_engines.py --verify-installed <资源目录>` 离线检查版本。macOS 传入应用内的 `Contents/Resources`，Windows 传入 `Gilgamesh.exe` 所在目录。

原版 CLI 冒烟测试只监听 127.0.0.1，使用独立临时目录和归档，核对下载、移走文件后跳过、另存副本及停止。可指定绝对路径 `GILGAMESH_GALLERY_DL` 后单独执行 `cargo test --locked loopback_download -- --ignored`。另有可选的 `cargo test --locked native_trash_disposable_fixture -- --ignored`，会将一个临时文件移入系统废纸篓或回收站，不清空回收站。

验收时用临时图片目录测试选取、预览、重命名和重启恢复。检查取消移除、权限失败和没有回收站的磁盘。真实授权仅使用明确获准的测试账号，另行记录平台、版本与结果。单机测试不能替代另一平台的验收。

## 生成支持更新的发行包

默认的 `scripts/package.py` 继续生成手动升级的本机 ZIP。发行构建使用同一虚拟环境，增加 `--updates`，从 `Cargo.toml` 读取正式三段版本号。macOS 使用系统 tar、Xcode 命令行工具和 hdiutil，Windows 需要 NSIS 3 和 MSVC。SDK 来自上游固定版本的 GitHub Release，使用前验证 SHA-256。离线构建可把 `GILGAMESH_UPDATE_ARCHIVE` 指向原版 Sparkle tar.xz 或 WinSparkle ZIP。

```sh
python scripts/package.py --updates --output dist/updates
python scripts/test_updates.py
```

在激活的虚拟环境执行。省略 `--output` 时安装包直接写入 `dist/`。指定 `--output` 时需要一个尚不存在的目录，脚本会同时写入签名所需的构建清单。构建只需公开的 `GILGAMESH_UPDATE_PUBLIC_KEY`。macOS 生成含 Sparkle 的 DMG，Windows 生成 WinSparkle 安装版和无 DLL 的便携 ZIP。安装版位于当前用户的 Programs 目录，升级和卸载保留外部的数据库、图库、凭据与归档。已有手动版需先手动安装一次。开发版直接打开 GitHub Releases，不读取签名密钥。

### 签名及发布

1. 在受信任的发布环境用 Sparkle 2.11 的 `generate_keys` 创建专用 Ed25519 密钥对并离线备份。向仓库变量 `GILGAMESH_UPDATE_PUBLIC_KEY` 写入 Base64 公钥。给受保护的 `desktop-release` 环境配置同名密钥对的私密变量 `GILGAMESH_UPDATE_PRIVATE_KEY`，格式为新的 32 字节种子的 Base64。只允许可信版本标签访问该环境。私钥禁止放在仓库、构建参数、日志或产物中。不要在升级时临时更换公钥。
2. 完成[引擎检查](#下载引擎版本检查)，更新 Cargo 版本、锁文件与变更记录。在分支手动触发 **Prepare desktop update** 并选择 `build-pinned` 验证双端打包。正式发布时在相同提交创建匹配版本的 `vX.Y.Z` 标签，选择该标签再次执行 `build-pinned`。构建阶段不接触私钥。两个构建任务分别写入内部清单，记录应用和引擎版本、架构、公钥、提交及包摘要。签名阶段校验清单并生成更新清单和 SHA256SUMS，只创建 GitHub Release 草稿。
3. 签名脚本在 macOS 运行，入口为 `python3 scripts/appcast.py dist vX.Y.Z`。它核对标签、文件集和双端构建清单、通过 CryptoKit 校对公钥、通过 Sparkle 的 sign_update 对 DMG 和 EXE 签名及验签，还会对 macOS 清单签名。两端分别使用固定的 `appcast-macos.xml` 和 `appcast-windows.xml`，下载地址固定到具体版本。设置 `SPARKLE_SIGN_TOOL` 为本机 sign_update 绝对路径可运行篡改测试。
4. 手动核对草稿内三个安装包、两个 XML 和校验和，完成双端升级验证后再发布为 Latest。不要用缺少任一清单的版本替换 Latest。不要修改已签名文件。系统代码签名和公证不在这条流程内。

### 验收与恢复

- 用隔离测试账号和测试签名密钥，验证真实来源下载、全新安装以及从上一版升级。检查权限拒绝、损坏包、断网、跳过和取消。确认用户关闭自动检查后不会自动发请求，手动入口仍然生效。
- 先打开更新提示，再启动一个长任务。执行中和停止收尾时都必须拒绝安装。任务结束不会自动重启。空闲时再次操作，核对版本、设置、账号、旧队列、资源库、远端同步与 gallery-dl 去重。Windows 另验便携版与卸载。
- 安装失败时退出应用后从可信发布页手动重新安装，保留数据目录。签名失败时先核查密钥及包，禁止关闭校验。升级涉及数据格式变化时先验证旧快照兼容性和迁移备份。当前版本只加带默认值的更新偏好，无需改写旧队列。

## 识别组件验收

在 macOS arm64 和 Windows x64 分别执行以下命令。首装与重装测试会下载两次锁定的官方安装包。验证系统代理时，仅对测试进程取消大小写两种形式的 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY` 和 `NO_PROXY`，保持系统代理开启。在线升级测试会替换不匹配的旧版本。导入测试额外覆盖真实错标图片、分批检测及内容保留，须将环境变量 `MAGIKA_TEST_ARCHIVE` 指向本平台的官方原始归档。三项均使用临时目录，不读写用户安装状态。

```sh
cargo test --locked magika::tests::online_install_and_reinstall -- --ignored --nocapture
cargo test --locked magika::tests::online_upgrade -- --ignored
cargo test --locked magika::tests::official_import_and_removal -- --ignored
```
