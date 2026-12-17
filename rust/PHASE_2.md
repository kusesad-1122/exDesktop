# Phase 2 验收报告

以主脑已验收的 `7f1a8a9ff91f224120681d0125edeefdfd54f568` 为基线。开工时
本地和 `origin/feat/rust-rewrite` 指向该提交。实测环境为 macOS 26.7.3
（25G342）x86_64，Rust/Cargo 1.100.1，TDLib 1.8.72（
`ba53e6aefe05047ca11c476bfad519c5d580e7d5`）。TDLib 构建沿用
[Phase 0 的锁定脚本](PHASE_0.md)。

## VERIFIED

| 交付 | 实现与证据 |
| --- | --- |
| TDLib 日志 | 绑定并封装 `td_execute`。同步结果在同线程的下一次 FFI 调用前完成解析，返回拥有数据的 JSON。进程单例创建客户端前将 verbosity 设为 1。CLI 通过 TDLib 的文件日志流写入隔离的 `logs/tdlib.log`。集成测与 CLI 输出均无 level 3 的轮询日志。 |
| 多账号协议引擎 | `TdRouter` 的一条专用线程独占 `td_receive`。按真实 `@client_id` 投递，账号各有容量 256 的事件队列。请求用 `@extra` 关联回复，超时或取消后丢弃迟到回复。积压只关闭超限账号。未发首条请求的句柄未分配原生 ID，关闭它不会启动 TDLib 实例。已启动的客户端等待真实关停事件，目录租约保持到原生客户端关闭。 |
| 类型化接口 | `TdSession` 覆盖认证、代理、ChatList 排序与文件夹、消息历史、Forum 分页、发送/回复/引用/转发、发送回执及文件进度。可复制的请求句柄与单一更新消费者可并发运行。Story 上报使用锁定版 TDLib 的 `openStory`。 |
| 归档与迁移 | `v1.sql` 与发布版逐字节一致。v2 在事务内补充发送者、话题、回复目标和编辑状态。实际 v1 文件库先写入归档、编辑、删除标记和 FTS5，升级后两次复开并验证全部保留。 |
| 隐私中间件 | 通过类型化请求拦截读取、输入、Story、上线，并在收到发信成功回执后下发离线。新消息和历史进入账号归档，永久删除合入时间线，缓存清理忽略。编辑正文与服务端编辑时间不会重复创建同一份原文。二次删除清理快照、编辑、雷达命中与 FTS。 |
| 本地安全 | 自动测试覆盖剪贴板凭据告警、BIP-39 风格助记词、同形字与伪装链接、推广参数、关键词雷达、连续刷屏折叠、TTL 照片下载及文件转存、广告和代理赞助条目过滤。Streamer 提供分类、例外、脱敏字段及 ID/号码遮盖策略。 |
| 无头 CLI | 保留 `--check-tdlib`。普通和带代理的 `--dry-smoke` 均在临时目录并发打开两份真实 TDLib 库。验证账号各自的授权前状态、SQLite 记录、幽灵读取和完整关闭。代理模式实际绑定两个 localhost 监听器，在 TDLib 中注册 `dd` 与 `ee` 参数，注册保持禁用。 |

### 上游行为对齐

实现隐私模块前阅读了 `Telegram/SourceFiles/exd/` 下
`exd_safety.cpp/.h`、`exd_radar.cpp/.h`、`exd_flood.cpp/.h`、
`exd_ttl_saver.cpp/.h` 和 `exd_streamer.cpp/.h`。另核对了
`exd_config.cpp` 的幽灵模式开关、TDLib 锁定 schema 和发送/关闭实现。
短消息折叠沿用同发送者、至少四条、五分钟窗口与 20 字符的边界。
代理赞助来源取自真实 `chatSourceMtprotoProxy` 字段。

`updateDeleteMessages` 只给出会话、消息 ID、是否永久和是否来自缓存。
同一永久删除更新有多个不同 ID 时，按批次保存到既有 `admin_batch` 字段。
该字段用于本地批次显示，删除操作者身份仍需服务端管理日志证据。

### 复现入口

从 `rust/` 执行。真实账号默认使用 `EXD_DATA_DIR/accounts/<account_id>/tdlib/`，
保存的自毁媒体位于同账号的 `ttl-media/`。真实登录要求 Git 工作区之外的数据目录。

```sh
cargo build -p exd-desktop
target/debug/exd-desktop --check-tdlib
target/debug/exd-desktop --dry-smoke
target/debug/exd-desktop --dry-smoke --with-tgws
cargo build --release -p exd-desktop
/usr/bin/time -l target/release/exd-desktop --dry-smoke
```

`--headless-login [--qr] [--account-id ID]` 读取环境变量
`TG_API_ID` 和 `TG_API_HASH`。通过终端完成手机验证码/2FA 或显示 QR 登录链接，
授权后读取主会话列表的前 20 个标题并等待关闭。测试入口无需真实凭据，
TDLib 初始化使用临时数据库、不可用的测试应用参数及 `networkTypeNone`，
SQLite 与隐私处理使用明确标注的本地消息样本。

### 迭代记录

- 首次隐私测试启动时，新的测试二进制缺少 TDLib 的运行时库搜索路径。
  将应用和隐私 crate 的 macOS 链接参数收敛到同一个构建脚本，复测通过。
- 初次 `--dry-smoke --with-tgws` 退出 `1`。TDLib 将 `ee` 以 Base64URL 返回，
  本地代理生成的是十六进制。统一按解码后的密钥字节验证，两个真实 `addProxy` 均通过。
- 安全测试补出 `t.me.evil.test` 一类前缀仿冒，修复后覆盖相邻域名标签及 Unicode 混排。
  Clippy 初跑提示测试中存在可避免的克隆，改用引用切片后复跑。

### UNRESOLVED

- 真实账号登录、扫码/验证码、2FA 以及授权后的 Telegram RPC 尚未做公网实测。
  无头验收实测到授权前等待手机号状态，之后正常关闭。缺凭据拒绝路径已单独验证。
- TTL 转存、永久删除、编辑和发送回执的隐私行为由类型化样本、实际文件及 SQLite
  证明。真实会话中的自毁媒体成功率和删除操作者身份尚未验证。
- 本轮实测平台为 Intel macOS。Streamer 的界面绘制和原生窗口处理归 Phase 3。
  Phase 1 验收报告中的 CF-H2 遗留项继续保留。

交付停在 Phase 2，等待主脑独立复审。


## 命令、退出码和原始输出

下表从 `rust/` 实际执行。完整 stdout/stderr、计时数据和原始退出码在本机 `rust/target/phase2/`。下方摘录原始日志行，将工作目录绝对路径表示为 `$PWD`。

| 命令 | 退出码 | 原始日志 |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | `fmt.log` |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | `clippy.log` |
| `env RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps` | 0 | `doc.log` |
| `cargo test --workspace` | 0 | `workspace.log` |
| `cargo test -p exd-proto -- --nocapture` | 0 | `proto.log` |
| `cargo test -p exd-privacy -p exd-store -- --nocapture` | 0 | `privacy.log` |
| `cargo build -p exd-desktop` | 0 | `debug-build.log` |
| `target/debug/exd-desktop --dry-smoke` | 0 | `smoke-debug.log` |
| `target/debug/exd-desktop --dry-smoke --with-tgws` | 0 | `smoke-tgws.log` |
| `env EXD_DATA_DIR=$PWD/target/phase2/check-tdlib target/debug/exd-desktop --check-tdlib` | 0 | `check-tdlib.log` |
| `cargo build --release -p exd-desktop` | 0 | `release-build.log` |
| `/usr/bin/time -l target/release/exd-desktop --dry-smoke` | 0 | `smoke-release.log` |
| `/usr/bin/time -l target/release/exd-desktop --dry-smoke --with-tgws` | 0 | `smoke-release-tgws.log` |
| `otool -L target/release/exd-desktop` | 0 | `dylibs.log` |
| `env -u TG_API_ID -u TG_API_HASH target/debug/exd-desktop --headless-login` | 1 | `login-env-gate.log` |
| `rg -n 'Begin to wait for updates\|End to wait for updates' target/phase2/{workspace,proto,privacy,smoke-debug,smoke-tgws,check-tdlib,smoke-release,smoke-release-tgws}.log` | 1 | `level3-scan.log` |
| `cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture` | 0 | `tgws-release-rss.log` |
| `rg -n --glob '*.rs' '\b(?:todo\|unimplemented)!\s*\(\|\.unwrap\s*\(' crates apps scripts` | 1 | `source-scan.log` |

格式检查输出为空。两个 `rg` 检查均以 `1` 退出且输出为空，代表无匹配。缺应用凭据的交互入口以 `1` 及时退出，符合预期。

### 工作区门禁

`clippy.log`

```text
   Compiling exd-privacy v0.1.0 ($PWD/crates/exd-privacy)
    Checking exd-desktop v0.1.0 ($PWD/apps/exd-desktop)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.25s
```

`doc.log`

```text
    Checking tokio v1.54.2
   Compiling exd-proto v0.1.0 ($PWD/crates/exd-proto)
    Checking exd-core v0.1.0 ($PWD/crates/exd-core)
 Documenting exd-core v0.1.0 ($PWD/crates/exd-core)
   Compiling exd-privacy v0.1.0 ($PWD/crates/exd-privacy)
   Compiling exd-desktop v0.1.0 ($PWD/apps/exd-desktop)
    Checking tokio-tungstenite v0.28.0
    Checking exd-store v0.1.0 ($PWD/crates/exd-store)
    Checking tokio-rustls v0.26.6
 Documenting exd-proto v0.1.0 ($PWD/crates/exd-proto)
 Documenting exd-store v0.1.0 ($PWD/crates/exd-store)
    Checking exd-tgws v0.1.0 ($PWD/crates/exd-tgws)
 Documenting exd-tgws v0.1.0 ($PWD/crates/exd-tgws)
 Documenting exd-privacy v0.1.0 ($PWD/crates/exd-privacy)
 Documenting exd-desktop v0.1.0 ($PWD/apps/exd-desktop)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.43s
   Generated $PWD/target/doc/exd_core/index.html and 8 other files
```

工作区共 28 个测试通过。

```text
test preset_allowlist ... ok
test paths_respect_override_and_legacy_boundary ... ok
test recovery_and_forward_compatibility ... ok
test isolated_panic_and_log ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s
test streamer_masks_with_per_peer_exceptions ... ok
test paste_and_url_flags_are_structured ... ok
test five_ghost_rules_and_receipts ... ok
test retention_without_edit_history_preserves_latest_text ... ok
test radar_scoped_hits_and_flood_metadata ... ok
test ttl_hooks_transfer_media_and_ad_filter_hides_promotion ... ok
test archive_edit_merge_and_second_delete ... ok
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s
test command::tests::reply_quote_forum_and_download_wire_fields ... ok
test command::tests::fake_tls_proxy_response_uses_canonical_secret ... ok
test chat_index::tests::sorting_update_and_removal_are_stable ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test native_client_lifecycle ... ok
test typed_directory_lease_and_nonblocking_update_consumer ... ok
test flooded_account_does_not_block_other_account ... ok
test expired_and_cancelled_calls_do_not_pollute_updates ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s
test tests::migration_and_pragmas ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test preserves_v1_archive_edits_and_fts ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test scoped_settings_survive_reopen ... ok
test retained_content_and_fts ... ok
test locked_writer_does_not_block_runtime ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
test upstream::tests::ordering_and_worker_query ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test failed_refill_backs_off_then_rotates_idle_connection ... ok
test ee_media_test_dc_and_replay ... ok
test cloudflare_worker_and_relay ... ok
test dd_prewarm_refill_and_reject ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.44s
```

### 真实 TDLib 并发与隐私存储实测

`proto.log`

```text
concurrent clients=2,4 correlated Object {"exd_call": Number(7)}, Object {"exd_call": Number(9)} results=169,361 version=1.8.72 TDLib commit_hash=ba53e6aefe05047ca11c476bfad519c5d580e7d5
client=2 authorizationStateWaitTdlibParameters → authorizationStateClosed
client=4 authorizationStateWaitTdlibParameters → authorizationStateClosed
unused handles allocated no TDLib client
test native_client_lifecycle ... ok
account lease and concurrent typed request/update consumer verified
test typed_directory_lease_and_nonblocking_update_consumer ... ok
full account inbox closed only its own slot
test flooded_account_does_not_block_other_account ... ok
timeout and cancellation discarded native alarm responses
test expired_and_cancelled_calls_do_not_pollute_updates ... ok
```

`privacy.log`

```text
test streamer_masks_with_per_peer_exceptions ... ok
password, bot, API-key, PEM, JWT, mnemonic and IDN/anchor/tracking warnings verified
test paste_and_url_flags_are_structured ... ok
ghost read, ForceRead, typing, story, online and server-confirmed offline all checked
test five_ghost_rules_and_receipts ... ok
test retention_without_edit_history_preserves_latest_text ... ok
three distinct group matches persisted once, other scopes excluded; five-message fold and time-window break verified
test radar_scoped_hits_and_flood_metadata ... ok
TTL media copied byte-for-byte from native cache fixture; sponsored request and proxy promotion filtered
test ttl_hooks_transfer_media_and_ad_filter_hides_promotion ... ok
archive merge IDs=10,20,30,40,50; three edits; ignored cache and non-permanent deletes; purged retained records and FTS
test archive_edit_merge_and_second_delete ... ok
WAL, sync, FK, busy ms, schema, FTS5 = ("wal", 1, 1, 5000, 2, 1)
WAL, sync, FK, busy ms, schema, FTS5 = ("wal", 1, 1, 5000, 2, 1)
wrote schema v1 with two archived rows, one deletion and one edit
reopened schema v2 twice, preserved both FTS hits, deletion and edit; new v2 metadata indexed
test preserves_v1_archive_edits_and_fts ... ok
```

### 独立 CLI Smoke

`smoke-debug.log`

```text
account=1 native_client=1 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
account=2 native_client=2 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
client=1 authorizationStateClosed
client=2 authorizationStateClosed
dry-smoke ok accounts=2 tgws=false
```

`smoke-tgws.log`

```text
account=1 native_client=1 addProxy accepted 127.0.0.1:55574 (disabled)
account=2 native_client=2 addProxy accepted 127.0.0.1:55575 (disabled)
account=1 native_client=1 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
account=2 native_client=2 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
client=1 authorizationStateClosed
client=2 authorizationStateClosed
dry-smoke ok accounts=2 tgws=true
```

`check-tdlib.log`

```text
client=1 updateOption(version)=1.8.72 authorizationStateWaitTdlibParameters → authorizationStateClosed
```

`login-env-gate.log`

```text
Error: "headless-login requires TG_API_ID and TG_API_HASH"
```

### Release macOS 峰值 RSS

| 模式 | 进程退出码 | 峰值（字节） | 峰值（MiB） |
| --- | ---: | ---: | ---: |
| `--dry-smoke` | 0 | 30,314,496 | 28.91 |
| `--dry-smoke --with-tgws` | 0 | 31,289,344 | 29.84 |

这些数据覆盖包含两个真实 TDLib 客户端、SQLite 和本地中间件的整个无头进程。

`smoke-release.log`

```text
account=2 native_client=2 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
account=1 native_client=1 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
client=1 authorizationStateClosed
client=2 authorizationStateClosed
dry-smoke ok accounts=2 tgws=false
        0.15 real         0.05 user         0.07 sys
            30314496  maximum resident set size
                   0  average shared memory size
                   0  average unshared data size
                   0  average unshared stack size
                6349  page reclaims
                2500  page faults
                   0  swaps
                   0  block input operations
                   0  block output operations
                 157  messages sent
                 156  messages received
                   0  signals received
                  63  voluntary context switches
                2782  involuntary context switches
           812438478  instructions retired
           531856986  cycles elapsed
            21139456  peak memory footprint
```

`smoke-release-tgws.log`

```text
account=2 native_client=2 addProxy accepted 127.0.0.1:55780 (disabled)
account=1 native_client=1 addProxy accepted 127.0.0.1:55779 (disabled)
account=2 native_client=2 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
account=1 native_client=1 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
client=1 authorizationStateClosed
client=2 authorizationStateClosed
dry-smoke ok accounts=2 tgws=true
        0.07 real         0.04 user         0.03 sys
            31289344  maximum resident set size
                   0  average shared memory size
                   0  average unshared data size
                   0  average unshared stack size
                8345  page reclaims
                 176  page faults
                   0  swaps
                   0  block input operations
                   0  block output operations
                  90  messages sent
                  89  messages received
                   0  signals received
                  61  voluntary context switches
                1615  involuntary context switches
           507317203  instructions retired
           329841544  cycles elapsed
            21811200  peak memory footprint
```

另复跑 Phase 1 的独立代理内存门禁，分别对 dd/ee 做三轮。

```text
exit=Some(0)
exit=Some(0)
exit=Some(0)
mode=dd RSS bytes [3571712, 3698688, 3792896], limit 5242880
exit=Some(0)
exit=Some(0)
exit=Some(0)
mode=ee RSS bytes [3870720, 3645440, 3641344], limit 5242880
test release_rss ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.49s
```
