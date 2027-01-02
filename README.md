<p align="center">
  <img src="images/banner-zh.webp" width="100%" alt="LANSyncBox Lite">
</p>

<div align="center">

[![](https://img.shields.io/badge/-简体中文-3b82f6?style=flat)](README.md) [![](https://img.shields.io/badge/-English-555555?style=flat)](README_EN.md)

</div>

> [!NOTE]
> 本项目是 LANSyncBox 的轻量变体，与完整版协议不互通；当前处于开发阶段，将会支持 Windows、macOS、Linux。欢迎提交 Issue 与 Pull Request！

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/LisseldeE/LANSyncBox-Lite" alt="开源协议"></a>
  <img src="https://img.shields.io/badge/platform-Windows-blue?logo=windows" alt="支持平台">
</p>

<p align="center">
  <a href="https://lansyncbox.com">官方网站：lansyncbox.com</a>
</p>

<p align="center">
  <a href="#项目信息">项目信息</a> |
  <a href="#系统支持">下载</a> |
  <a href="#使用方法">使用方法</a> |
  <a href="#同步逻辑">同步逻辑</a> |
  <a href="#安装与运行">安装与运行</a> |
  <a href="#开源声明">其他声明</a>
</p>

## 项目简介

LANSyncBox Lite 是 LANSyncBox 的轻量变体，一款专注局域网目录自动实时同步的桌面工具。采用「设备配对 + 同步项」模型，托盘后台常驻，支持双向与镜像同步，全链路 TLS 加密，无需公网或服务器。

相比完整版，Lite 去掉了房间、投递、私信、手机访问等多人协作能力，只保留目录同步核心链路，追求低占用、启动快与配置简单。

## 项目截图

| 主界面 | 配对向导 |
| :---: | :---: |
| ![主界面](images/main-zh.webp) | ![配对向导](images/wizard-zh.webp) |

## 项目信息

- **项目名称**: LANSyncBox Lite
- **项目作者**: Lisselde_E
- **开源协议**: GNU General Public License v3.0
- **官方网站**: https://lansyncbox.com
- **项目仓库**: https://github.com/LisseldeE/LANSyncBox-Lite

## 核心特性

- **轻量后台**：托盘常驻、开机自启（默认开启）；首次启动自动弹出配置向导（可跳过），之后启动不主动弹窗；浮窗在启动时预创建并完成加载，首次点击即可显示
- **设备配对**：局域网 UDP 自动发现，4 位一次性校验码；配对成功后签发临时会话令牌，按需重连
- **双向同步**：基于逻辑文件 ID 对账，支持新增、修改、删除、改名与空目录同步
- **镜像同步**：按指定方向单向同步，以源端为准，自动清理目标端多余文件
- **实时与兜底**：文件系统监听 300ms 防抖触发对账，同时保留 3 秒周期扫描兜底
- **中间态保护**：过滤常见临时文件，文件稳定后再哈希入库；接收端先写 `.lsblite_*.part`，SHA-256 校验通过后原子改名
- **安全传输**：TLS 自签证书 + 指纹固定（TOFU），4 位校验码仅当前配对会话有效，失败不回退明文
- **系统通知**：同步连接建立时发送「同步已启用」、已连接后断开时发送「同步已暂停」通知，点击通知呼出主界面
- **中英文切换**：界面与系统通知支持简体中文 / English 实时切换
- **在线更新**：关于页内检查更新、查看更新日志、下载进度与 SHA-256 校验、静默安装
- **单实例**：重复启动时唤出已有实例，不产生多个后台进程

## 系统支持

<div align="center">

| 操作系统 | x64 | ARM64 |
| :--- | :---: | :---: |
| Windows | ✅ | ❌ |

</div>

当前支持 Windows x64；Linux / macOS 正在开发中，后续接入。

## 下载

当前处于开发阶段，暂不提供安装包；后续版本将在 [GitHub Releases](https://github.com/LisseldeE/LANSyncBox-Lite/releases) 发布。Lite 与完整版 LANSyncBox 使用不同协议与端口，两者不能互相配对或同步。

## 使用方法

### 配对并创建同步项

1. 在作为创建方的电脑上点击「添加同步项」→「创建连接」，屏幕会显示 4 位校验码
2. 在另一台电脑上点击「添加同步项」→「加入连接」，在局域网设备列表中选择目标端并输入校验码
3. 选择同步方式：双向同步，或镜像同步并指定方向
4. 选择本地目录后，在目标端选择本机的同步/镜像目录；两端进入确认界面后，任意一端点击「完成」都会同时写入同步项并开始同步

### 日常使用

- 点击托盘图标展开浮窗，查看各同步项状态：已同步 / 同步中 / 未连接 / 同步异常 / 已停用
- 支持暂停 / 启用与删除同步项；删除同步项双端一致，不会删除两端目录中的文件
- 设置中可调整开机自启、语言与系统通知
- 关于页可查看版本信息、检查更新，并打开用户协议与隐私政策

## 同步逻辑

### 触发与对账

| 机制 | 说明 |
| :--- | :--- |
| **触发方式** | 文件系统监听 + 300ms 防抖；同时保留默认 3 秒周期扫描兜底，监听失败时自动退回周期扫描 |
| **端职责** | 设备 ID 较小的一端主动连接对端并发起对账，另一端由同步服务被动响应 |
| **传输协议** | TLS + 长度前缀 JSON 帧 + 原始字节流；支持列表、上传、下载、删除、改名、合并 ID |
| **完整性校验** | 接收端写入 `.lsblite_*.part` 临时文件，SHA-256 校验通过后原子改名；启动时只清扫自身临时残留 |
| **中间态过滤** | 忽略 `~$*`、`*.tmp`、`*.part`、`*.swp`、`*.swx`、`.DS_Store`、`Thumbs.db`、`desktop.ini` 等；保存中的文件延迟到稳定后再入库 |
| **空目录同步** | 空目录以路径尾部 `/` 的目录标记参与同步；非空目录由其中的文件隐式创建 |
| **同步项删除** | 本端删除时通知目标端同时移除；目标端离线时保留删除墓碑，待其上线后自动同步移除 |

### 双向同步（逻辑文件 ID 模型）

| 场景 | 处理方式 |
| :--- | :--- |
| **新文件** | 生成 UUID 逻辑 ID；同一路径内容变化视为新文件，旧 ID 连同旧 path/hash 进入墓碑 |
| **删除** | 墓碑携带 id + path + hash，目标端必须「三码一致」才执行删除；不一致或磁盘内容已变化则跳过并等待下一轮 |
| **改名 / 移动** | 同 ID、同哈希、不同路径视为改名，按时间戳裁决路径，平局取字典序较小路径 |
| **初次同步合并** | 同 path、同哈希、同 name 但 ID 不同视为同一文件，按变更时间裁决采用谁的 ID，时间戳相同则按 ID 字典序确定性选出同一胜者 |
| **冲突处理** | 同路径不同内容视为冲突：本地版本复制为 `名称 (conflict-时间戳).扩展名`（新 ID）上传，再用远端版本覆盖原文件 |

### 镜像同步

- 按指定方向单向同步，以源端为准
- 目标端多出的文件会按镜像规则删除，请确认方向后再启用
- 镜像模式保持 path + hash 语义，不使用逻辑 ID 墓碑对账

## 更新日志

详见 [更新日志](CHANGELOG.md)。

## 技术栈

- Rust（`lite-core` 核心同步库 / `lite-app` Tauri 外壳）
- Tauri 2（托盘与浮窗）
- SQLite（每个同步项独立的本地状态库）
- 原生 HTML / CSS / JavaScript 前端
- TLS（自签证书 + TOFU 指纹固定）

## 安装与运行

### 系统要求

- Windows 10 或更高版本（64 位）

### 安装方式

- 开发阶段暂不提供安装包；后续发布 `LANSyncBoxLite_Setup.exe` 后双击运行即可
- 默认安装目录：`C:\Program Files\LANSyncBoxLite`
- 配置目录：`~/.lansyncboxlite`（包含配置、状态库、TLS 身份、日志与更新缓存）
- 安装包同时附带 `LICENSE`

## 开源声明

本项目采用 GNU General Public License v3.0 开源协议，详见 [LICENSE](LICENSE) 文件。

## 用户协议与隐私政策

- [用户协议](EULA.md)
- [隐私政策](privacy_policy.md)

本项目不收集任何用户数据，文件仅在局域网内传输。

## 商业合作

本项目采用 GPL-3.0 协议开源。如果你希望在闭源商业场景中使用，或需要定制开发与技术支持，欢迎通过以下方式联系：

**联系方式**：Lisselde.E@outlook.com

## 反馈

**公开测试中，如有问题或新的创意欢迎和我联系！**

- QQ 交流群：1074184946
- 邮箱：Lisselde.E@outlook.com

欢迎提交 Issue 和 Pull Request！

## 支持我

如果你觉得这个工具还不错，欢迎在爱发电上赞助项目支持我继续开发，非常感谢你的心意！

<a href="https://ifdian.net/a/lisseldee">
  <img src="https://img.shields.io/badge/爱发电-赞助作者-018E96?style=for-the-badge" alt="赞助作者">
</a>
