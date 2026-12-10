# 发布与安装包

CLI 二进制与安装包由 `.github/workflows/release.yml`（“Release CLI”）构建，
推送 `v*` tag 即自动触发，产物附到对应的 GitHub Release。

> crates.io 的 crate 发布是另一条流水线 `.github/workflows/publish.yml`，与
> 二进制发布刻意分离。

## 产物格式

只产出**安装器**，不再产出 tar.gz / zip 压缩包。不支持的平台组合直接不产出。

| 平台 | 架构 | 产物 |
| --- | --- | --- |
| Linux | amd64 / arm64 | `.deb` · `.rpm` |
| macOS | amd64 / arm64 | `.pkg` |
| Windows | amd64 | `.msi` |

Windows arm64 暂无可用的 MSI 支持，先不产出（隐藏）。

命名统一为 `mcsup_<version>_<os>_<arch>.<ext>`：

```
mcsup_0.1.0_linux_amd64.deb
mcsup_0.1.0_linux_amd64.rpm
mcsup_0.1.0_linux_arm64.deb
mcsup_0.1.0_linux_arm64.rpm
mcsup_0.1.0_macos_amd64.pkg
mcsup_0.1.0_macos_arm64.pkg
mcsup_0.1.0_windows_amd64.msi
```

除安装器外，每个平台还产出一份**裸二进制**（无扩展名），专供 `mcsup update`
就地替换，命名与资产名一一对应：

```
mcsup_0.1.0_linux_amd64
mcsup_0.1.0_linux_arm64
mcsup_0.1.0_macos_amd64
mcsup_0.1.0_macos_arm64
mcsup_0.1.0_windows_amd64
```

- **deb/rpm** 由 `nfpm` 生成，安装到 `/usr/bin/mcsup`；Linux 使用 **musl 静态**构建
  （无 glibc 依赖、可移植），构建后重命名为上述规范名。
- **pkg** 由 `pkgbuild` + `productbuild` 生成，把 `mcsup` 装到 `/usr/local/bin`（双击走安装向导）。
- **msi** 由 WiX 生成（仅 x64），装到 `Program Files\MCSUP` 并加入系统 PATH。
- **裸二进制** 与安装器同发布、同进 `SHA256SUMS`；`mcsup update` 按
  `consts::OS`/`consts::ARCH` 选出对应资产，校验 SHA-256 后就地替换当前可执行文件。

## 发布步骤

```sh
# 1. 版本锁步（已 bump 到 0.1.0 可跳过）
sh scripts/bump-version.sh 0.1.0
git add -A && git commit -m "chore: bump 0.1.0"

# 2. 打 tag 并推送 —— 推送即自动触发发布，无需再在 Actions 里填 tag
git tag v0.1.0 && git push origin v0.1.0
```

workflow 由 **推送 `v*` tag** 自动触发（tag 即版本来源，不重复填写）：先跑门禁
（架构 / fmt / clippy / test + tag 版本校验），再按矩阵构建、打包、上传，
最后创建 Release（含 `SHA256SUMS`；`-rc` 类 tag 自动标 prerelease）。

## 签名（暂不启用）

当前流水线**只打包、不签名**：deb/rpm/pkg/msi 均为未签名产物。

- Windows 首次运行 msi 会有 SmartScreen 提示，点「更多信息 → 仍要运行」即可。
- macOS 安装未签名 pkg 时 Gatekeeper 会提示，右键「打开」；或命令行：
  ```sh
  sudo installer -pkg mcsup_0.1.0_macos_arm64.pkg -target /
  ```

将来要启用签名时的方向：Windows 用 SignPath（开源免费）或代码签名证书；macOS 需
Apple Developer Program（$99/年）做 Developer ID 签名 + 公证；Linux 可用 GPG
（`dpkg-sig` / `rpm --addsign`）。届时在 `release.yml` 增加对应签名步骤与 Secrets。

## 验证

安装器构建是 **CI-only** 的，无法在本地完整复现。首次上线前务必先用预发布
tag（如 `v0.1.0-rc1`）跑一遍 `Release CLI`，确认：

- 各平台 deb/rpm/pkg/msi 均生成且能安装；
- Linux：`dpkg -i *.deb` / `rpm -i *.rpm` 后 `mcsup --version` 可运行；
- macOS：安装 pkg 后 `mcsup --version` 可运行；
- Windows：安装 msi 后 `mcsup --version` 可运行；
- `SHA256SUMS` 与实际产物一致。

确认无误后再发正式 `v0.1.0`。
