# Phase 6 macOS 分发与实机验收

本阶段以已独立终审的 `5c61e476073937af4d31d72e931824263dba7997` 为基线。测试机为 Intel Core i7-12700H、16 GiB RAM、macOS 26.7.3（25G342）、NVMTL NVIDIA RTX 3070 Ti Laptop GPU，主屏 3456×1944、2×、120 Hz。构建使用 Rust 1.100.1、Pixi 0.85.0、Apple Command Line Tools 和 SDK 26.5。以下路径相对于 `rust/`。

## VERIFIED 构建、签名和隔离运行

`scripts/package_macos.sh` 通过 Pixi 锁文件校验 TDLib 缓存，用锁定的 Cargo 依赖构建 Release，在输出文件系统的临时目录组装应用。它只修改打包副本中的 Mach-O，依赖限定为系统库与包内四库。打包前的 TDLib 缓存声明最低系统为 26.0，本阶段将 CMake 部署目标改为 13.0 并重编译。打包断言拒绝任何最低系统高于 13.0 的包内 Mach-O。

主程序唯一的 `LC_RPATH` 为 `@executable_path/../Frameworks`，四个库各自的 ID 为 `@rpath/<文件名>`，搜索路径只允许 `@loader_path` 及带尾斜线的等价项。图标使用原版 PNG，按 Apple iconset 槽位生成。Bundle ID 为 `io.github.kusesad1122.exdesktop-rs`，版本 0.1.0（构建号 1）。本阶段未注册 `tg` URL scheme，避免与系统现有 Telegram 客户端争用。

| 命令或断言 | 退出码 | 原始证据 |
| --- | ---: | --- |
| `scripts/build_tdlib.sh` | 0 | `tdlib-build.log`，首次重建后复跑命中缓存 |
| `scripts/package_macos.sh --dmg` | 0 | `package-final.log` |
| `scripts/package_macos.sh --arch x86_64 --out target/dist --dmg` | 0 | `package-final-repeat.log`，同目录替换 |
| `codesign --verify --deep --strict --verbose=2` | 0 | `codesign-isolated.log`，副本显示 valid on disk |
| 五个包内 Mach-O 的 `lipo -verify_arch`、`otool -L / -l` | 0 | 打包日志与副本的 `macho-*-{linked,loads}.log` |
| `DYLD_PRINT_LIBRARIES=1 ... --check-tdlib` | 0 | `check-tdlib.log`，版本 1.8.72 |
| `--dry-smoke --with-tgws` | 0 | `dry-smoke.log` |
| `--check-gpu` | 0 | `check-gpu.log` |
| `--check-media-gpu` | 0 | `check-media-gpu.log` |
| `--check-plugins` | 0 | `check-plugins.log` |
| `xattr -dr com.apple.quarantine`，随后 `open -W -n ... --args --ui-fixture --scene home --exit-after 6` | 0、0 | `bundle-results.tsv` 与 `launchservices-window.log`，Metal 正常退出、零验证错误 |
| `shasum -a 256 -c SHA256SUMS`、解开 ZIP、验证并只读挂载 DMG | 0 | `archive-check.log`，两处应用文件哈希与原包相同，签名有效，DMG 中 `/Applications` 链接正确 |

复核把包复制到 `/private/tmp/exd-phase6-*/`，工作目录、HOME、数据目录和媒体目录也在临时目录。五个 Mach-O 的 `otool` 输出均通过 `/Users/`、`/opt/`、`/usr/local/`、`.pixi`、`vendor/tdlib` 禁止路径检查。dyld 实测 `libtdjson.dylib`、`libssl.3.dylib`、`libcrypto.3.dylib`、`libz.1.dylib` 四个随包库全部来自副本的 `Contents/Frameworks`。Apple 框架另外从共享缓存加载了 `/usr/lib/libz.1.dylib`，两条 zlib 记录均保留在日志。首次校验把系统 zlib 也当作包内库，收紧为检查四个非系统镜像的来源，首次日志留在 `verifier-attempt-1/`。

## VERIFIED 分发体积

| 产物 | exDesktop-rs x86_64 | 对照 |
| --- | ---: | --- |
| `.app` | 47.16 MiB，49,455,740 文件字节。磁盘占用 47.18 MiB，48,312 KiB | 本机官方 Swift Telegram 13.3.0 安装目录，`du -sk` 得 169,940 KiB（165.96 MiB）。`du -skA` 的逻辑大小为 367.41 MiB |
| UDZO `.dmg` | 22.78 MiB，23,884,618 字节 | 上游 exDesktop 7.5.1.3 x64，284.89 MiB，298,725,109 字节 |
| `.zip` | 20.09 MiB，21,067,225 字节 | 上游 exDesktop 7.5.1.3 x64，230.39 MiB，241,580,376 字节 |

上游文件字节来自 GitHub Release 资产 API，对照只比较同类压缩格式。本机 Telegram 的目录值按磁盘占用口径核对。 [上游发行资产](https://github.com/metawka/exDesktop/releases/expanded_assets/v7.5.1.3)

同架构原位重新打包通过签名和哈希验证，包内 Release 主程序 SHA-256 保持 `d93e3350eec3cd818031af6b1cfcb04de6b5eb1b725ef807ced8b00b37d2b37b`。两次 DMG／ZIP 哈希各有变化，分发时以同一批次的 `SHA256SUMS` 为准。两轮归档哈希保留在 `stamped-first-archive-sha256sums` 与 `target/dist/SHA256SUMS`。

## VERIFIED 最终包性能

应用的数据均来自构建树外同一签名包。完整命令和退出码见 `target/phase6/bundle-results.tsv`，汇总见 `bundle-metrics.json`。独立代理由同一 checkout 构建并单独计量。

| 场景 | 本机实测 | 门禁 |
| --- | --- | --- |
| 独立 `exd-tgws` `dd` TLS/WebSocket 回环 | 峰值 RSS 3.543／3.504／3.426 MiB | 三轮均 ≤ 5 MiB |
| 独立 `exd-tgws` `ee` TLS/WebSocket 回环 | 峰值 RSS 3.473／3.637／3.559 MiB | 三轮均 ≤ 5 MiB |
| 预登录进程首次提交窗口帧 | 808.220／572.778／474.811 ms，中位数 572.778 ms | 三次退出 0 |
| LaunchServices 启动主页夹具 | 752.405 ms，窗口 2560×1640，零验证错误 | `open -W -n` 退出 0 |
| 预登录前台待机 | 样本峰值 RSS **81.355 MiB**，平均 CPU **0.073%** | ≤ 150 MiB、< 1% |
| 10,000 条历史、两款插件启用 | 样本峰值 RSS **99.863 MiB**，平均 CPU **0.072%** | ≤ 150 MiB、< 1% |
| 全屏滚动，关模糊 | **118.75 FPS**，P50 **8.342 ms**，P95 **8.508 ms**，475 帧 | ≥ 110 FPS，0 验证错误 |
| 全屏滚动，开模糊 | **120.00 FPS**，P50 **8.332 ms**，P95 **8.558 ms**，480 帧 | ≥ 110 FPS，0 验证错误 |
| 240 条混合媒体 | 峰值 RSS **189.96 MiB**，RAM LRU 峰值 **63.97 MiB**；前台 178.25 MiB，退后台 101.64 MiB，回落 **76.61 MiB**，后台 CPU **0.125%** | 峰值 ≤ 280 MiB，缓存 ≤ 64 MiB，后台 CPU < 1% |

首帧计时从 `main()` 到首个 `frame.present()`，三次使用独立进程和空数据目录，系统文件缓存自然保留。LaunchServices 一栏同样是应用进程内计时。待机以 `/bin/ps -p PID -o rss=,time=` 每约 250 ms 采样，固定使用首帧或插件场景就绪后第 10–24 秒。预登录采样 54 点、13.683 秒，插件历史 55 点、13.924 秒。窗口日志确认 `messages=10000 enabled_plugins=2 decorated_rows=13`。之前预登录第 4 秒附近仍有启动活动，原始数据留在 `verifier-attempt-4/`。

滚动在同一 3456×1944、2×、120 Hz 实屏顺序测量，每档 4 秒，以成功提交的帧计算帧率和相邻帧 P50/P95。早期一轮开模糊为 **109.75 FPS**、P95 16.844 ms，低于门限，原始退出码 1 留在 `verifier-attempt-3/gpu-bench.log`。最终同门限复测退出 0。媒体数据同时以进程资源计数器和外部采样记录，外部峰值为 188.141 MiB，窗口日志确认视频帧及语音解码完成，退出时无活动音视频。代理用 `/usr/bin/time -l` 测每个独立进程的最大 RSS，`cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture` 退出 0。

## VERIFIED 工作区与交付范围

`target/phase6/workspace.tsv` 记录的 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps`、`cargo test --workspace` 均退出 0，56 项测试通过。Rust 源码占位语句扫描退出 1，表示零匹配。排除 `rust/` 和新工作流后，`git diff main --stat` 输出为空。签名包、压缩包、截图、运行日志、账号数据和测试数据库均在 Git 工作树之外或忽略目录内。

新工作流使用 `macos-15-intel` 和 `macos-15`，缓存 Pixi、TDLib 产物和 Cargo 下载，上传两种压缩格式与 SHA-256 清单。PyYAML 6.0.4 已验证 YAML、触发范围、架构矩阵和 action 提交固定值。证据见 `workflow-yaml.log`。 [GitHub runner 架构](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)

## Phase 0–6 里程碑

| 阶段 | 验收交付 |
| --- | --- |
| [Phase 0](PHASE_0.md) | Rust 工作区、固定 TDLib 与 FFI 生命周期 |
| [Phase 1](PHASE_1.md) | 配置、SQLite 及独立 MTProto WebSocket 代理 |
| [Phase 2](PHASE_2.md) | 多账号会话、隐私中间件及离线冒烟 |
| [Phase 3](PHASE_3.md) | 中文 Metal 原生窗口、虚拟列表与 120 Hz 级滚动测试 |
| [Phase 4](PHASE_4.md) | 缓存上限、macOS 音视频及 240 条混合媒体压测 |
| [Phase 5](PHASE_5.md) | Lua 5.4、插件中心、宿主授权与脱敏审计 |
| Phase 6 | 签名分发包、隔离整包回归、同机性能测量与 macOS 构建工作流 |

## UNRESOLVED

- Apple Silicon 真机与 GitHub Actions 双架构远端作业仍待回传结果。macOS 13.0 是包的最低部署声明，实机运行发生在 26.7.3。
- 真实 Telegram 公网登录、扫码、2FA、远端消息和媒体、跨网重试仍待授权后的端到端验证。
- Linux／Windows 应用分发、Cloudflare HTTP/2 隧道及 WebM/VP9 alpha 贴纸留待后续。
- 本地分发包使用 ad-hoc 签名。Developer ID 签名、公证和跨主机归档逐字节复现仍待验证。
