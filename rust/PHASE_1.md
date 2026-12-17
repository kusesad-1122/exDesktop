# Phase 1 验收报告

基线为主脑已验收的 `674c1b1d467ff36c08a1d57bf0cbcab76219bc32`。开工前执行
`git push -u origin feat/rust-rewrite`，退出码为 `0`。提交 Phase 1 前执行
`git ls-remote origin refs/heads/feat/rust-rewrite`，退出码为 `0`，原始输出如下。

```text
674c1b1d467ff36c08a1d57bf0cbcab76219bc32	refs/heads/feat/rust-rewrite
```

实测平台为 macOS 26.7.3（25G342）x86_64，Rust/Cargo 1.100.1。工作区声明的最低
Rust 版本从 1.85 调整为 1.88，满足锁定的 `time 0.3.55` 和所用标准库 API 的编译要求。
全工作区回归沿用 Phase 0 构建的 `libtdjson`，首次构建见 [PHASE_0.md](PHASE_0.md)。

## VERIFIED

| 模块 | 实现及验证 |
| --- | --- |
| `exd-core` | 默认数据目录为 `~/Library/Application Support/exDesktop-rs`，支持 `EXD_DATA_DIR`。测试覆盖默认路径、覆盖路径和拒绝旧目录。配置逐代原子替换，保留有效备份，损坏时回读，拒绝覆盖未来版本。预设按允许字段导出，兼容 v0/v1，保留目标端本地凭据。真实子进程触发 panic，检查报告和滚动文件日志的时间戳与凭据、手机号脱敏。 |
| `exd-store` | 本机文件库实测 WAL、NORMAL、外键开启和 5000 ms busy timeout，`user_version=1` 在事务内迁移并复开检查。锁库时单线程 Tokio 仍能驱动定时器。各业务表通过 `account_id` 隔离。删除状态引用冻结的消息归档行，两类正文共享一份 FTS5 索引。测试覆盖重复删除事件、管理员批量删除、单聊清理、二次移除及索引同步、编辑历史、隐藏话题、雷达、两种预设来源和跨账号隔离。 |
| `exd-tgws` | 默认绑定 `127.0.0.1:1443`，最多尝试 20 个连续端口。生成 16 字节系统随机密钥，独立进程内运行 Tokio 代理。三种 MTProto 帧格式、带符号 DC、Telegram WebSocket 主备、Cloudflare Worker 与域名中继均通过本地 TLS/WebSocket 回环。直连支持 `--dc-ip`，保留目标 SNI 和证书校验。连接池按 DC、媒体和测试标志隔离，支持限额、重连退避和 120 秒空闲淘汰。 |

### 上游对齐

- 配置、同步和崩溃行为参考 `exd_config.cpp/.h`、`exd_settings_sync.cpp/.h` 和
  `exd_crash_log.cpp/.h`。持久化参考 `exd_hidden_topics.cpp/.h`、`exd_ttl_saver.cpp/.h`
  和 `exd_radar.cpp/.h`，文件均位于 `Telegram/SourceFiles/exd/`。
- 代理实现前读完 `exd_ws_proxy.cpp` 和 `tgws/proxy/` 的 15 个模块及
  `__init__.py`，包括 `_aes.py`、`fake_tls.py`、`raw_websocket.py`、
  `bridge.py`、`pool.py`、`tg_ws_proxy.py`、`cf_websocket.py`、
  `cf_h2.py`、`h2_transport.py`、`balancer.py`、`config.py`、`event_loop.py`、
  `network_debug.py`、`stats.py` 和 `utils.py`。许可证随 crate 保留。
- Fake-TLS 按上游校验清零 `ClientHello.random` 后的整条 ClientHello 的 HMAC。
  `session_id` 受该 HMAC 覆盖，服务端原样回显。签名尾部还原时间戳，接受 ±120 秒，
  命中重放缓存时拒绝。以域名配置选择 `ee`，缺省运行 `dd`，与 C++ 入口的模式选择一致。
- 两种 Cloudflare WebSocket 路由读取显式配置的域名。TLS 使用 rustls 的 AWS-LC
  加密后端，静态链接至代理。协议处理和调度在 Rust 进程内完成，无 Python 运行时。

### 独立入口与复现

从 `rust/` 执行下列命令。首次构建可用 `pixi run --locked cargo build --release -p exd-tgws`
提供本地构建工具。

```sh
cargo build --release -p exd-tgws
target/release/exd-tgws --help
cargo test -p exd-tgws --test loopback -- --nocapture
cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture
```

日常启动使用 `target/release/exd-tgws`。通过 `--fake-tls-domain HOST` 选择
Fake-TLS，通过 `--cfproxy-domain BASE` 和 `--cfproxy-worker-domain HOST` 配置
Cloudflare 中继。首次启动将生成的密钥保存在隔离配置的 `credentials.proxy_secret`，
终端只显示监听地址。客户端密码形如 `dd<secret>` 或 `ee<secret><hex(domain)>`。
`--pool-size 0` 沿用上游关闭直连池与直连路径的语义。独立入口的
`--once` 在一个客户端结束、任务收尾后退出，校验失败时返回非零。

### 迭代记录

- 最初一次 Release 编译因池循环中的误写退出 `101`。修正语法后重跑了独立二进制。
- 初次 `ee` 回环在测试对端将同一 SNI 的普通预热握手也断言成 `/apiws_test`，
  测试退出 `101`。断言移到实际收到中继 init 的连接上，继续校验 SNI、请求路径和 DC。
- Clippy 初跑分别发现恒定断言和固定大小的 `chunks_exact`。两次退出均为 `101`，
  修正后重跑了调试与 Release lint。
- 引入独立进程的失败退出码后，一轮回环字节校验通过，但 WebSocket 对端直接断开 TCP，
  `--once` 退出 `1`。对端改为发送 WebSocket Close，保留代理的失败判定并重跑两种模式。
- 收尾将已声明的套接字缓冲配置应用至两端 TCP，并补测脱敏不会遮盖日志及崩溃报告的时间戳。

### UNRESOLVED

- **CF-H2 隧道**在本阶段延期。真实 WebSocket 路径通过 `UpstreamTransport`
  转发已认证的客户端流，后续可在同一边界实现 HTTP/2 握手、多路复用及流控，并补独立回环。
- **公网与平台覆盖**。本次用独立 MTProto 客户端和实际的本地 TLS/WebSocket 对端测试
  Telegram 与 Cloudflare 路由，尚未对公网端点、真实账号登录或其他系统做实测。
  RSS 门禁覆盖下述 Intel Mac 上每轮一条会话的工作负载。

交付停在 Phase 1，待主脑独立复审。`td_execute` 日志控制及多账号 `TdRouter` 归 Phase 2。


## 命令与实测输出

### 工作区与补充回归

下表命令在 `rust/` 执行。完整 stdout/stderr、退出码和逐轮实际进程命令保存在本机 `rust/target/phase1/` 下，对应文件名见表格。报告摘录原始行，部分绝对路径用 `$PWD` 表示。

| 实际命令 | 退出码 | 原始日志文件 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | `0` | `fmt.log` |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | `0` | `clippy.log` |
| `env RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps` | `0` | `doc.log` |
| `cargo test --workspace` | `0` | `workspace.log` |
| `cargo test -p exd-core -p exd-store -p exd-tgws -- --nocapture` | `0` | `phase1.log` |
| `cargo test -p exd-proto -- --nocapture` | `0` | `proto.log` |
| `cargo build --release -p exd-tgws` | `0` | `release-build.log` |
| `cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture` | `0` | `rss.log` |
| `otool -L target/release/exd-tgws` | `0` | `dylibs.log` |
| `env EXD_DATA_DIR=$PWD/target/phase1/desktop cargo run -p exd-desktop -- --check-tdlib` | `0` | `desktop.log` |
| `cargo check --workspace` | `0` | `check.log` |
| `cargo clippy --release -p exd-tgws --all-targets -- -D warnings` | `0` | `release-clippy.log` |

`cargo fmt --all -- --check` 的 stdout/stderr 为空。

`clippy.log`

```text
    Checking exd-core v0.1.0 ($PWD/crates/exd-core)
    Checking exd-tgws v0.1.0 ($PWD/crates/exd-tgws)
    Checking exd-store v0.1.0 ($PWD/crates/exd-store)
    Checking exd-desktop v0.1.0 ($PWD/apps/exd-desktop)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.57s
```

`doc.log`

```text
    Checking exd-core v0.1.0 ($PWD/crates/exd-core)
 Documenting exd-core v0.1.0 ($PWD/crates/exd-core)
 Documenting exd-desktop v0.1.0 ($PWD/apps/exd-desktop)
 Documenting exd-tgws v0.1.0 ($PWD/crates/exd-tgws)
 Documenting exd-store v0.1.0 ($PWD/crates/exd-store)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.85s
   Generated $PWD/target/doc/exd_core/index.html and 8 other files
```

`workspace.log` 的 14 个测试通过，以下为测试结果原始行。

```text
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test preset_allowlist ... ok
test paths_respect_override_and_legacy_boundary ... ok
test recovery_and_forward_compatibility ... ok
test isolated_panic_and_log ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test native_client_lifecycle ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.45s
test tests::migration_and_pragmas ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test scoped_settings_survive_reopen ... ok
test retained_content_and_fts ... ok
test locked_writer_does_not_block_runtime ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
test upstream::tests::ordering_and_worker_query ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test failed_refill_backs_off_then_rotates_idle_connection ... ok
test ee_media_test_dc_and_replay ... ok
test cloudflare_worker_and_relay ... ok
test dd_prewarm_refill_and_reject ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.99s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### 配置、SQLite 与 TDLib

配置子进程日志与 SQLite 文件库测试均通过。当前 `rusqlite` 的 `bundled` 构建启用 FTS5。复开文件库后，编译选项与 PRAGMA 保持一致。向冷库写入前由专用线程打开文件和执行迁移，Tokio 通过容量 64 的有界队列和 oneshot 收发。

```text
test preset_allowlist ... ok
test paths_respect_override_and_legacy_boundary ... ok
test recovery_and_forward_compatibility ... ok
test isolated_panic_and_log ... ok
WAL, sync, FK, busy ms, schema, FTS5 = ("wal", 1, 1, 5000, 1, 1)
WAL, sync, FK, busy ms, schema, FTS5 = ("wal", 1, 1, 5000, 1, 1)
test tests::migration_and_pragmas ... ok
test scoped_settings_survive_reopen ... ok
test retained_content_and_fts ... ok
test locked_writer_does_not_block_runtime ... ok
```

`proto.log`

```text
client=1 updateOption(version)=1.8.72 matched getOption, authorizationStateWaitTdlibParameters → authorizationStateClosed
client=2 updateOption(version)=1.8.72 matched getOption, authorizationStateWaitTdlibParameters → authorizationStateClosed
dropped handle released the receiver, close before login passed
TDLib commit_hash=ba53e6aefe05047ca11c476bfad519c5d580e7d5, shutdown with pending requests passed
test native_client_lifecycle ... ok
```

独立桌面探针仍可完成 Phase 0 的授权前生命周期。

```text
client=1 updateOption(version)=1.8.72 authorizationStateWaitTdlibParameters → authorizationStateClosed
```

### MTProto、TLS 和 WebSocket 回环

测试客户端执行真实的 AES-CTR 和 HMAC 握手。独立测试对端以运行时生成的证书完成 TLS 升级，检查 `binary` 子协议、实际 SNI 和路径，解密并比较每一帧。用错密钥、HTTP 误连接、伪造会话 ID、过期 ClientHello 和重放均被拒绝。媒体测试 DC从 `-10002` 正确映射至 `kws2-1.web.telegram.org/apiws_test` 和 relay DC `-2`。两条 `dd` 会话分别使用已预热及补充的连接。关停时等待客户端和预热任务结束，测试对端也回收所有连接，监听地址可重新绑定。

```text
     Running tests/loopback.rs (target/debug/build/exd-tgws/04a1fce4dfd34a08/out/loopback-04a1fce4dfd34a08)

running 4 tests
refill backoff 1.023849224s, idle rotation after 121s virtual time
test failed_refill_backs_off_then_rotates_idle_connection ... ok
verified TLS SNI=worker.test path=/apiws?dst=149.154.167.51&dc=2 relay_dc=2 subprotocol=binary
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
verified TLS SNI=kws2-1.web.telegram.org path=/apiws_test relay_dc=-2 subprotocol=binary
mode=dd tag=ef dc=2 frames=32 upload=2031805 download=2031805 byte_equal=true
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
mode=ee tag=ee dc=-10002 frames=32 upload=2031808 download=2031808 byte_equal=true
tamper, wrong key, expiry, replay Summary { accepted: 5, rejected: 4, failed: 0, pool_hits: 0, finished: 5 }
test ee_media_test_dc_and_replay ... ok
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
verified TLS SNI=kws2.relay.test path=/apiws relay_dc=2 subprotocol=binary
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
mode=dd tag=ef dc=2 frames=32 upload=2031805 download=2031805 byte_equal=true
test cloudflare_worker_and_relay ... ok
Summary { accepted: 5, rejected: 2, failed: 0, pool_hits: 2, finished: 5 }
test dd_prewarm_refill_and_reject ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.97s
```

### Release 独立进程 RSS

每轮用新目录和新密钥启动 Cargo 构建的 Release 可执行文件。测试驱动执行 `/usr/bin/time -l`，下面为实际参数的可复现形式。各次运行的临时路径和端口记录在 `rss.log`。测试客户端与 TLS 对端位于测试进程，计时目标仅为代理进程。

```sh
EXD_DATA_DIR="$run_dir" /usr/bin/time -l "$release_binary" \
  --once --port 0 --dc-ip 2:127.0.0.1 --upstream-port "$peer_port" --ca-der "$test_ca"
# ee 在上述参数后追加 --fake-tls-domain example.test
```

| 接入模式 | 第 1 次峰值（字节） | 第 2 次峰值（字节） | 第 3 次峰值（字节） | 进程退出码 |
| --- | ---: | ---: | ---: | --- |
| `dd` | 3,608,576 | 3,698,688 | 3,579,904 | 0 / 0 / 0 |
| `ee` | 3,555,328 | 3,624,960 | 3,567,616 | 0 / 0 / 0 |

峰值最高为 3,698,688 字节（3.53 MiB），低于 5,242,880 字节（5 MiB）。每轮双向各传 32 帧、2,031,808 字节，逐帧比较一致。这里使用 macOS time 的 `maximum resident set size` 字段。

```text
round 1 listening 127.0.0.1:49921
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.10 real         0.03 user         0.00 sys
             3608576  maximum resident set size
round 2 listening 127.0.0.1:49929
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.07 real         0.03 user         0.00 sys
             3698688  maximum resident set size
round 3 listening 127.0.0.1:49937
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.07 real         0.03 user         0.00 sys
             3579904  maximum resident set size
mode=dd RSS bytes [3608576, 3698688, 3579904], limit 5242880
round 1 listening 127.0.0.1:49945
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.06 real         0.03 user         0.00 sys
             3555328  maximum resident set size
round 2 listening 127.0.0.1:49953
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.06 real         0.03 user         0.00 sys
             3624960  maximum resident set size
round 3 listening 127.0.0.1:49961
verified TLS SNI=kws2.web.telegram.org path=/apiws relay_dc=2 subprotocol=binary
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
Summary { accepted: 1, rejected: 0, failed: 0, pool_hits: 0, finished: 1 }
exit=Some(0)
        0.06 real         0.03 user         0.00 sys
             3567616  maximum resident set size
mode=ee RSS bytes [3555328, 3624960, 3567616], limit 5242880
test release_rss ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.48s
```

Release 产物的动态库检查原始输出如下。

```text
target/release/exd-tgws:
	/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)
	/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1356.0.0)
```
