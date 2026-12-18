# exDesktop-rs

exDesktop 的 Rust 原生桌面实现。macOS 界面使用 iced 和 wgpu Metal，消息与多账号会话使用 TDLib。应用包内置 TDLib、OpenSSL 和 zlib。账号数据默认保存在 `~/Library/Application Support/exDesktop-rs`，可用 `EXD_DATA_DIR` 指定 Git 工作树之外的独立目录。

功能覆盖 MTProto WebSocket 代理、SQLite 消息归档与检索、幽灵模式和防撤回、媒体系统硬解、Lua 5.4 沙箱插件、逐插件权限及脱敏审计。

| 模块 | 职责 |
| --- | --- |
| `apps/exd-desktop` | macOS 启动入口、账号与应用运行时、隔离诊断 |
| `exd-core`、`exd-store` | 应用目录、设置、日志、SQLite 持久化与 FTS5 |
| `exd-proto`、`exd-tgws` | TDLib 绑定、会话与独立 MTProto WebSocket 代理 |
| `exd-privacy` | 幽灵模式、防撤回、敏感数据与链接检查 |
| `exd-media`、`exd-ui` | 媒体缓存、VideoToolbox/CoreAudio、Metal 与窗口界面 |
| `exd-plugins` | Lua 沙箱、权限、宿主调用与活动审计 |

## 构建和测试

构建需要 Intel 或 Apple Silicon Mac、Apple Command Line Tools、Rust 与 Pixi。Command Line Tools 提供 Clang、SDK 和 macOS 打包工具，Pixi 按 `pixi.lock` 安装 CMake、Ninja、gperf、pkg-config、OpenSSL 与 zlib。无需 Homebrew 或完整 Xcode。应用声明的最低运行版本为 macOS 13.0。工具安装见 [Rust](https://rustup.rs) 和 [Pixi](https://pixi.sh/latest/installation/)。

~~~sh
cd rust
rustup toolchain install stable --profile minimal --component rustfmt --component clippy
rustup override set stable
pixi install --locked
scripts/build_tdlib.sh
cargo build --locked --release -p exd-desktop
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS=-Dwarnings cargo doc --locked --workspace --no-deps
cargo test --locked --workspace
~~~

`scripts/build_tdlib.sh` 固定使用 `scripts/tdlib.rev`，按架构在 `vendor/tdlib/` 保存可校验的本机缓存，并为 TDLib 设置 macOS 13.0 部署目标。跨架构打包需要对应的 Rust target，以及在对应架构的原生 Mac 上构建并校验过的 TDLib 缓存。

## 打包与安装

~~~sh
cd rust
scripts/package_macos.sh --dmg
(cd target/dist && shasum -a 256 -c SHA256SUMS)
codesign --verify --deep --strict --verbose=2 target/dist/exDesktop-rs.app
~~~

默认架构为当前 Mac，输出到 `rust/target/dist/`。用 `--arch x86_64|arm64` 和 `--out DIR` 可选择架构与输出目录。`--dmg` 同时生成 DMG、ZIP 和 `SHA256SUMS`。DMG 里有应用与 `/Applications` 快捷方式。

如需像原版 Release 一样打开直接扫码登录，打包时传入你自己在 [my.telegram.org](https://my.telegram.org) 申请的 `TG_API_ID` / `TG_API_HASH`（或在 GitHub 仓库 Secrets 中配置 `TG_API_ID` / `TG_API_HASH`）：

~~~sh
TG_API_ID=你的ID TG_API_HASH=你的32位哈希 scripts/package_macos.sh --dmg
~~~

即使未在编译期注入，首次在登录页填入一次应用凭据并通过验证后，也会自动保存在本机隔离配置 `~/Library/Application Support/exDesktop-rs/config.json`（不随设置预设导出），之后启动直接进入二维码扫码登录（可点击切换手机号登录）。

确认哈希后可将应用拖入「应用程序」。已有副本时用 Finder 替换整个应用包。以下命令适用于首次安装和已核验的 ad-hoc 签名副本。

~~~sh
cd rust
test ! -e /Applications/exDesktop-rs.app &&
  ditto target/dist/exDesktop-rs.app /Applications/exDesktop-rs.app &&
  xattr -dr com.apple.quarantine /Applications/exDesktop-rs.app &&
  open /Applications/exDesktop-rs.app
~~~

## 诊断与性能复现

~~~sh
cd rust
bin="$PWD/target/dist/exDesktop-rs.app/Contents/MacOS/exd-desktop"
"$bin" --check-tdlib
"$bin" --dry-smoke --with-tgws
"$bin" --check-gpu
"$bin" --check-plugins
~~~

`--check-tdlib` 检查 TDLib 版本和退出，`--dry-smoke --with-tgws` 验证隔离会话与本地代理，`--check-gpu` 验证 Metal 渲染，`--check-plugins` 验证插件配额、授权和审计。`--headless-login` 或 `--headless-login --qr` 用于终端登录，需要用户自己的 Telegram API 凭据。

`--check-media-gpu` 和 `--media-bench` 使用合成媒体样本。首次生成样本需要 FFmpeg CLI，已有样本可从 `EXD_MEDIA_FIXTURE_DIR` 读取。正式应用播放走原生媒体路径，包内 Mach-O 无 FFmpeg 动态链接。下面的命令可预生成样本，并运行与收官验收相同的本地测量。

~~~sh
cd rust
bin="$PWD/target/dist/exDesktop-rs.app/Contents/MacOS/exd-desktop"
fixtures="$PWD/target/phase6/media-fixtures"
EXD_MEDIA_FIXTURE_DIR="$fixtures" "$bin" --check-media-gpu
python3 scripts/verify_macos.py --media-fixtures "$fixtures"
cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture
~~~

验收脚本需要 Python 3 和已登录的本机图形桌面。它搬移整包，在临时 HOME、账号及媒体目录下运行五项诊断和 LaunchServices 启动，再测首帧、预登录待机、启用插件的 10,000 条消息待机、`--gpu-bench` 全屏滚动和 `--media-bench` 的 240 条混合媒体压力。测量时通过 System Events 将测试窗口置前。单独复测万条消息可运行 `"$bin" --plugin-fixture --scene history --exit-after 32`。原始结果写入被 Git 忽略的 `target/phase6/`。

## 实测与覆盖范围

[Phase 6 收官报告](PHASE_6.md) 汇总 Intel 实机的体积、首帧、内存、CPU、帧时间与回归门禁，区分安装目录、压缩包和运行内存三个口径。

| 同机测量 | 结果 |
| --- | --- |
| x86_64 分发 | App 47.16 MiB，DMG 22.78 MiB，ZIP 20.09 MiB |
| 预登录首帧与待机 | 三次首帧中位数 572.78 ms，RSS 峰值 81.36 MiB，平均 CPU 0.073% |
| 10,000 条历史、两款插件启用 | RSS 峰值 99.86 MiB，平均 CPU 0.072% |
| 3456×1944 @ 120 Hz 全屏滚动 | 关／开模糊 118.75／120.00 FPS，P95 为 8.508／8.558 ms |
| 240 条混合媒体 | RSS 峰值 189.96 MiB，后台回落到 101.64 MiB，后台 CPU 0.125% |
| 独立代理 `dd`／`ee` 回环 | 各三轮，最大峰值 3.64 MiB |

本阶段仍待验证或实现的范围包括真实公网 Telegram 登录和远端媒体、Apple Silicon 真机和远端矩阵、Linux/Windows 应用交付、Cloudflare HTTP/2 隧道及 WebM/VP9 alpha 贴纸。应用签名为 ad-hoc，Developer ID 签名和公证属于后续分发流程。
