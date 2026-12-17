# Phase 0 工程与 TDLib 验收

## 复现

从仓库根目录执行。需要 Rust stable、Pixi、Git 和 Apple Command Line Tools。
首次运行需要联网。脚本从官方仓库按 `scripts/tdlib.rev` 拉取源码，使用
`pixi.lock` 锁定工具，默认以 6 个并行任务编译。可用 `TDLIB_JOBS` 调整。

```sh
cd rust
scripts/build_tdlib.sh
cargo check --workspace
cargo test -p exd-proto -- --nocapture
cargo build -p exd-desktop
/usr/bin/time -l target/debug/exd-desktop --check-tdlib
```

缓存放在 `vendor/tdlib/<arch>/`。再次执行构建脚本时，先核对脚本、版本、
Pixi 锁文件和产物校验和。库、头文件、编译目录和账号数据均不进入 Git。
若指定 `TDJSON_DIR`，Cargo 从该目录下的 `include/` 和 `lib/` 查找 TDLib。
集成测试仍要求运行库与仓库锁定的提交一致。

## 验证范围

上游 `Telegram/SourceFiles/main/main_account.cpp` 在账号生命周期内管理
`MTP::Instance` 和会话。Rust 版通过 `TelegramBackend` 封装官方 TDLib JSON
接口。bindgen 仅生成创建、发送和接收三个函数的声明。Tokio 阻塞线程独占
进程级接收流，按序将事件交给容量为 64 的队列。当前仅支持一个活动客户端。

探针在授权前查询版本，核对请求的 `@extra`、返回值、版本更新和等待参数状态。
发出 `close` 后，必须收到相同客户端的 `authorizationStateClosed` 才能成功退出。
整个过程不提供 API 凭据，也不创建登录会话。后续业务库仅建立 Cargo 边界。

## 2026-12-18 本机实测

基线为 `75a22b7e3b9df5f3b856635724e4ab4d05c88f78`，与检查时两个远端
的 main 一致。平台为 macOS 26.7.3 x86_64，Rust/Cargo 1.100.1，
Apple Clang 21.0.0，SDK 26.5，Pixi 0.85.0。Pixi 环境提供 CMake 4.5.1、
Ninja 1.13.2、gperf 3.3、pkg-config 0.29.2、OpenSSL 3.6.5 和 zlib 1.3.2。

### VERIFIED

| 命令（在 rust/ 下） | 退出码 | 证据 |
| --- | --- | --- |
| `scripts/build_tdlib.sh`，然后重复一次 | 0、0 | MinSizeRel 构建成功，复跑输出 TDLib cache hit |
| `(cd vendor/tdlib/x86_64 && shasum -a 256 -c checksums)` | 0 | 四个动态库、两个头文件全部 OK |
| `codesign --verify --strict --verbose=2 vendor/tdlib/x86_64/lib/libtdjson.dylib` | 0 | valid on disk |
| `cargo check --workspace` | 0 | 8 个库和 1 个应用通过检查 |
| `cargo test -p exd-proto -- --nocapture` | 0 | native_client_lifecycle 通过，1 passed，0 failed，0 ignored |
| `cargo fmt --all -- --check` | 0 | 无格式差异 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | 无警告 |
| `cargo test --workspace` | 0 | 全部通过，现阶段只有 exd-proto 有集成测试 |
| `RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps` | 0 | 文档生成成功 |
| `cargo build -p exd-desktop` | 0 | 调试版 CLI 链接成功 |
| `DYLD_PRINT_LIBRARIES=1 target/debug/exd-desktop --check-tdlib` | 0 | TDLib、SSL、crypto 和 zlib 均从 vendor/tdlib/x86_64/lib/ 加载 |
| `/usr/bin/time -l target/debug/exd-desktop --check-tdlib` | 四次均为 0 | 峰值 RSS 依次为 4,861,952、4,886,528、4,886,528、4,894,720 字节，耗时 0.20–0.24 秒 |

运行库为 x86_64 Mach-O，大小 20,633,376 字节。该次本机构建的
`libtdjson.dylib` SHA-256 为 `5c0f019a5c2ba493abec053b113a1c87dcd279fa942532bb48343d5c8679bb27`。

```text
client=1 updateOption(version)=1.8.72 matched getOption, authorizationStateWaitTdlibParameters → authorizationStateClosed
client=2 updateOption(version)=1.8.72 matched getOption, authorizationStateWaitTdlibParameters → authorizationStateClosed
dropped handle released the receiver, close before login passed
TDLib commit_hash=ba53e6aefe05047ca11c476bfad519c5d580e7d5, shutdown with pending requests passed
```

同一测试还检查并发接收器拒绝、错误请求结构，以及提交 128 个请求后未读回复时
能否完成关闭。原始日志保存在本地 `target/evidence/`，不随 Git 分发。

### 构建过程记录

首次 Ninja 完成 649/649，但执行中的脚本被修改，后处理读到不完整命令并退出 127。
第二次因 lipo 的参数顺序退出 1。将文件名移到 `-verify_arch` 前面，复用 Ninja 产物，
完整脚本与缓存复跑均成功。上游链接器曾提示忽略重复静态库。未改动上游源码。

### UNRESOLVED

Phase 0 两项门禁没有遗留失败。最终脚本尚未在全空缓存中重新完整编译。
仅在 Intel macOS 做了实测。Apple Silicon 只锁定了依赖，其他平台未验证。
登录态 RSS、GPU、代理、媒体和应用包体属于后续阶段，不能从本次探针推断。
