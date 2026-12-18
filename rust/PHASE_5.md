# Phase 5 工程交接与验收记录

2026-12-18，macOS 26.7.3（25G342），Intel x86_64，NVMTL Metal，Rust 1.100.1。

**状态为 Phase 5 闭环，等待主脑终审。** 实现基线为 `feat/rust-rewrite` 的 Phase 4 提交 `3b3e341027cce88de03b18267625eb282e4a6f82`。Phase 6 留待终审放行。

## 接续实现

- 安装复用已静态审查的清单和 Lua 源码。引擎先校验全部权限范围，随后用同一笔 SQLite 事务写入插件、权限和安装审计。已安装插件的批量授权也整体提交。回归测试从大写扩展名 `.LUA` 导入，检查无效域名对数据库、内存目录和审计记录的影响，并以合法授权重试安装成功。
- 本地通知在同一笔事务中消耗 `AllowOnce` 并记录放行。插件被 Lua 配额中止时，禁用状态、错误次数和脱敏错误审计一起写入。审计页的「错误」筛选可查询这些记录。
- 插件工作线程对已过期的发送准备和菜单执行检查会话修订号。发送许可绑定账号、聊天和完整正文，单次消费。实际聊天夹具与正式运行时复用发送前钩子处理。
- 在实际 Release 夹具中补充自定义短语和主播模式场景，供同一组聊天内容前后对照。

## 宿主执行闭环

Lua 同步返回请求。串行引擎先校验插件声明、作用域、会话、授权和敏感数据，随后在 Lua VM 之外调度 `HostAdapter`。每次允许的外部请求在执行前有一条持久化调度记录。一次性授权在同一 SQLite 事务中从 `allow_once` 更新为 `deny` 并记录领取，执行结束后另记实际结果。若已发出请求后发生超时，记录仍能反映已调度的尝试。禁用插件、明确撤销授权和切换账号或聊天会撤销对应待处理请求。

`exd.request(permission, target, payload)` 的第三个返回值是请求 ID，前两个返回值仍表示待宿主审核。已调度请求可通过 `on_host_result(request_id, outcome)` 接收带配额的结构化结果。在读取文件、HTTPS 响应和剪贴板读结果进入 Lua 前执行大小与 DLP 检查，回投钩子不能再发起宿主操作。宿主调用只接收来自活动账号和聊天中用户发送或点选菜单的上下文。

| 能力 | 执行与边界 |
| --- | --- |
| Files | 已授权根内逐段用描述符相对打开，拒绝符号链接和非常规入口。macOS 用打开描述符的路径再次核对目录和受保护应用数据。读写限 256 KiB，写入同目录临时文件后原子替换。 |
| Network | 复用 `tokio-rustls` 和 `webpki-roots`，逐一检查所有解析地址后直连获准 IP，保留目标域名 SNI 和证书校验。GET／POST 最长 9 秒，响应限 256 KiB，URL、请求头和正文均经过 DLP。凭据请求头拒绝发送，任何重定向响应都会结束请求。 |
| Clipboard | 桌面窗口通过现有 macOS 剪贴板后端读写，写入前和返回读取内容前均检查 DLP。诊断和夹具使用隔离的进程内剪贴板。 |
| OpenLink | 复用 HTTPS 目标校验和现有钓鱼检查。合法链接进入现有窗口确认弹层，用户确认后才允许既有路径打开。 |
| SendMessage／EditDeleteMessage | 通过活动账号的会话与 `PrivacyLayer` 下发 TDLib 命令。编辑和删除限于用户选中的已发送出站消息，删除仅对当前账号生效。 |

脚本参数使用文本。文件读取用 `["read"]`，覆盖写入用 `["write", text]`。网络用 `["GET", ...headers]` 或 `["POST", body, ...headers]`，请求头为 `Name: value`。剪贴板目标为 `"clipboard"`。发送目标为 `"current"`，编辑和删除目标分别为 `"edit"` 和 `"delete"`。

实现参考 [rustix 的 openat 接口](https://docs.rs/rustix/latest/rustix/fs/fn.openat.html) 和 [HTTP/1.1 消息边界](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3)。

## VERIFIED 工作区与 Release 门禁

以下命令从 `rust/` 执行。原始输出及退出码见 `target/phase5/gates.tsv` 和 `target/phase5/gate-*.log`。

| 验证 | 命令 | 退出码 |
| --- | --- | ---: |
| 集成编译 | `cargo check --workspace --all-targets` | 0 |
| 格式 | `cargo fmt --all -- --check` | 0 |
| Clippy | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 |
| Rustdoc | `RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps` | 0 |
| 工作区测试 | `cargo test --workspace` | 0 |
| SQLite 跨版本迁移 | `cargo test -p exd-store --test migration -- --nocapture` | 0 |
| 禁用占位写法 | `rg` 扫描 Rust 源码中的 `.unwrap()`、`todo!()`、`unimplemented!()`，正则及命令见 `gates.tsv` | 1，无匹配 |
| Release | `cargo build --locked --release -p exd-desktop` | 0 |
| 插件诊断 | `target/release/exd-desktop --check-plugins` | 0 |
| TDLib 回归 | `target/release/exd-desktop --check-tdlib` | 0 |
| Metal／媒体回归 | `target/release/exd-desktop --check-media-gpu` | 0 |
| 旧聊天夹具启动与退出 | `target/release/exd-desktop --ui-fixture --scene chat --exit-after 5` | 0 |
| 旧媒体夹具启动与退出 | `target/release/exd-desktop --media-fixture --scene chat --exit-after 9` | 0 |

工作区 56 项测试通过，包含 Phase 0–4 的 43 项既有测试。迁移测试从由原始 SQL 创建的 v2 文件开始，覆盖已有归档、编辑历史、删除标记、FTS5、隐藏话题、雷达和预设，并验证新增插件、权限和审计表。`Telegram/`、`docs/`、`v1.sql` 和 `v2.sql` 的 Git 差异为空。旧 SQL 的 SHA-256 如下。

```text
9c7f71131bf3a8368c671e7210d2acd46cff32bc78bf2cc5d6b4f7dcb675e978  v1.sql
4fabd75312c8e216e792bec94306a4154b359af772d502789b9bd510b6b7ab80  v2.sql
```

闭环 Release 主程序为 `20,731,392` 字节（19.77 MiB，门限 25 MiB）。`otool -L` 核验通过，依赖为系统库和 `@rpath/libtdjson.dylib`，符合本阶段禁止动态依赖清单。Release SHA-256 为 `07f193e85841e9fe01f25bcfd3b9816ef3b462cc2d49a7195c9ec8447a15aacf`。工具链仍报告既有的 `block 0.1.6` 未来兼容警告。

闭环 Release 的旧聊天和媒体夹具均达到 Metal 窗口，退出日志中的 `validation_errors=0`。TDLib 回归确认实际加载版本 `1.8.72` 后关闭，媒体诊断实际通过 H.264、HEVC 硬解、Metal NV12 和 CoreAudio 路径。退出码和输出见 `target/phase5/host-regression.tsv` 和对应 `host-regression-*.log`。

## VERIFIED Lua 配额、静态审查和审计样本

通过 `--check-plugins` 在临时 SQLite 中执行两种内置插件和隔离策略样本。诊断在授权策略后实际执行文件 I/O、临时 CA 签发的回环 TLS、内存剪贴板、链接确认交付和隔离会话存档。以下为 `target/phase5/gate-check-plugins.log` 的输出。

```text
VERIFIED builtins: input_transform, before_send, command, message_decorate, message_menu
VERIFIED static guard and restricted Lua globals
VERIFIED AllowOnce local notice consumed and persisted
VERIFIED host policy: Files blocked file_boundary count=2
VERIFIED host policy: Network denied permission_required count=1
VERIFIED host policy: Network blocked network_destination count=1
VERIFIED host policy: Network blocked_secret payload_redacted count=6
VERIFIED host policy: SendMessage blocked_secret payload_redacted count=1
VERIFIED host policy: ClipboardWrite blocked_secret payload_redacted count=1
VERIFIED host policy: Files blocked_secret payload_redacted count=1
VERIFIED host policy: OpenLink blocked_secret payload_redacted count=1
VERIFIED SQLite audit payload redaction
VERIFIED Lua restricted-api quota: script_error
VERIFIED Lua instruction quota: execution_limit
VERIFIED Lua memory quota: memory_limit
VERIFIED authorized Files: write/read callback, symbolic links and traversal denied, content DLP both directions
VERIFIED authorized Network: verified loopback TLS GET/POST, callback, certificate name mismatch and undeclared/local/redirect targets denied, URL/header/body DLP
VERIFIED authorized Clipboard: isolated memory write/read, sensitive input/output denied
VERIFIED authorized OpenLink: only the inspected HTTPS link entered the confirmation interface
VERIFIED authorized Session: send/edit/delete reached the isolated archive, repeated AllowOnce denied
VERIFIED authorized host outcomes and redacted audit persisted: 53 records
VERIFIED custom snippet persisted after reopen
VERIFIED SQLite v3 audit persisted after reopen
```

## VERIFIED Metal 窗口与本地发送链路

`target/phase5/verify_visual.py` 逐次启动独立 Release 进程。`plugins`、`audit`、`chat` 和 `streamer` 四个场景均退出 `0`，每张为 2560×1640 渲染帧。已对照 `docs/screenshots/screen-8.webp` 检查居中 880 点插件中心、左栏与右侧卡片分区、搜索排序入口、审计列表和中文深色样式。截图位于 `target/phase5/visual/`，该目录由 Git 忽略。

| 截图 | 观察 |
| --- | --- |
| `plugins.png` | 两个内置插件已启用，已置顶和其他分组可见 |
| `audit.png` | 静态拒绝与聊天钩子放行来自隔离 SQLite 实际审计行 |
| `chat-plugins.png` | 字数徽标、`12*(3+4) = 84`、快捷短语和自定义短语可见 |
| `chat-streamer.png` | 同一组本地聊天在主播模式下遮罩，字数徽标隐藏 |

宿主补齐前的复审基线使用对应 Release 的 `--plugin-fixture --scene chat --exit-after 25`，引擎和两个内置插件均启用。用 `/bin/ps -p PID -o rss=,time=` 约每 0.5 秒采样，从启动后第 5–23 秒取 36 个样本。基线有效区间为 17.757 秒，RSS 峰值 **83.773 MiB**，平均 CPU **0.056%**，满足 150 MiB／1% 门限。样本、计算输出和步骤见 `target/phase5/idle-samples.tsv`、`verify-visual.log` 和 `verify_visual.py`。

闭环 Release 用相同方法复测，36 个样本覆盖 17.771 秒，RSS 峰值 **84.520 MiB**，平均 CPU **0.056%**。插件中心和聊天冒烟均通过，聊天截图与复审基线的 PNG SHA-256 一致。输出见 `target/phase5/host-visual.log`、`host-idle-samples.tsv`、`visual/host-plugins.png` 和 `visual/host-chat-plugins.png`。

实际窗口操作用原有的本机 UI 输入工具完成，原始日志为 `target/phase5/verify-interaction.log`。点击发送后查验夹具数据库中的新增消息，开启主播模式后再次发送并同时查验配置和存档。最初两次因未激活窗口和错误的标题栏坐标中断，分别保存在 `interaction-first-attempt.log`、`interaction-second-attempt.log`。

```text
sqlite account=1 chat=-430 message=8 body='31*(2+5) = 217'
sqlite account=1 chat=-430 message=9 body='¯\\_(ツ)_/¯'
sqlite account=1 chat=-430 message=10 body='/shrug'
app_exit=0
```

主页「exDesktop 目录」、汉堡菜单「插件」、设置弹窗「插件」均实际进入同一插件中心。入口记录见 `catalog-second-attempt.log`；另存 `catalog-entry-home.png`、`catalog-entry-hamburger.png`。复审基线的 Release 操作中，「硬拦截」筛选只留下被静态审查拒绝的样本。确认风险前配置保持 `Maximum`，确认后写入 `Optimal`，随后切回 `Maximum` 并查验配置文件。用大写 `.LUA` 导入本地样本，经审查后写入已启用插件和三条拒绝授权记录，其中两条 HTTPS 域名单独存储。原始记录见 `verify-catalog-controls.log`，相应截图为 `catalog-audit-blocked.png`、`catalog-confirm-level.png`、`catalog-review.png` 和 `catalog-imported.png`。早期尝试中遇到窗口激活和点击定位问题，日志保存在 `catalog-*-attempt.log`。截图和夹具数据库存放在 Git 忽略目录或临时目录。

## 验收范围与复审节点

- 宿主对抗验证使用合成敏感样本与受控本地端点。诊断逐条比较重开的 SQLite 审计，并在回投前确认被拦截的读取结果只含脱敏状态。生产 HTTPS 构造使用公共信任根和公共地址策略，回环和诊断 CA 参数仅由内部诊断入口持有。
- Telegram 副作用验收在隔离桌面会话夹具内完成。普通 Release 窗口验证使用临时账号数据和 SQLite，正式连接的 Telegram 账户与系统剪贴板留给本机用户。本阶段所有运行产物保存在被忽略的 `target/phase5/`。
- 主脑已在宿主执行补齐前独立通过四张主题截图与原版的对齐评审。闭环后进行同版 Release 的插件中心和聊天冒烟复核。提交推送后停在 Phase 5，等待主脑终审。
