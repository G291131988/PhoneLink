# 安全政策 / Security Policy

## 报告漏洞

如果你发现安全问题（协议、权限、更新链路、数据处理等），请通过 GitHub 的
**Private vulnerability reporting（私密漏洞报告）** 提交，不要公开发布 PoC：

- 仓库页面 → `Security` → `Report a vulnerability`
- 或直接联系仓库所有者 `G291131988`

请尽量附上：影响版本、复现步骤、影响范围与建议修复方式。我们会在确认后发布修复版本并致谢。

## 更新包与签名校验

手机端「检查更新 / 自动更新」只从本仓库官方 Release 下载 APK：

- 下载页：https://github.com/G291131988/PhoneLink/releases/latest
- 下载后建议校验 APK 签名证书指纹，确保与官方一致：

```bash
apksigner verify --print-certs PhoneLink.apk
```

当前 v1.2.6 官方 Release 的签名证书：

- Subject: `CN=DroidServer Debug, O=WorkBuddy, C=CN`
- SHA-256: `ce878c919bd8f793019b6940213d81580e2487044601ddb2dab753283acf569d`
- SHA-1: `42d5b50a64a8300d48eb320bfde5b7827ee829d0`

> 如果未来更换签名证书，会在 Release 说明中提前公告。**签名证书私钥不提交到本仓库**；
> 请妥善备份你自己的 keystore：一旦丢失，已安装用户将无法通过应用内更新覆盖升级，
> 只能卸载重装。

## 给项目维护者的签名密钥保管建议

1. 将用于 Release 的 `.keystore` 文件保存在仓库目录之外（例如加密云盘 / 密码管理器附件），**绝不 `git add`**。
2. `build_apk.bat` 中的 keystore 应通过环境变量或本地未在版本控制中的文件指定，密码不要写死在公开脚本里。
3. 若已有公开用户，请继续沿用当前证书（先备份 `debug.keystore`），避免破坏自动更新兼容性；
   若尚未分发，可重新生成正式 release keystore 并同步更新本文件的指纹。
4. 生成新密钥示例：

```bash
keytool -genkeypair -v -keystore phonelink-release.keystore \
  -alias phonelink -keyalg RSA -keysize 2048 -validity 10000 \
  -dname "CN=PhoneLink, O=PhoneLink, C=CN"
```

## 安全边界说明

- 音视频流在局域网内为明文 TCP，未做端到端加密；请只在可信网络中使用，或配合 USB 直连。
- PC 端 `--mcp` 走本机 stdio，`--api` 默认只监听 `127.0.0.1`；**不要**把 `--api` 绑定到 `0.0.0.0` 或非回环地址，否则同网段设备可读取摄像头画面并控制采集。
- 手机端监听端口 `4747` 默认面向局域网，建议不要暴露到公网。
- 本项目不包含任何第三方驱动二进制；请仅从驱动官方渠道安装虚拟摄像头/麦克风驱动。
