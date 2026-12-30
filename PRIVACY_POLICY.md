# 隐私政策 / Privacy Policy

PhoneLink 是一个本地局域网音视频透传工具。本政策说明本应用收集、使用与传输哪些数据。

## 一、数据收集范围

**我们不收集任何个人信息，也没有账号系统、云端服务器或统计分析 SDK。**

应用运行时仅处理以下数据，且全部留在你的设备与本地网络内：

| 数据 | 用途 | 去向 |
|---|---|---|
| 手机摄像头画面 | 作为电脑虚拟摄像头输入 | 仅通过你指定的局域网 TCP / USB 直连发送到电脑端 |
| 手机麦克风音频 | 作为电脑虚拟麦克风输入 | 同上 |
| 手机 IP 与端口 | 建立连接 | 仅在你手动填写或电脑端 USB 转发时使用 |
| 版本号、GitHub Release 信息 | 检查更新 | 仅在点击「检查更新」或开启自动更新时向 `api.github.com` 请求公开信息 |
| 开关与语言偏好 | 记住本地设置 | 仅保存在手机本地 `SharedPreferences`，不上传 |

## 二、网络与传输

- 音视频流采用 **TCP 直连**（默认端口 4747），走同一 Wi-Fi 或 USB 转发，**不经过任何第三方服务器、不录制、不缓存到云端**。
- 程序不会在后台偷偷开启摄像头或麦克风；采集仅在服务启动后、由电脑端发起请求时进行，手机端可随时单独关闭视频/音频或点击「退出」彻底停止服务与通知。
- 检查更新会访问 GitHub 公共 API 与 Release 下载链接；GitHub 的服务器日志受 [GitHub 隐私声明](https://docs.github.com/en/site-policy/privacy-policies/github-privacy-statement) 约束。

## 三、权限说明

| Android 权限 | 为什么需要 |
|---|---|
| `CAMERA` | 采集手机摄像头画面 |
| `RECORD_AUDIO` | 采集手机麦克风声音 |
| `INTERNET` | 局域网 TCP 通信；检查 GitHub 更新 |
| `FOREGROUND_SERVICE` / `FOREGROUND_SERVICE_CAMERA` / `FOREGROUND_SERVICE_MICROPHONE` | Android 8+ 前台服务运行音视频采集时必须声明，并显示常驻通知 |
| `POST_NOTIFICATIONS` | Android 13+ 显示前台服务通知，便于随时停止 |
| `WAKE_LOCK` | 推流期间防止手机息屏导致采集中断 |
| `REQUEST_INSTALL_PACKAGES` | 仅在你主动使用「检查更新 / 自动更新」时，用于安装从 GitHub Release 下载的新版 APK；系统会先弹出安装确认，由你决定是否允许 |

## 四、本地自动化接口（MCP / HTTP API）

PC 端提供 `--mcp`（stdio）与 `--api`（默认 `127.0.0.1:4748`）两种本机接口，供 AI Agent 或自动化脚本调用：

- 默认仅绑定本机回环地址 `127.0.0.1`，不对外网开放、不经过云端服务器；
- 不会自动开启采集，必须由用户或 Agent 显式调用 `start` 才开始推流；
- 接口返回的画面/状态仅交给本机调用方，本项目不保存、不上传、不用于训练；
- 若你不希望使用这些接口，不传 `--mcp` / `--api` 即可，相关代码不会运行。

## 五、第三方组件

更新检查依赖 GitHub 官方服务；仓库内所有第三方开源依赖及其许可见 [NOTICE](NOTICE)。本项目不含广告、埋点、崩溃上报或任何遥测代码。

## 六、责任与变更

本项目按「现状」提供，不附带任何担保。隐私政策如有变更，将在仓库本文件中更新并随 Release 说明。

## English summary

PhoneLink collects no personal data, has no accounts, analytics, ads, or cloud
backend. Camera and microphone streams are sent only over your local LAN or USB
to the PC you connect to. The only outbound internet request is to GitHub's
public API / Releases when you opt in to update checks.
