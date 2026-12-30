<div align="center">

# PhoneLink

**把安卓手机变成电脑摄像头 / 麦克风**

Windows 原生客户端（Rust）+ Android 采集端 · 局域网直连 · 免驱动安装

![platform](https://img.shields.io/badge/platform-Windows%20%2B%20Android-0078d4)
![license](https://img.shields.io/badge/license-MIT-blue)
![version](https://img.shields.io/badge/version-1.2.6-8ea8db)

</div>

---

## 这是什么

PhoneLink 让你的安卓手机变成电脑上的**虚拟摄像头**和**麦克风**。

在电脑任何支持摄像头的软件里（会议、直播、录像、游戏串流）直接选 "PhoneLink"，画面和声音就来自你手机的后置摄像头。手机和电脑在同一局域网内直接通信，不经过任何云端服务器。

| 端 | 技术栈 | 说明 |
|---|---|---|
| **PC 客户端** | Rust + 纯 Win32 API | 无需重写任何 GUI 框架，直接调用系统 API 绘制 |
| **Android 采集端** | Java + JNI (Rust 引擎) | Camera2 采集画面，硬件编码后经 TCP 推送 |
| **原生引擎** | Rust (cdylib) | 音视频处理、JPEG 编解码，走 JNI 暴露给 Java 层 |

---

## 核心特性

- **1080p 实时投屏**，可调分辨率与码率
- **音频透传**，手机麦克风直接作为电脑麦克风
- **USB / 局域网双通道**，USB 模式不占 Wi-Fi 带宽
- **纯 Rust 内核**，无 C++ 依赖，无 Electron，进程内存占用极低
- **PL 品牌图标**：窗口标题栏、任务栏、EXE 文件资源全部统一
- **手机端全自动**：推流由电脑端控制，支持视频/音频独立开关、一键彻底退出（不残留后台服务）
- **GitHub 更新**：手机端内置 Star 直达、检查更新与自动更新（从 Releases 拉取 APK）

---

## 下载

直接到 [Releases](https://github.com/G291131988/PhoneLink/releases/latest) 下载已签名的 `PhoneLink.apk`；手机端「检查更新」也可自动获取最新版本。PC 端可自行按下方步骤编译。

> 安装前可校验 APK 签名指纹，方法见 [SECURITY.md](SECURITY.md)。

---

## 架构

```
┌────────────────── PC (Windows) ──────────────────┐   ┌──── Android 手机 ────┐
│                                                │   │                      │
│  ui.rs        Win32 界面 / 预览绘制            │   │  MainActivity        │
│  video.rs     MJPEG → BGR24 → DroidCam_vcd_mmap│◄──┼──▶ Camera2 采集      │
│  audio.rs     Speex/PCM → 8k PCM → vad_mmap    │◄──┼──▶ AudioRecord 采集   │
│  protocol.rs  TCP 协议编解码                   │   │                      │
│  winapi.rs    Win32 FFI 封装                   │   │  engine/src/lib.rs   │
│                                                │   │  (Rust JNI 引擎)     │
└────────────────────────────────────────────────┘   └──────────────────────┘
                    ▲ 局域网 TCP / USB 直连，无云端
```

### 通信协议

手机端作为 TCP 服务端监听（默认端口 `4747`），PC 端主动连接：

| 命令 | 方向 | 说明 |
|---|---|---|
| `CMD /v2/video.4/{W}x{H}` | PC → 手机 | 请求视频流，可带 `?cam=front&q=85` |
| `CMD /v2/audio` | PC → 手机 | 请求音频流 |
| `CMD /v1/stop` | PC → 手机 | 停止所有推流 |

视频回程是 `9B` 头 + `4B` 长度 + MJPEG 负载；音频回程支持两种模式：`-@v02`（Speex NB，70 字节/子帧）与 `-@pcm`（16kHz 单声道 s16le，640 字节/子帧，即自有 Android 端的扩展格式）。

---

## 构建

### 环境要求

| 依赖 | 版本 | 用途 |
|---|---|---|
| Rust | stable (2021 edition) | PC 端与 Android 原生引擎 |
| Python | 3.8+ | 版本管理、图标注入、构建校验 |
| JDK | 17+ | Android 编译 |
| Android SDK | build-tools 34+ | aapt / d8 / apksigner |

### PC 端

```bash
cd rust_dc
cargo build --release
```

或用一键脚本（会自动升版本号 + 注入 PL 图标 + 校验）：

```bat
build.bat
```

产物：`rust_dc/target/release/phonelink.exe`

### Android 端

```bat
build_apk.bat
```

产物：`android_app/PhoneLink.apk`

> `build_apk.bat` 依赖同目录下的 `android_sdk/`。签名密钥**不入库**：首次构建会自动在本地生成 `android_app/debug.keystore`，也可通过环境变量 `ANDROID_KEYSTORE` / `ANDROID_KEYSTORE_PASS` / `ANDROID_KEY_ALIAS` 指定自己的 keystore。请务必备份该密钥，否则已安装用户无法通过应用内更新覆盖升级。

---

## 版本管理机制

版本号是**单一数据源**驱动的：根目录的 `VERSION` 文件（当前 `1.2.8`）。

- **PC 端**：`rust_dc/build.rs` 在编译期读取 `VERSION`，注入为 `PHONELINK_VERSION` 常量，界面标题栏直接使用 `env!("PHONELINK_VERSION")`
- **手机端**：`bump_version.py` 把同一数字写入 `AndroidManifest.xml` 的 `versionName` / `versionCode`，以及 `MainActivity.APP_VERSION`

**「每次改动都自动升版本」** 是通过源码指纹实现的：脚本对真实源文件做 sha256 指纹，与 `.buildstamp` 中记录的指纹比对——**有变化才**递增 patch 号并同步双端；没动源码重新构建则版本号保持不变。

```bash
python bump_version.py           # 有变化才升版本
python bump_version.py --force   # 强制升版本
python bump_version.py --sync    # 只同步双端，不升版本
python bump_version.py --show    # 查看当前状态
```

`versionCode` 由 `major*10000 + minor*100 + patch` 推导（`1.2.6` → `10206`）。

---

## 使用方法

```bash
phonelink.exe --host 192.168.0.101 --port 4747 --width 1920 --height 1080
```

常用参数：

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--host` | `192.168.0.101` | 手机 IP |
| `--port` | `4747` | 手机监听端口 |
| `--width` / `--height` | `640` / `480` | 请求分辨率 |
| `--usb` | 关闭 | 走 USB 通道 |
| `--camera` | 后置 | `front` / `back` |
| `--quality` | `85` | JPEG 质量 |
| `--video-only` / `--audio-only` | 关闭 | 只开一路流 |
| `--preview <file>` | — | 存预览帧为图片 |
| `--wav <file>` | — | 存音频为 WAV |

---

## 给 AI Agent / 大模型调用

PC 端除了 GUI 与命令行，还提供两种**仅本机**的机器可读接口，供大模型、Agent 或自动化脚本直接调用手机摄像头/麦克风：

### 方式一：MCP Server（推荐，stdio）

```bash
phonelink.exe --mcp
```

在 MCP 客户端（Claude Desktop、WorkBuddy 等）配置中加入：

```json
{
  "mcpServers": {
    "phonelink": {
      "command": "C:\\path\\to\\phonelink.exe",
      "args": ["--mcp"]
    }
  }
}
```

暴露 6 个工具：

| 工具 | 作用 |
|---|---|
| `phonelink_status` | 查询连接状态、分辨率、帧状态与 FPS 文本 |
| `phonelink_start` | 连接手机并开始推流（可选 `host` / `port` / `width` / `height` / `camera` / `quality` / `video` / `audio` / `usb`） |
| `phonelink_stop` | 停止推流并释放摄像头/麦克风 |
| `phonelink_capture_frame` | 返回最新一帧 base64 JPEG（MCP `image` 内容块），可直接交给多模态模型看图 |
| `phonelink_set_camera` | 切换 `front` / `back` / 摄像头序号 |
| `phonelink_ctl` | 发送 `CTL` 控制命令（如 `torch` 切换手电筒） |

MCP 协议走 stdio，所有日志输出到 stderr，stdout 只含 JSON-RPC 消息。

### 方式二：本地 HTTP JSON API

```bash
phonelink.exe --api                # 默认 127.0.0.1:4748
phonelink.exe --api 127.0.0.1:4800 # 自定义本机端口
```

| 端点 | 说明 |
|---|---|
| `GET /status` | 状态 JSON |
| `GET /frame.jpg` | 最新一帧 JPEG 原图 |
| `GET /frame` | 同上，返回含 base64 与宽高的 JSON |
| `POST /start` | JSON body 可带 `host`、`port`、`camera`、`width`、`height`、`quality`、`video`、`audio`、`usb` |
| `POST /stop` | 停止推流 |
| `POST /camera` | `{"camera":"front"}` |
| `POST /ctl` | `{"cmd":"torch"}` |

> **安全边界**：接口默认只监听 `127.0.0.1`，不对外网开放、不经过任何云端；也不会自动开启采集，必须由 Agent / 用户显式调用 `start` 才推流。请勿把绑定地址改为 `0.0.0.0`。

---

## 目录结构

```
PhoneLink/
├── VERSION                  # 唯一版本源
├── build.bat                # PC 端一键构建（升版本→编译→注图标→校验）
├── build_apk.bat            # Android 端一键构建
├── bump_version.py          # 双端版本同步 / 自动递增
├── verify_build.py          # EXE 图标真实性校验
├── rust_dc/                 # PC 客户端（Rust + Win32）
│   ├── src/{main,ui,video,audio,protocol,winapi,agent}.rs
│   ├── build.rs             # 注入 PHONELINK_VERSION
│   └── set_pl_icon.py       # PE 资源图标注入
└── android_app/             # Android 采集端
    ├── java/com/workbuddy/droidserver/
    ├── engine/src/lib.rs    # Rust JNI 引擎
    └── res/
```

---

## 致谢

本项目的 PC 端对接单独安装的虚拟摄像头 / 虚拟麦克风驱动（`DroidCam_vcd` / `DroidCam_vad`）的共享内存接口，并与之已发布的局域网客户端协议保持兼容，以便用户可以无缝替换。

**PhoneLink 是独立、非官方的开源项目，与 Dev47Apps（DroidCam）及其关联方无任何隶属、背书或维护关系；"DroidCam" 为其各自所有者的商标，此处仅用于说明互操作目标。**

**本仓库不包含、不分发、不修改任何第三方驱动的二进制文件、内核组件或专有代码**；使用前请自行从官方渠道获取安装。第三方开源依赖及其许可见 [NOTICE](NOTICE)。

---

## 免责声明

本项目仅供学习研究与个人使用。作者不对因使用本软件造成的任何损失负责。请遵守所在地法律法规，不要将其用于任何非法或侵犯他人隐私的用途。

## 合规与项目文档

- [LICENSE](LICENSE) — MIT 许可证
- [NOTICE](NOTICE) — 第三方依赖许可清单与 IJG 署名、非官方声明
- [PRIVACY_POLICY.md](PRIVACY_POLICY.md) — 隐私政策（本地直连、无云端、权限说明）
- [SECURITY.md](SECURITY.md) — 安全漏洞报告与 APK 签名指纹校验
- [CONTRIBUTING.md](CONTRIBUTING.md) — 贡献指南与 PR 检查清单

## License

[MIT](LICENSE)
