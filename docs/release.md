# 发布与安装包

CLI 二进制与安装包由 `.github/workflows/release.yml`（“Release CLI”）构建，
只手动触发（`workflow_dispatch`），输入一个已存在的 `v*` tag。产物附到对应的
GitHub Release。

> crates.io 的 crate 发布是另一条流水线 `.github/workflows/publish.yml`，与
> 二进制发布刻意分离。

## 产物格式

只产出**安装器**，不再产出 tar.gz / zip 压缩包。不支持的平台组合直接不产出。

| 平台 | 架构 | 产物 |
| --- | --- | --- |
| Linux | amd64 / arm64 | `.deb` · `.rpm` |
| macOS | amd64 / arm64 | `.dmg` |
| Windows | amd64 | `.msi` |

Windows arm64 暂无可用的 MSI 支持，先不产出（隐藏）。

命名统一为 `mcsup_<version>_<os>_<arch>.<ext>`：

```
mcsup_0.1.0_linux_amd64.deb
mcsup_0.1.0_linux_amd64.rpm
mcsup_0.1.0_linux_arm64.deb
mcsup_0.1.0_linux_arm64.rpm
mcsup_0.1.0_darwin_amd64.dmg
mcsup_0.1.0_darwin_arm64.dmg
mcsup_0.1.0_windows_amd64.msi
```

- **deb/rpm** 由 `nfpm` 生成，安装到 `/usr/bin/mcsup`；Linux 使用 **musl 静态**构建
  （无 glibc 依赖、可移植），构建后重命名为上述规范名。
- **dmg** 由 `hdiutil` 生成，内含 `mcsup` + README + LICENSE。
- **msi** 由 WiX 生成（仅 x64），装到 `Program Files\MCSUP` 并加入系统 PATH。

## 发布步骤

```sh
# 1. 版本锁步（已 bump 到 0.1.0 可跳过）
sh scripts/bump-version.sh 0.1.0
git add -A && git commit -m "chore: bump 0.1.0"

# 2. 打 tag 并推送（tag 必须等于 cli 包版本）
git tag v0.1.0 && git push origin v0.1.0

# 3. GitHub → Actions → “Release CLI” → Run workflow，输入 v0.1.0
```

workflow 先跑门禁（架构 / fmt / clippy / test + tag 版本校验），再按矩阵构建、
打包、签名、上传，最后创建 Release（含 `SHA256SUMS`；`-rc` 类 tag 自动标 prerelease）。

## 免费方案（默认生效）

不购买任何证书时的默认行为，无需额外配置（构建不会失败）：

| 平台 | 免费结果 |
| --- | --- |
| Linux | deb/rpm **已用 GPG 签名**（仓库已配置 `GPG_*` 三项） |
| Windows | **未签名** msi（首次运行 SmartScreen 提示，点「更多信息 → 仍要运行」） |
| macOS | **未签名** dmg（Gatekeeper 提示，用户右键「打开」，或移除隔离属性） |

macOS 未签名 dmg 的用户安装方式（可写进发布说明）：

```sh
# 挂载后把 mcsup 拷出，再移除隔离属性即可运行
hdiutil attach mcsup_0.1.0_darwin_arm64.dmg
xattr -d com.apple.quarantine /Volumes/MCSUP/mcsup
```

### 免费签名升级路径

- **Windows（开源免费）**：SignPath Foundation —— https://signpath.org/
  申请通过后用官方 action `signpath/github-action-submit-signing-request` 在 CI 内
  签名（私钥在 SignPath 云端，零成本）。需新增 `SIGNPATH_*` secrets 并改 workflow。
  这是 Windows 上唯一的零成本签名方案。
- **macOS**：没有免费的分发签名/公证；需 Apple Developer Program（$99/年）才能拿
  Developer ID 证书并 `notarytool` 公证。

下面「代码签名」是**付费**证书的配置方式（可选，不配即走上面的免费方案）。

## 代码签名

签名全部通过 GitHub Secrets 提供，**未配置对应 secret 时自动降级为未签名**
（step 用 `env.SIGN_* == 'true'` 判断），流水线不会因此失败。

### macOS（codesign + 公证）

| Secret | 说明 |
| --- | --- |
| `MACOS_CERT_P12_BASE64` | “Developer ID Application” 证书导出的 `.p12`，base64 |
| `MACOS_CERT_PASSWORD` | 上述 `.p12` 的密码 |
| `MACOS_SIGN_IDENTITY` | 证书身份串，如 `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID` | Apple 账号邮箱 |
| `APPLE_TEAM_ID` | 团队 ID |
| `APPLE_APP_PASSWORD` | App 专用密码（appleid.apple.com 生成） |

配置后：先给二进制 `codesign`（hardened runtime + timestamp），再打 dmg，给 dmg
签名，`notarytool submit --wait` 公证，`stapler staple` 装订票据。

### Windows（Authenticode / signtool）

| Secret | 说明 |
| --- | --- |
| `WINDOWS_CERT_PFX_BASE64` | 代码签名证书 `.pfx`，base64 |
| `WINDOWS_CERT_PASSWORD` | 上述 `.pfx` 的密码 |

配置后：用 Windows SDK 的 `signtool` 对 msi 做 sha256 + RFC3161 时间戳签名。
便携 zip 内的 `mcsup.exe` 目前不单独签名。

### Linux（GPG 包签名，可选）

| Secret | 说明 |
| --- | --- |
| `GPG_PRIVATE_KEY` | 签名私钥（ASCII armor） |
| `GPG_KEY_ID` | 密钥 ID |
| `GPG_PASSPHRASE` | 私钥口令 |

配置后：deb 用 `dpkg-sig`、rpm 用 `rpm --addsign` 签名。Linux 包签名主要用于
自建仓库的可信链，普通下载安装不强制。

## 验证

安装器与签名是 **CI-only** 的，无法在本地完整复现。首次上线前务必先用预发布
tag（如 `v0.1.0-rc1`）跑一遍 `Release CLI`，确认：

- 各平台 deb/rpm/dmg/msi 均生成且能安装；
- macOS：`spctl -a -vv <dmg>` 通过、`stapler validate <dmg>` 成功；
- Windows：`signtool verify /pa <msi>` 通过，安装后 `mcsup --version` 可运行；
- `SHA256SUMS` 与实际产物一致。

确认无误后再发正式 `v0.1.0`。
