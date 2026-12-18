# Phase 4 验收报告：媒体解码、有界缓存与零拷贝视频管线

## 1. 状态与基线

- 分支：`feat/rust-rewrite`
- Phase 3 已验收基线：`5ead89822e5c654bf9342bc2492818ed9d1ab086`
- 本阶段代码提交：
  - `ee4a063` `feat(media): add bounded caches and native macOS hardware pipeline`
  - `e1cb262` `feat(ui): integrate media bubbles, lightbox and native playback`
- 本报告单独作为文档提交。
- 实测环境：macOS 26.7.3（25G342），x86_64，NVIDIA GeForce RTX 3070 Ti Laptop GPU（NVMTL，Metal 4），3456×1944 @ 120 Hz，macOS SDK 26.5，`rustc 1.100.1`、`cargo 1.100.1`。
- 系统 `ffmpeg 9.1` 仅在 `target/phase4/generated/` 生成运行时测试夹具时作为 CLI 调用，生产二进制没有链接 FFmpeg。
- 为满足 `rasterlottie 0.3.0` 的最低编译器要求，workspace 的 `rust-version` 调整为 `1.92`。

## 2. 实现内容

### 2.1 `exd-media`

- **RAM 精确字节 LRU**：`MediaCache<K, V>` 按调用方给出的真实解码字节计费，支持 `get`、`insert`、`resize`、`trim_to_visible`、`trim_background`、`remove`，并统计 `MediaStats { bytes, peak, limit, evictions }`。超预算的单条数据直接拒绝，空闲淘汰按访问时钟执行。计费口径包括 RGBA8 位图实际长度、动画全部预渲染帧字节、`CVPixelBufferGetDataSize` NV12 帧字节和 Opus PCM 字节。
- **账号隔离磁盘缓存**：`DiskCache::open(&data_dir, account_id, budget)` 落到 `accounts/<account_id>/media-cache/`，目录权限 `0700`，缓存键为 SHA-256 加安全扩展名，写入走同目录临时文件、`flush`、`sync_all`、`persist`。`get` 更新访问时间，超预算按最久未访问清理。默认磁盘预算 256 MiB。
- **后台有界解码**：`DecodePool` 以 `Semaphore` 严格限制 4 个阻塞工作线程，只接受可用槽位上的任务。`ImageSource` 解码 JPEG、PNG、静态/动态 WebP、静态/动画 GIF；编码输入上限 48 MiB，显示边长上限 8192，源像素上限 1400 万，编码前预检宽高，动画限 32 帧、6 MiB 帧预算、7 秒循环。
- **TGS 管线**：`flate2` 解压上限 1 MiB，`rasterlottie 0.3.0` 渲染为固定尺寸帧（UI 侧 64..320，TGS 渲染上限 256，外观页滑块 80..240），15 fps 最多 24 帧，帧总预算 6 MiB，时长上限 7 秒，层与资源各限 128。渲染结果做 straight-alpha 还原。
- **VideoToolbox 硬解**：`native/macos.m` 用 `AVAssetReader` 读取压缩 H.264/HEVC 样本，跳过 macOS 26 的空边界样本，使用 `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder` 与 `RequireHardwareAcceleratedVideoDecoder`，验证 `UsingHardwareAcceleratedVideoDecoder == true`，拒绝软解回退。对 NVMTL 首次创建硬件解码器的惰性初始化现象做最多 3 次仅接受硬件属性的会话创建重试。输出 `420v` 或 `420f` NV12 `CVPixelBuffer`，带 Metal 兼容与 IOSurface 属性。超大尺寸（任一边 >4096 或像素 >900 万）在桥接层拒绝。
- **零拷贝 NV12 上屏**：`CVMetalTextureCacheCreateTextureFromImage` 把 Y/UV 平面绑定为 `R8Unorm`/`RG8Unorm`，通过 `wgpu::hal::api::Metal` 导入 wgpu 纹理；`media.wgsl` 在 GPU 完成 BT.601/BT.709、视频范围/全范围 YUV→RGB 转换、sRGB 线性化、圆角/圆形 SDF 遮罩、圆形进度环。Rust 侧没有逐像素 YUV→RGB 转换。
- **音频**：`Voice::decode` 用 `ogg` + `opus-decoder` 解 24 kHz Opus，处理 OpusHead/OpusTags、mapping family 0、Opus gain、pre-skip、EOS granule 裁剪，限制 240 秒和 8 MiB 源文件，提取 50 柱峰值波形。`AudioPlayer` 通过 `AVAudioPlayer`（AVFoundation/CoreAudio）播放，支持播放、暂停、seek、0.5×/1×/1.5×/2× 速率、音量，既支持解码后的语音 PCM，也支持 AAC/MP3/WAV/MP4 等常见文件。
- **显式限制接口**：`MediaKind::Sticker(StickerFormat::Webm)` 与 `StickerFormat::Webm` 已预留，解码任务返回“视频贴纸格式尚未启用”，没有假实现。

### 2.2 `exd-ui` 与 `apps/exd-desktop`

- **聊天气泡**：图片显示缩略图与清晰图、分辨率角标、下载进度；贴纸无气泡底框并按 `Appearance.sticker_size` 渲染；视频与圆视频显示海报帧、播放/暂停、时长、倍速、静音/音量、常规进度条或圆视频圆形遮罩和环形进度；语音显示播放按钮、50 柱波形、进度点击跳转、时长和倍速。滚动离开正在播放的语音时，顶栏下方出现迷你播放器。
- **灯箱**：点击图片、贴纸、视频进入居中灯箱，深色半透明遮罩，顶部提供适应窗口/放大、保存到本地、关闭。Esc 关闭。保存优先写入 `AppConfig.save_folder`，未设置时使用系统 Downloads 目录，重名时自动生成 `(1)`、`(2)` 后缀，落盘使用临时文件原子替换。
- **主播模式**：开启后清空解码资源，停止视频/语音任务，媒体区域显示中性占位遮罩，灯箱关闭，不展示真实缩略图。
- **动画与后台**：虚拟化可见窗口内最多激活 8 个动态贴纸/动画。窗口失焦或媒体压测切后台时停止计时器、清除可见帧、停止视频解码、暂停音频、裁剪 RAM 缓存并调用 `malloc_zone_pressure_relief` 归还空闲页。`MediaPipeline::trim` 每帧回收未被绘制的 GPU 纹理。
- **顶栏露边修复**：聊天浮层顶部加入 7 个逻辑像素的实心 `canvas` 遮条，压测截图对应物理行 0..13（缩放 2×）像素采样值均为 `(32, 32, 32)`，第 14 物理行才开始顶栏卡面。
- **设置**：外观页新增“贴纸大小”滑块，修改后重建虚拟化行高并通过原子配置保存。
- **后台媒体服务**：`media.rs` 独立 Tokio 任务持有 `MediaCache`、`DecodePool`、账号 `DiskCache`，通过有界命令通道和 TDLib 文件更新通道与 UI/账号 Actor 解耦。`runtime/mod.rs` 接收下载请求并投递给账号 Actor，`runtime/account.rs` 接通 `Command::DownloadFile`，把 `Event::File` 转发到媒体服务并更新进度。Live 模式与夹具模式均尊重 `EXD_DATA_DIR` 测试隔离。
- **诊断入口**：新增 `--media-fixture [--scene chat|lightbox|streamer] [--screenshot PATH] [--exit-after SECONDS]`、`--media-bench`、`--check-media-gpu`。240 条混合夹具为：95 张照片（40 个不同分辨率源循环）、23 张静态 WebP 贴纸、25 个 TGS 动态贴纸、23 个常规 H.264 视频、25 个圆视频、49 条 OGG/Opus 语音。

## 3. 强制质量门禁（VERIFIED）

在 `rust/` 目录执行 `./target/phase4/verify.sh`，退出码 `0`。原始结果：

```text
0	fmt	cargo fmt --all -- --check
0	clippy	cargo clippy --workspace --all-targets --all-features -- -D warnings
0	doc	env RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps
0	test	cargo test --workspace
0	check-media	target/release/exd-desktop --check-media-gpu
0	size	ls -lh target/release/exd-desktop
0	dylibs	otool -L target/release/exd-desktop
```

- `cargo test --workspace` 通过 43 个测试：`exd-core` 4、`exd-desktop` 2、`exd-media` 5、`exd-privacy` 7、`exd-proto` 7、`exd-store` 5、`exd-tgws` 5、`exd-ui` 8。Phase 0–3 回归全部通过，新增测试覆盖精确字节 LRU、磁盘账号隔离与键校验、图片尺寸预检、TGS gzip 膨胀炸弹、动画上限、后台清理、灯箱 Esc、主播模式、贴纸尺寸、媒体传输请求和保存文件重名处理。
- `grep -R -n "\.unwrap()\|todo!\|unimplemented!" rust/crates rust/apps --include='*.rs' | wc -l` 输出 `0`。

## 4. 硬解、GPU Shader、解码与 LRU 实测（VERIFIED）

执行 `target/release/exd-desktop --check-media-gpu`，退出码 `0`。原始输出：

```text
decode sticker.webp 162x162 frames=1 bytes=104976
decode sticker.png 162x162 frames=1 bytes=104976
decode sticker.gif 162x162 frames=2 bytes=209952
decode sticker-anim.webp 162x162 frames=2 bytes=209952
decode photo-00.jpg 162x91 frames=1 bytes=58968
decode pulse.tgs 162x162 frames=24 bytes=2519424
OGG/Opus decoded PCM samples=67200 duration=2.800 waveform_bins=50
CoreAudio voice playback start=true paused=true volume=0.0 rate=1.5 duration=2.800
CoreAudio common AAC playback opened=true duration=3.000 paused=true
RAM LRU bytes=460800 peak_bytes=460800 limit_bytes=524288 evictions=46 oldest_evicted=true
nvrm_xnu: CPU mappings share hub connections (NVRM_ONE_CONN_PER_MAP=unset, kext token maps yes)
nvrm: upload queue async copy engine: found (engine type 0xb, 3D class 0xc797)
VideoToolbox sample=wide.mp4 codec=avc1 hardware=true CVPixelBuffer=420v NV12=640x360 UV=320x180 bytes=347040 bt709=1
check-media-gpu backend=Metal adapter="NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))" vendor=0x0000 device=0x0000 type=DiscreteGpu
nvk: command-pool chunks carved from shared slabs (NVK_CMDMEM_SLAB_KB=1024, 16 chunks per slab, spare 4, keep 1, idle 5000 ms)
nvk: command-pool chunk recycler off (NVK_CMDMEM_RECYCLE=0, NVK_CMDMEM_LIVE_MAX=512)
CVMetalTextureCache imported R8Unorm and RG8Unorm; WGSL NV12 to RGB colored_pixels=12392 corner_alpha=0 validation_errors=0
VideoToolbox sample=hevc.mp4 codec=hvc1 hardware=true CVPixelBuffer=420v NV12=320x192 UV=160x96 bytes=92928 bt709=0
check-media-gpu backend=Metal adapter="NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVMTL over NVIDIA GeForce RTX 3070 Ti Laptop GPU (NVK GA104-A))" vendor=0x0000 device=0x0000 type=DiscreteGpu
CVMetalTextureCache imported R8Unorm and RG8Unorm; WGSL NV12 to RGB colored_pixels=15180 corner_alpha=0 validation_errors=0
```

要点：

- H.264 `avc1` 与 HEVC `hvc1` 均确认 `hardware=true`，实际返回 `420v` NV12 `CVPixelBuffer`。
- 两种编码均经 Y `R8Unorm` / UV `RG8Unorm` 导入与 WGSL NV12→RGB 离屏渲染，彩色像素数分别 12392、15180，圆角像素 alpha 为 0，`validation_errors=0`。
- 动态 WebP、静态 WebP、PNG、GIF、JPEG、TGS 均真实解码，TGS 24 帧总字节 2519424。
- Opus 产出 67200 个 16-bit PCM 采样（2.800 秒）、50 柱波形，AVAudioPlayer 播放/暂停成功；AAC 通用音频路径同样返回有效时长并播放/暂停成功。
- 512 KiB LRU 高压插入 48 张图片后 `bytes=460800`、`peak_bytes=460800`、`limit_bytes=524288`、`evictions=46`，最老项被淘汰、最近项命中。

## 5. Release 240 条混合媒体压测（VERIFIED）

执行 `python3 rust/target/phase4/run_bench.py`，脚本调用 `target/release/exd-desktop --media-bench` 并为真实进程采样 RSS 与累计 CPU 时间。脚本退出码 `0`，应用退出码 `0`，采样 88 次。原始结果：

```text
command=['/Users/kuse/.gemini/antigravity/scratch/exDesktop/rust/target/release/exd-desktop', '--media-bench'] exit=0 samples=88
media_bench release_memory rss_mib=102.32
media_bench messages=240 peak_rss_mib=191.85 rss_before_bg_mib=184.27 rss_after_bg_mib=102.22 rss_drop_mib=82.05 cache_peak_bytes=67080210 cache_limit_bytes=67108864 cache_bytes=0 cache_evictions=90 disk_bytes=1281529 active_video=0 active_audio=false video_frames=true voice_decoded=true background_cpu_pct=0.266
window_last size=2560x1640 scale=2.00 presents=218 validation_errors=0
sampler max_rss_mib=185.43 final_exit=0 bounds_ok=True
```

`target/phase4/media-bench-release-samples.log` 尾部原始采样：

```text
18.299 104680 5.340 3.891
18.556 104680 5.340 0.000
18.816 104680 5.340 0.000
19.074 104680 5.340 0.000
19.333 104680 5.340 0.000
19.590 104680 5.340 0.000
19.848 104676 5.340 0.000
20.106 104676 5.340 0.000
20.364 104676 5.340 0.000
20.622 104676 5.340 0.000
20.880 104676 5.340 0.000
21.139 104676 5.340 0.000
21.393 104676 5.340 0.000
21.651 104676 5.340 0.000
21.909 104676 5.340 0.000
22.169 104676 5.340 0.000
22.428 104760 5.380 15.444
```

说明：`22.428` 行处于进程退出清理瞬间，不属于后台稳态窗口。稳定区间约 18.3–21.9 秒内累计 CPU 保持 `5.340s` 不变，程序内置 `getrusage` 后台窗口统计为 `background_cpu_pct=0.266`。

| 指标 | 红线 | 实测 | 判定 |
| --- | --- | --- | --- |
| Release 浏览峰值 RSS | ≤ 280 MiB | 191.85 MiB（外部采样峰值 185.43 MiB） | VERIFIED |
| RAM 缓存峰值 | ≤ 配置上限 67108864 B | 67080210 B，90 次淘汰 | VERIFIED |
| 后台缓存字节 | 应回落 | 0 B | VERIFIED |
| 切后台 RSS 回落 | 应有可观测回落 | 184.27 → 102.22 MiB，回落 82.05 MiB | VERIFIED |
| 后台稳态 CPU | < 1% | 0.266% | VERIFIED |
| GPU 验证错误 | 0 | `validation_errors=0` | VERIFIED |
| 压测实际解码 | 视频帧与语音 | `video_frames=true`、`voice_decoded=true` | VERIFIED |

## 6. 视觉、顶栏修复与保存端到端（VERIFIED）

在忽略目录 `rust/target/phase4/visual/` 保存真实 Release 窗口帧缓冲截图，均为 2560×1640、缩放 2×，退出码 `0`，`validation_errors=0`：

1. `rust/target/phase4/visual/chat.png`：照片（480×270 角标）、无底框 TGS 笑脸贴纸、圆形视频遮罩与环形进度/静音按钮、50 柱语音波形与倍速控件。顶栏上方物理像素行 0..13 为实心画布色 `(32, 32, 32)`，第 14 行开始顶栏卡面，4px 露边问题已消除。
2. `rust/target/phase4/visual/lightbox.png`：高清照片灯箱、深色幕布、放大/保存到本地/关闭控件。
3. `rust/target/phase4/visual/streamer.png`：主播模式下所有媒体显示遮罩占位，真实缩略图与波形不出现，灯箱关闭。

真实窗口点击保存的端到端验证见 `target/phase4/e2e-save-evidence.txt`。测试以自定义 `save_folder` 启动 Release 灯箱，使用系统事件点击“保存到本地”两次：

```text
click[0] exit=0
click[1] exit=0
saved_files [('photo-00 (1).jpg', 9153), ('photo-00.jpg', 9153)]
contents_match[photo-00 (1).jpg]=True
contents_match[photo-00.jpg]=True
app_exit=0
```

## 7. 二进制体量与动态依赖（VERIFIED）

在 `rust/` 目录执行 `ls -lh target/release/exd-desktop` 与 `otool -L target/release/exd-desktop`：

```text
-rwxr-xr-x 1 kuse staff 18M Dec 18 10:09 target/release/exd-desktop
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
	/System/Library/Frameworks/AVFoundation.framework/Versions/A/AVFoundation (compatibility version 1.0.0, current version 2.0.0)
	/System/Library/Frameworks/VideoToolbox.framework/Versions/A/VideoToolbox (compatibility version 1.0.0, current version 3320.8.5)
	/System/Library/Frameworks/CoreMedia.framework/Versions/A/CoreMedia (compatibility version 1.0.0, current version 3320.8.5)
	/System/Library/Frameworks/AudioToolbox.framework/Versions/A/AudioToolbox (compatibility version 1.0.0, current version 1000.0.0)
	/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio (compatibility version 1.0.0, current version 1.0.0)
	/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)
	/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices (compatibility version 1.0.0, current version 1226.0.0)
```

- 二进制 18 MiB，低于 80 MiB 红线。
- 动态依赖仅包含 macOS 系统框架与 Phase 2 已有的 `@rpath/libtdjson.dylib`，没有 FFmpeg 动态库、CPython、Qt 或 WebView。
- 夹具生成物、截图、日志、采样脚本均位于被忽略的 `rust/target/phase4/`，未进入 Git。

## 8. UNRESOLVED 与边界说明

以下项目保留为 `UNRESOLVED`，不计入已验收结论：

1. **WebM/VP9 alpha 贴纸**：接口与格式枚举已预留，解码分支明确返回“视频贴纸格式尚未启用”，本阶段没有实装 Matroska 解复用与 VP9 alpha 合成。
2. **真实 Telegram 账号远端媒体下载端到端验证**：`Command::DownloadFile`、`Event::File`、进度回传、账号隔离磁盘缓存和缩略图优先的 UI 流程已接线并通过本地媒体夹具与单元测试，但未在真实登录账号与公网 Telegram 环境执行完整下载/断线重试验收。
3. **复杂 TGS 资产覆盖**：已实测 gzip Lottie 24 帧图形动画与预算限制，位图内嵌资源、表达式等完整 Lottie 特性未做全量样本测试。
4. **非 Opus 独立音频消息的 UI 波形**：底层 `AudioPlayer::open` 已验证 AAC 轨真实打开与播放暂停，Telegram 语音 OGG/Opus 的波形与倍速已验证；MP3/M4A 等独立音频文档消息在聊天气泡中的波形提取未单独做端到端测试。
5. **物理扬声器输出录音**：原生播放器启动/暂停/倍速/时长与 PCM 解码已实测，未通过麦克风录音校验物理声学输出。

## 9. 停止节点

Phase 4 已完成实现、质量门禁、真实硬解与 GPU 验证、Release 压测、视觉截图和二进制依赖审计。当前停留在 Phase 4 验收节点，等待主脑独立复审，未进入 Phase 5。
