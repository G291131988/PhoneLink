# 贡献指南 / Contributing

欢迎 Issue、PR、文档改进与本地化贡献。

## 开始前

- 本项目为个人开源项目，采用 **MIT** 协议；提交即表示你同意自己的贡献以 MIT 协议发布。
- 讨论与代码评审请保持友善、尊重与就事论事。
- 提交前先搜索已有 Issue，避免重复。

## 开发环境

| 依赖 | 版本 |
|---|---|
| Rust | stable (2021 edition) |
| Python | 3.8+ |
| JDK | 17+ |
| Android SDK | build-tools 34+（含 `aapt` / `d8` / `zipalign` / `apksigner`） |

Windows 端与 Android 端构建方式见 [README.md](README.md#构建)。

## 版本机制

版本号以根目录 `VERSION` 为唯一来源。`bump_version.py` 对源码做 sha256 指纹比对，
**源码有改动才自动递增 patch 号并同步双端**。因此：

- 提交 PR 时**不要**手动修改 `VERSION`、`AndroidManifest.xml` 的 `versionName/versionCode` 或 `MainActivity.APP_VERSION`；
- 构建脚本会自动处理版本同步。

## 提交规范

建议使用简短清晰的提交信息，例如：

```
fix: release GDI clip region in ui.rs
feat: add audio toggle on phone UI
docs: clarify update permission
```

## PR 检查清单

- [ ] 只提交源码与文档，不提交 `target/`、`*.apk`、`*.exe`、`.buildstamp`、调试截图/日志
- [ ] **不提交任何 `.keystore` / `.jks` 私钥或密码**
- [ ] 不提交逆向分析产物、第三方驱动二进制或第三方专有代码
- [ ] 修改涉及第三方依赖时，同步更新 [NOTICE](NOTICE)
- [ ] Windows 端确认 `build.bat` 通过；Android 端确认 `build_apk.bat` 通过
- [ ] 新增权限或网络请求时，同步更新 [PRIVACY_POLICY.md](PRIVACY_POLICY.md)

## 安全相关

安全漏洞请按 [SECURITY.md](SECURITY.md) 走私密报告渠道，不要开公开 Issue。
