# Phase 3 验收报告

主脑已验收基线为 `8121a67384dc2c9e8953eee09bbe7f1c17e34432`。开工前本地和
`origin/feat/rust-rewrite` 指向同一提交。Phase 3 采用补充令要求的原版布局和中文界面。
实测机器为 Intel macOS 26.7.3（25G342），NVMTL NVIDIA GeForce RTX 3070 Ti Laptop GPU，
主屏物理分辨率为 3456×1944，刷新率为 120 Hz。

## VERIFIED

### 原版中文界面

视觉依据为仓库中的 [主界面](../docs/screenshots/main.webp)、[设置首页](../docs/screenshots/screen-1.webp)、
[消息](../docs/screenshots/screen-2.webp)、[外观](../docs/screenshots/screen-3.webp)、
[外观续页](../docs/screenshots/screen-4.webp)、[隐私资料](../docs/screenshots/screen-5.webp)、
[AyuGram](../docs/screenshots/screen-6.webp)、[网络](../docs/screenshots/screen-7.webp)、
[插件](../docs/screenshots/screen-8.webp) 与 [品牌图标](../docs/logo.png)。原版
`exd_home.cpp` / `.h`、`exd_md3.cpp` / `.h`、`exd_glass.cpp` / `.h`、
`exd_navigation.cpp` / `.h`、`exd_streamer.cpp` / `.h`、`settings.style` 和
`dialogs.style` 提供布局和交互依据。沿用仓库中的 GPL 许可图标，并按设置参考图绘制白圆底品牌标志。亮暗色沿用同一组布局。

| 核验画面 | 对照内容 | 实机截图 |
| --- | --- | --- |
| 主页 | 66px 导航轨、280px 会话列、62px 会话行、64px 本地时钟、两张统计卡和三张推荐卡 | `target/phase3/visual/home.png` |
| 聊天 | 左入右出气泡、悬浮顶栏、输入岛、编辑回执、半透明删除留存和垃圾桶标记 | `target/phase3/visual/chat.png` |
| 设置首页 | 居中 392px 模态框、暗幕、品牌标志、双列卡片、全宽支持与其他入口 | `target/phase3/visual/settings.png` |
| 外观 | 分段设置卡、单色开关、头像和消息圆角滑块及预览 | `target/phase3/visual/appearance.png` |
| 隐私 | 主播模式、个人资料、AyuGram、五项幽灵模式、删除消息预览 | `target/phase3/visual/privacy.png` |

截图使用同一 Release 程序和单独的本地夹具目录。保留了 macOS 系统标题栏，页面文案、日期、
版本号、会话资料与原版样张分别使用本机语言和夹具数据。截图留在被忽略的 `target/` 目录。
从汉堡菜单进入设置并点击外观，用鼠标将头像圆角从 28 调为 1。设置预览与背后的会话头像
同时变更，隔离配置文件记录了新值。点击暗幕关闭设置。在设置输入框逐键输入 GPU，查询只显示
外观页的 GPU 毛玻璃结果。菜单夜间模式切到中性亮色，随后用 ⌘⇧S 切换主播模式，截图和隔离
配置均确认了变化。右侧资料面板从聊天顶栏打开。
应用设置在覆盖整个窗口的居中模态框中进行。

### 渲染、聊天与后台

- Iced 0.14 与 wgpu 27 在 macOS 只选择 Metal，拒绝 CPU 类型适配器。SVG 库缓存图标的栅格化结果。
  悬浮顶栏与输入岛复制实际 GPU 帧缓冲区域，执行四倍降采样、上采样、圆角遮罩及色调叠加。关掉毛玻璃时直接
  绘制纯色表面，省去背景复制和模糊 Pass。WGSL 由 wgpu/Naga 在运行时处理。
  [Iced Shader API](https://docs.rs/iced/0.14.0/iced/widget/shader/index.html)
  [wgpu 27 后端文档](https://docs.rs/wgpu/27.0.1/wgpu/)
- 会话列按 `ChatIndex` 实时排序，固定高度窗口仅构造可见行。消息流用前缀高度与二分查找定位
  可视窗口及 overscan。支持平滑滚动、底部与未读跳转、触顶翻页、聊天内搜索已加载消息。
- 消息显示引用、转发来源、发送回执、富文本、代码着色、剧透、编辑快照和刷屏折叠。
  链接悬浮提示风险，点击确认后才会打开。粘贴经 `PrivacyLayer` 检查，确认前仅在内存中
  暂存原文。主播模式即时遮罩会话、预览、引用、号码和 ID，快捷键为 `⌘⇧S`。
- 居中设置支持跨页搜索和脱敏预设。账号作用域的留存清理使用单一 SQLite 事务，按复合键清除
  留存、关联记录和索引。配置改动即时反映到界面，文件由后台调用 `AppConfig::save` 原子写入。
- GUI 运行在主线程。后台各账号持续消费真实 TDLib 更新，使用有界通道和独立请求处理，
  配置、归档和代理操作在后台执行。应用连接 TDLib 的手机号、二维码、验证码、邮箱及
  两步验证状态。内置代理使用后台实际监听状态，保存目录对现有媒体留存链路按账号隔离。
  [TDLib 代理入口](https://core.telegram.org/tdlib/docs/classtd_1_1td__api_1_1add_proxy.html)

### 测量口径

- 全屏滚动在毛玻璃各状态稳定后，分别计数完整四秒内成功呈现的帧。P50/P95 依据相邻成功呈现
  的时间间隔。两个状态都经过同一套 10,000 条消息的构造与呈现路径。
- 预登录使用 `--idle-check --exit-after 15`，走默认生产 GUI 和账号后台路径，并提前设置独立
  `EXD_DATA_DIR`、移除 Telegram 应用凭据。夹具待机使用 `--ui-fixture --exit-after 15`
  打开 10,000 条消息的真实聊天窗口。两次窗口独立启动，预热 4 秒后各记录 9 个 RSS 样本。
  平均 CPU 按 8 秒内累计 CPU 时间差计算。截图另行采集。
- 字体检查加载 macOS 系统正文、等宽、CJK 符号和 Emoji 字体。斜体缺少适合的非 ASCII
  字形时用正体与强调色。Iced 文本编辑器消费 Preedit 和 Commit，组合输入期间禁止快捷发送。
  使用本机已选用的微信输入法，在真实聊天窗口用系统按键输入拼音并按空格，观察到预编辑
  `ni'hao` 和提交后的“你好”。两个状态都有截图和实际 Preedit 状态日志。

## UNRESOLVED

- 真实账号的扫码、手机号验证码、邮箱验证、2FA、联网聊天和授权后待机资源尚待人工凭据实测。
  进程资源数据对应预登录与本地夹具。
- 本机已完成拼音预编辑和提交。独立候选窗口的位置及多候选切换尚未核验。
- 传输速度由当前 TDLib 管理。原版 C++ 自有传输层的下载及上传加速尚无等效设置，相关控件展示为不可用。
  个人资料可显示 TDLib 提供的 ID，DC 信息待接入。
- 翻译服务、AI 聊天服务、插件引擎、跨频道聚合动态流和自动更新仅保留了本阶段所需的导航。
  资讯及动态流入口目前定位到真实频道列表。代理的 CF-H2 遗留项仍记在 Phase 1。
- 本机完整实测范围为 Intel macOS。
  停在 Phase 3 验收节点，等待主脑独立复审。

## 迭代记录

首次 GUI 启动命中 Tokio 嵌套运行时 panic，后来将本机事件循环和 Tokio 后台拆开。
早期 exd-ui 测试进程缺少 TDLib 运行时搜索路径，复用现有构建脚本后重跑。
初始四秒帧率窗口与全屏过渡重叠，重测先完成全屏预热。初次带截图的待机试验为
7.372% CPU，正式测量将截图与计时分开。
补充令到达时，前一个视觉版本的门禁已中止。中文界面初轮截图用于校正滚动条和卡片对齐，
正式验收以最终构建和下方原始输出为准。最早的输入注入只验证了工具退出，截图没有出现
预期搜索结果。后来通过真实菜单进入设置，并对查询结果做了文字识别。Cargo 仍提示间接依赖 `block 0.1.6` 的未来兼容性，
本次 Clippy 使用 `-D warnings`。

## 验收命令与实测数据

工作区合计 32 项测试通过。下表命令从 `rust/` 执行。

| 命令 | 退出码 | 日志 |
| --- | ---: | --- |
| `cargo fmt --all -- --check` | 0 | `target/phase3/fmt.log` |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | `target/phase3/clippy.log` |
| `env RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps` | 0 | `target/phase3/doc.log` |
| `cargo test --workspace` | 0 | `target/phase3/workspace.log` |
| `cargo test -p exd-ui virtual_list::tests::ten_thousand_rows_only_construct_visible_and_overscan -- --nocapture` | 0 | `target/phase3/virtual.log` |
| `cargo build --release -p exd-desktop` | 0 | `target/phase3/release.log` |
| `target/release/exd-desktop --check-gpu` | 0 | `target/phase3/check-gpu.log` |
| `python3 target/phase3/idle.py prelogin target/release/exd-desktop` | 0 | `target/phase3/idle-prelogin.log` |
| `python3 target/phase3/idle.py fixture target/release/exd-desktop` | 0 | `target/phase3/idle-fixture.log` |
| `target/release/exd-desktop --gpu-bench` | 0 | `target/phase3/gpu-bench.log` |
| `ls -lh target/release/exd-desktop` | 0 | `target/phase3/size.log` |
| `otool -L target/release/exd-desktop` | 0 | `target/phase3/dylibs.log` |
| `env EXD_DATA_DIR=/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/target/phase3/check-root target/release/exd-desktop --check-tdlib` | 0 | `target/phase3/check-tdlib.log` |
| `target/release/exd-desktop --dry-smoke --with-tgws` | 0 | `target/phase3/smoke.log` |
| `cargo test --release -p exd-tgws --test loopback release_rss -- --nocapture` | 0 | `target/phase3/tgws-rss.log` |
| `python3 target/phase3/capture-scenes.py` | 0 | `target/phase3/visual-capture-final.log` |
| `python3 target/phase3/check-visual.py` | 0 | `target/phase3/pixel-samples.log` |
| `python3 target/phase3/interaction.py appearance` | 0 | `target/phase3/interaction-appearance.log` |
| `python3 target/phase3/interaction.py search` | 0 | `target/phase3/interaction-first/interaction-search.log` |
| `python3 target/phase3/interaction.py ime` | 0 | `target/phase3/interaction-ime.log` |
| `rg -n --glob '*.rs' -e '\btodo!\s*\(' -e '\bunimplemented!\s*\(' -e '\.unwrap\s*\(' crates apps scripts` | 1 | `target/phase3/source-scan.log` |
| `python3 target/phase3/interaction.py search` | 0 | `target/phase3/interaction-search.log` |
| `python3 target/phase3/interaction.py theme-streamer` | 0 | `target/phase3/interaction-theme-streamer.log` |

格式检查输出为空。源码扫描退出 1 表示未匹配到源码禁用项。
早期一轮在全屏退出后立即启动预登录，窗口枚举未匹配到可见窗口。最终轮把两个待机样本放在全屏滚动测试之前采集。

| GPU 毛玻璃 | FPS | P50 帧时间 | P95 帧时间 | 最后一个窗口构造的消息条目 | 验证错误 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 关闭 | 119.00 | 8.334 ms | 8.588 ms | 19 | 0 |
| 开启 | 119.50 | 8.336 ms | 8.610 ms | 19 | 0 |

| Release 可见静止窗口 | 最大采样 RSS | 平均 CPU | 进程退出码 |
| --- | ---: | ---: | ---: |
| 预登录 | 122.37 MiB | 0.125% | 0 |
| 本地 10,000 条消息 | 130.17 MiB | 0.000% | 0 |

动态链接为 macOS 系统库与 TDLib，检查未匹配 CPython、WebKit、Qt、Electron 或 WebView。Phase 1 独立代理的 dd 和 ee 各三次均低于 5 MiB。

### 原始输出

以下保留完整核心诊断和执行器采样。工作区与代理 RSS 保留实际测试输出行，完整构建日志和每一轮数据见 `target/phase3/phase3-evidence.tar.gz`。

<details><summary>clippy.log</summary>

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.28s
warning: the following packages contain code that will be rejected by a future version of Rust: block v0.1.6
note: to see what the problems were, use the option `--future-incompat-report`, or run `cargo report future-incompatibilities --id 1`
```

</details>

<details><summary>doc.log</summary>

```text
    Checking exd-core v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-core)
 Documenting exd-core v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-core)
   Compiling exd-ui v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-ui)
   Compiling exd-desktop v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/apps/exd-desktop)
    Checking exd-store v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-store)
    Checking exd-tgws v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-tgws)
 Documenting exd-store v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-store)
 Documenting exd-tgws v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-tgws)
    Checking exd-privacy v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-privacy)
 Documenting exd-privacy v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-privacy)
 Documenting exd-ui v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-ui)
 Documenting exd-desktop v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/apps/exd-desktop)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.50s
warning: the following packages contain code that will be rejected by a future version of Rust: block v0.1.6
note: to see what the problems were, use the option `--future-incompat-report`, or run `cargo report future-incompatibilities --id 1`
   Generated /Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/target/doc/exd_core/index.html and 8 other files
```

</details>

<details><summary>workspace.log 测试输出</summary>

```text
     Running unittests src/lib.rs (target/debug/build/exd-core/e98686c00fc7fcdf/out/exd_core-e98686c00fc7fcdf)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/config.rs (target/debug/build/exd-core/9958d7197249ea57/out/config-9958d7197249ea57)
running 4 tests
test preset_allowlist ... ok
test paths_respect_override_and_legacy_boundary ... ok
test recovery_and_forward_compatibility ... ok
test isolated_panic_and_log ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
     Running unittests src/main.rs (target/debug/build/exd-desktop/d4da125b02991315/out/exd_desktop-d4da125b02991315)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running unittests src/lib.rs (target/debug/build/exd-media/8ec26311bd6dbaa7/out/exd_media-8ec26311bd6dbaa7)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running unittests src/lib.rs (target/debug/build/exd-plugins/db413d29440ae873/out/exd_plugins-db413d29440ae873)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running unittests src/lib.rs (target/debug/build/exd-privacy/1072737d7fa5d498/out/exd_privacy-1072737d7fa5d498)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/pipeline.rs (target/debug/build/exd-privacy/745470b28c0b5ad5/out/pipeline-745470b28c0b5ad5)
running 7 tests
test streamer_masks_with_per_peer_exceptions ... ok
test paste_and_url_flags_are_structured ... ok
test five_ghost_rules_and_receipts ... ok
test retention_without_edit_history_preserves_latest_text ... ok
test radar_scoped_hits_and_flood_metadata ... ok
test ttl_hooks_transfer_media_and_ad_filter_hides_promotion ... ok
test archive_edit_merge_and_second_delete ... ok
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
     Running unittests src/lib.rs (target/debug/build/exd-proto/80212d927b12b0a6/out/exd_proto-80212d927b12b0a6)
running 3 tests
test command::tests::reply_quote_forum_and_download_wire_fields ... ok
test command::tests::fake_tls_proxy_response_uses_canonical_secret ... ok
test chat_index::tests::sorting_update_and_removal_are_stable ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/lifecycle.rs (target/debug/build/exd-proto/7cf097869b464717/out/lifecycle-7cf097869b464717)
running 4 tests
test native_client_lifecycle ... ok
test typed_directory_lease_and_nonblocking_update_consumer ... ok
test flooded_account_does_not_block_other_account ... ok
test expired_and_cancelled_calls_do_not_pollute_updates ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s
     Running unittests src/lib.rs (target/debug/build/exd-store/446914eb83494fc4/out/exd_store-446914eb83494fc4)
running 1 test
test tests::migration_and_pragmas ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
     Running tests/migration.rs (target/debug/build/exd-store/2dd233adb112de89/out/migration-2dd233adb112de89)
running 1 test
test preserves_v1_archive_edits_and_fts ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
     Running tests/storage.rs (target/debug/build/exd-store/7e47dd614111fc5e/out/storage-7e47dd614111fc5e)
running 3 tests
test scoped_settings_survive_reopen ... ok
test retained_content_and_fts ... ok
test locked_writer_does_not_block_runtime ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
     Running unittests src/lib.rs (target/debug/build/exd-tgws/cfb24c86b0480c83/out/exd_tgws-cfb24c86b0480c83)
running 1 test
test upstream::tests::ordering_and_worker_query ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running unittests src/main.rs (target/debug/build/exd-tgws/4b723de3c16077bb/out/exd_tgws-4b723de3c16077bb)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/loopback.rs (target/debug/build/exd-tgws/a1f118d56eb22a3d/out/loopback-a1f118d56eb22a3d)
running 4 tests
test failed_refill_backs_off_then_rotates_idle_connection ... ok
test ee_media_test_dc_and_replay ... ok
test cloudflare_worker_and_relay ... ok
test dd_prewarm_refill_and_reject ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.18s
     Running unittests src/lib.rs (target/debug/build/exd-ui/06fba407fe5dbdc5/out/exd_ui-06fba407fe5dbdc5)
running 4 tests
test virtual_list::tests::ten_thousand_rows_only_construct_visible_and_overscan ... ok
test state::tests::streamer_toggle_closes_pending_link_and_discards_quote_text ... ok
test state::tests::composing_text_blocks_send_until_ime_commit ... ok
test state::tests::paste_warning_defers_insertion_and_cancel_removes_payload ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s
   Doc-tests exd_core
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_media
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_plugins
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_privacy
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_proto
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_store
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_tgws
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   Doc-tests exd_ui
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

</details>

<details><summary>display.log</summary>

```text
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
2026-12-18 06:30:54.121 system_profiler[46784:5831295] Device PreExisted [000000010000069b] NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))
Graphics/Displays:

    NVIDIA GeForce RTX 3070 Ti Laptop GPU:

      Chipset Model: NVIDIA GeForce RTX 3070 Ti Laptop GPU
      Type: GPU
      Bus: PCIe
      Slot: Slot-1
      PCIe Lane Width: x8
      VRAM (Total): 8 GB
      Vendor: NVIDIA (0x10de)
      Device ID: 0x24a0
      Revision ID: 0x00a1
      Metal Support: Metal 4
      Displays:
        Display:
          Resolution: 3456 x 1944
          UI Looks like: 1728 x 972 @ 120.00Hz
          Framebuffer Depth: 24-Bit Color (ARGB8888)
          Main Display: Yes
          Mirror: Off
          Online: Yes
          Automatically Adjust Brightness: No
          Connection Type: Internal
```

</details>

<details><summary>virtual.log</summary>

```text
   Compiling exd-core v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-core)
   Compiling exd-ui v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-ui)
   Compiling exd-store v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-store)
   Compiling exd-privacy v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-privacy)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 3.39s
warning: the following packages contain code that will be rejected by a future version of Rust: block v0.1.6
note: to see what the problems were, use the option `--future-incompat-report`, or run `cargo report future-incompatibilities --id 1`
     Running unittests src/lib.rs (target/debug/build/exd-ui/e96f6012c845fc45/out/exd_ui-e96f6012c845fc45)

running 1 test
10000 history and 10000 dialog rows each produced fewer than 20 cells per window
test virtual_list::tests::ten_thousand_rows_only_construct_visible_and_overscan ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s
```

</details>

<details><summary>release.log</summary>

```text
   Compiling exd-core v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-core)
   Compiling exd-ui v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-ui)
   Compiling exd-desktop v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/apps/exd-desktop)
   Compiling exd-store v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-store)
   Compiling exd-tgws v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-tgws)
   Compiling exd-privacy v0.1.0 (/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/crates/exd-privacy)
    Finished `release` profile [optimized] target(s) in 47.72s
warning: the following packages contain code that will be rejected by a future version of Rust: block v0.1.6
note: to see what the problems were, use the option `--future-incompat-report`, or run `cargo report future-incompatibilities --id 1`
```

</details>

<details><summary>check-gpu.log</summary>

```text
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
check-gpu backend=Metal adapter="NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))" vendor=0x0000 device=0x0000 type=DiscreteGpu
nvk: command-pool chunks carved from shared slabs (NVK_CMDMEM_SLAB_KB=1024, 16 chunks per slab, spare 4, keep 1, idle 5000 ms)
nvk: command-pool chunk recycler off (NVK_CMDMEM_RECYCLE=0, NVK_CMDMEM_LIVE_MAX=512)
Dual-Kawase Downsample Pass executed
Dual-Kawase Upsample Pass executed with rounded mask and tint
blur pixels=128x128 input_variance=11554.489 output_variance=266.902 corners_preserved=true validation_errors=0
```

</details>

<details><summary>gpu-bench.log</summary>

```text
font role=sans family="System Font" sample='A' available=true
font role=mono family=".SF NS Mono" sample='0' available=true
font role=cjk family="Hiragino Sans GB" sample='中' available=true
font role=symbols family=".CJK Symbols Fallback HK" sample='-' available=true
font role=emoji family="Apple Color Emoji" sample='😀' available=true
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
nvk: command-pool chunks carved from shared slabs (NVK_CMDMEM_SLAB_KB=1024, 16 chunks per slab, spare 4, keep 1, idle 5000 ms)
nvk: command-pool chunk recycler off (NVK_CMDMEM_RECYCLE=0, NVK_CMDMEM_LIVE_MAX=512)
window backend=Metal adapter="NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))" vendor=0x0000 device=0x0000 type=DiscreteGpu
gpu_blur=false window=3456x1944 scale=2.00 frames=476 window_s=4.000 first_to_last_s=3.994 fps=119.00 p50_ms=8.334 p95_ms=8.588 visible_items=19 validation_errors=0
gpu_blur=true window=3456x1944 scale=2.00 frames=478 window_s=4.000 first_to_last_s=3.986 fps=119.50 p50_ms=8.336 p95_ms=8.610 visible_items=19 validation_errors=0
```

</details>

<details><summary>idle-prelogin.log</summary>

```text
command ['target/release/exd-desktop', '--idle-check', '--exit-after', '15'] isolated_data_dir=true
pid 97954
on_screen_window_id 11900
pid rss_KiB process_cpu_time ps_pcpu
97954 125304   0:00.68   0.2
97954 125304   0:00.68   0.0
97954 124920   0:00.68   0.0
97954 124888   0:00.68   0.0
97954 107376   0:00.68   0.0
97954 100992   0:00.69   0.0
97954 101032   0:00.69   0.0
97954 100744   0:00.69   0.0
97954 100620   0:00.69   0.0
idle mode=prelogin elapsed_s=8.001 max_rss_kib=125304 median_rss_kib=107376 rss_mib=122.37 avg_cpu_pct=0.125 process_exit=0
```

</details>

<details><summary>idle-fixture.log</summary>

```text
command ['target/release/exd-desktop', '--ui-fixture', '--exit-after', '15'] isolated_data_dir=true
pid 98084
on_screen_window_id 11921
pid rss_KiB process_cpu_time ps_pcpu
98084 133292   0:00.58   0.1
98084 133292   0:00.58   0.0
98084 133292   0:00.58   0.0
98084 133204   0:00.58   0.0
98084 133204   0:00.58   0.0
98084 133204   0:00.58   0.0
98084 133204   0:00.58   0.0
98084 133204   0:00.58   0.0
98084 133204   0:00.58   0.0
idle mode=fixture elapsed_s=8.004 max_rss_kib=133292 median_rss_kib=133204 rss_mib=130.17 avg_cpu_pct=0.000 process_exit=0
```

</details>

<details><summary>size.log</summary>

```text
-rwxr-xr-x 1 kuse staff 16M Dec 18 07:36 target/release/exd-desktop
```

</details>

<details><summary>dylibs.log</summary>

```text
target/release/exd-desktop:
	/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices (compatibility version 1.0.0, current version 66.0.0)
	/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics (compatibility version 64.0.0, current version 1965.5.1)
	/System/Library/Frameworks/CoreVideo.framework/Versions/A/CoreVideo (compatibility version 1.2.0, current version 734.4.0)
	/System/Library/Frameworks/Carbon.framework/Versions/A/Carbon (compatibility version 2.0.0, current version 170.0.0)
	/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit (compatibility version 45.0.0, current version 2685.60.104)
	/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation (compatibility version 300.0.0, current version 5026.5.4)
	/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1356.0.0)
	/usr/lib/libobjc.A.dylib (compatibility version 1.0.0, current version 228.0.0)
	/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation (compatibility version 150.0.0, current version 5026.5.4)
	/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore (compatibility version 1.2.0, current version 1195.14.4)
	/System/Library/Frameworks/Metal.framework/Versions/A/Metal (compatibility version 1.0.0, current version 373.2.0)
	@rpath/libtdjson.dylib (compatibility version 1.8.72, current version 0.0.0)
	/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)
	/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices (compatibility version 1.0.0, current version 1226.0.0)
```

</details>

<details><summary>check-tdlib.log</summary>

```text
client=1 updateOption(version)=1.8.72 authorizationStateWaitTdlibParameters → authorizationStateClosed
```

</details>

<details><summary>smoke.log</summary>

```text
account=2 native_client=2 addProxy accepted 127.0.0.1:62930 (disabled)
account=1 native_client=1 addProxy accepted 127.0.0.1:62929 (disabled)
account=2 native_client=2 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
account=1 native_client=1 version=1.8.72 WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked
client=1 authorizationStateClosed
client=2 authorizationStateClosed
dry-smoke ok accounts=2 tgws=true
```

</details>

<details><summary>visual-capture-final.log</summary>

```text
home: command=['target/release/exd-desktop', '--ui-fixture', '--scene', 'home', '--exit-after', '7'] pid=98590 window_id=12043 capture_exit=0 app_exit=0 png_bytes=236032
chat: command=['target/release/exd-desktop', '--ui-fixture', '--scene', 'chat', '--exit-after', '7'] pid=98670 window_id=12067 capture_exit=0 app_exit=0 png_bytes=460455
settings: command=['target/release/exd-desktop', '--ui-fixture', '--scene', 'settings', '--exit-after', '7'] pid=98747 window_id=12086 capture_exit=0 app_exit=0 png_bytes=331800
appearance: command=['target/release/exd-desktop', '--ui-fixture', '--scene', 'appearance', '--exit-after', '7'] pid=98822 window_id=12103 capture_exit=0 app_exit=0 png_bytes=278194
privacy: command=['target/release/exd-desktop', '--ui-fixture', '--scene', 'privacy', '--exit-after', '7'] pid=98863 window_id=12120 capture_exit=0 app_exit=0 png_bytes=317560
```

</details>

<details><summary>tgws-rss.log 退出码和 RSS</summary>

```text
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3674112  maximum resident set size
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3665920  maximum resident set size
mode=dd tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3731456  maximum resident set size
mode=dd RSS bytes [3674112, 3665920, 3731456], limit 5242880
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3661824  maximum resident set size
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3624960  maximum resident set size
mode=ee tag=dd dc=2 frames=32 upload=2031808 download=2031808 byte_equal=true
exit=Some(0)
             3657728  maximum resident set size
mode=ee RSS bytes [3661824, 3624960, 3657728], limit 5242880
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.49s
```

</details>

<details><summary>IME 运行时输出</summary>

```text
font role=sans family="System Font" sample='A' available=true
font role=mono family=".SF NS Mono" sample='0' available=true
font role=cjk family="Hiragino Sans GB" sample='中' available=true
font role=symbols family=".CJK Symbols Fallback HK" sample='-' available=true
font role=emoji family="Apple Color Emoji" sample='😀' available=true
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
nvk: command-pool chunks carved from shared slabs (NVK_CMDMEM_SLAB_KB=1024, 16 chunks per slab, spare 4, keep 1, idle 5000 ms)
nvk: command-pool chunk recycler off (NVK_CMDMEM_RECYCLE=0, NVK_CMDMEM_LIVE_MAX=512)
window backend=Metal adapter="NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))" vendor=0x0000 device=0x0000 type=DiscreteGpu
2026-12-18 07:39:25.262 exd-desktop[99342:6083452] error messaging the mach port for IMKCFRunLoopWakeUpReliable
fixture ime_preedit=true
fixture ime_preedit=false
window_last size=2560x1640 scale=2.00 presents=17 validation_errors=0
```

</details>

<details><summary>pixel-samples.log</summary>

```text
nav            xy=(12, 1120) rgb=(32, 32, 32) expected=#202020
conversations  xy=(160, 1120) rgb=(42, 42, 42) expected=#2A2A2A
canvas         xy=(800, 1120) rgb=(32, 32, 32) expected=#202020
unread_card    xy=(1500, 500) rgb=(53, 53, 53) expected=#353535
search         xy=(550, 126) rgb=(61, 61, 61) expected=#3D3D3D
modal          xy=(900, 250) rgb=(42, 42, 42) expected=#2A2A2A
modal_cards    xy=(1240, 846) rgb=(53, 53, 53) expected=#353535
home bands at pixel y=1120 [(0, 132, (32, 32, 32)), (132, 134, (36, 36, 36)), (134, 694, (42, 42, 42)), (694, 696, (36, 36, 36)), (696, 2560, (32, 32, 32))]
66px nav + 1px divider + 280px dialogs + 1px divider at 2x
centered modal width=392px, all images=2560x1704
```

</details>

<details><summary>interaction-appearance.log</summary>

```text
start ['target/release/exd-desktop', '--ui-fixture', '--scene', 'home', '--exit-after', '22'] pid=98938 isolated_temp=true
fixture-input ('click', 34, 57) exit=0
screenshot interaction-drawer window_id=12137 exit=0
fixture-input ('click', 87, 438) exit=0
screenshot interaction-settings window_id=12137 exit=0
fixture-input ('click', 550, 385) exit=0
screenshot interaction-appearance-before window_id=12137 exit=0
fixture-input ('click', 476, 446) exit=0
screenshot interaction-appearance-after window_id=12137 exit=0
persisted avatar_radius=1 bubble_radius=16
fixture-input ('click', 380, 415) exit=0
screenshot interaction-settings-dismissed window_id=12137 exit=0
fixture process_exit=0
```

</details>

<details><summary>interaction-search.log</summary>

```text
start ['target/release/exd-desktop', '--ui-fixture', '--scene', 'home', '--exit-after', '22'] pid=99618 isolated_temp=true
fixture-input ('click', 34, 57) exit=0
fixture-input ('click', 87, 438) exit=0
fixture-input ('click', 547, 329) exit=0
fixture-input ('type', 'GPU') exit=0
screenshot interaction-settings-search window_id=12206 exit=0
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
nvk: command-pool chunks carved from shared slabs (NVK_CMDMEM_SLAB_KB=1024, 16 chunks per slab, spare 4, keep 1, idle 5000 ms)
nvk: command-pool chunk recycler off (NVK_CMDMEM_RECYCLE=0, NVK_CMDMEM_LIVE_MAX=512)
target/phase3/visual/interaction-settings-search.png
0.031,0.020 •
0.026,0.069 三
0.127,0.021 exDesktop•本地测试数据
0.076,0.070 Q
0.102,0.070 搜索
0.025,0.132 日
0.025,0.194 Jo
0.083,0.210 亡
0.156,0.126 exDesktop•渲染工..
0.248,0.124 06:59
0.183,0.146 已删除的测试消息。仅保留在本机。不
0.156,0.190 exDesktop•开发与⋯..
0.160,0.212 **本机验证**已更新+*both
0.125,0.228 modes*。
0.248,0.191 06:59
0.367,0.144 个
0.437,0.144 exDesktop 设置
0.632,0.144 ×
0.371,0.207 Q
0.399,0.207 GPU
0.365,0.255 外观
0.392,0.303 GPU 毛玻璃
0.423,0.343 启用 Material Design 3 样式，
0.555,0.344 显示圆角卡片、浮动顶栏与输入栏。
0.668,0.265 口
0.654,0.321 1
0.661,0.352 隄及
0.344,0.419 拍
0.382,0.936 exDesktop-rs 0.1.0
0.767,0.527 AI 聊天
0.786,0.551 提问或起草文本。

fixture process_exit=0
```

</details>

<details><summary>interaction-ime.log</summary>

```text
start ['target/release/exd-desktop', '--ui-fixture', '--scene', 'chat', '--exit-after', '22'] pid=99342 isolated_temp=true
fixture-input ('click', 490, 823) exit=0
fixture-input ('pinyin',) exit=0
screenshot interaction-ime-preedit window_id=12185 exit=0
fixture-input ('commit',) exit=0
screenshot interaction-ime-commit window_id=12185 exit=0
fixture process_exit=0
```

</details>

<details><summary>interaction-theme-streamer.log</summary>

```text
start ['target/release/exd-desktop', '--ui-fixture', '--scene', 'home', '--exit-after', '22'] pid=99901 isolated_temp=true
fixture-input ('click', 34, 57) exit=0
fixture-input ('click', 90, 550) exit=0
fixture-input ('click', 330, 745) exit=0
screenshot interaction-light window_id=12229 exit=0
night mode disabled and light theme saved
fixture-input ('streamer',) exit=0
screenshot interaction-streamer window_id=12229 exit=0
Command-Shift-S was delivered and streamer mode saved
fixture process_exit=0
```

</details>
