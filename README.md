<div align="center">
  <img src="assets/regis.svg" alt="Regis Logo" width="112" height="112" />
  <h1>Regis</h1>
  <p><strong>轻量、安全、现代化的 Windows 注册表编辑器</strong></p>
  <p>纯原生渲染 · 默认只读保护 · 跨重启修改回退 · 快照对比与恢复 · 应用足迹浏览 · AI 安全接入</p>

  <p>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64%20%7C%20ARM64)-0078D4?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64 & ARM64" />
    <img src="https://img.shields.io/badge/UI-Fluent%202%20%C2%B7%20Direct2D%20Native-111827?style=flat-square" alt="Fluent 2 Native" />
    <img src="https://img.shields.io/badge/Version-0.1.0-0B84E3?style=flat-square" alt="Version 0.1.0" />
    <img src="https://img.shields.io/badge/License-MIT-22C55E?style=flat-square" alt="MIT License" />
  </p>
</div>

---

## 为什么选择 Regis

Windows 自带的注册表编辑器几十年来几乎没有变化：缺少撤销保护、没有多标签页、无法按软件排查残留，也不容易安全对比修改前后的差异。

**Regis** 用纯原生桌面渲染引擎重新设计了整个体验——启动快、内存轻、空闲零 CPU 占用，同时把「防误操作」和「可逆性」放在第一位，让你无论是日常排错、系统调优还是配合 AI 排查问题，都能看得清楚、改得放心。

---

## 核心特性

### 1. 极简 Fluent 2 原生界面
- 采用 Windows 原生 **Direct2D / DirectWrite** 与 Mica 风格视觉，告别笨重框架，启动即用。
- 虚拟化树形目录与键值列表，面对成千上万个子键依然流畅滚动；静置时无后台轮询，空闲接近 **0% CPU**。
- 自动适配系统浅色 / 深色主题与高对比度模式，支持多显示器高 DPI 清晰显示。

### 2. 修改回退：撤销 / 重做与跨重启历史回滚
改坏注册表最怕「删了找不回」或「关掉软件重启后才发现出问题」。Regis 把每一次写入都做成可追溯、可逆转的事务：
- **默认开启只读保护**：浏览、搜索、检查键值时不会因误触快捷键而改写系统配置；需要修改时一键解锁，涉及高风险系统路径时自动提示风险等级并要求确认。
- **即时撤销与重做（`Ctrl+Z` / `Ctrl+Y`）**：每次新建、修改、重命名或删除都会在落盘前完整记录前像，即使误删整个多级子键也能一键还原。
- **跨重启持久化回滚**：所有修改历史自动持久化到本地日志，**关闭 Regis 甚至重启电脑后再次打开依然完整保留**。打开历史面板即可逐条撤销、指定某一步单独回退或一键全部回滚，也能导出历史记录留档；支持先开「演练模式（Dry-Run）」预览改动再决定是否写入。

### 3. 快照捕获、差异对比与恢复
安装新软件、做系统调优或排查配置冲突时，最头疼的是不知道究竟改了哪些键、改完想退回原状又无从下手：
- **操作前一键留存基线**：在诊断工具箱中选中任意子树即可捕获基线快照（命令行同样支持 `regis.com snapshot` 保存为快照文件）。
- **精准高亮全部差异**：变更完成后与基线快照对比，清晰列出每一处**新增、修改与删除的键和值**，不再靠肉眼翻找。
- **可逆恢复与补丁导出**：支持基于快照差异生成正向 / 反向 `.reg` 补丁，或直接将子树恢复至基线状态；配合 `--dry-run` 先演练确认，恢复过程安全可控。

### 4. 按已安装软件浏览注册表足迹
- 自动索引本机已安装软件，按应用聚合其**配置项、安装/卸载信息、启动项与服务、文件关联、系统痕迹**五大分类。
- 支持绿色 / 便携软件关键词扫描，一键将单个应用的注册表足迹导出为标准 `.reg` 备份文件。

### 5. 高效编辑：关联跳转、搜索批处理、查找替换与跨路径复制粘贴
- **值数据一键跳转关联目标**：自动识别值数据中的文件路径（含环境变量与带参数命令行）、`{CLSID}` GUID 与注册表路径，在右键菜单和右侧检查器提供「在资源管理器中定位文件」「跳转到 CLSID 键（自动回退 WOW6432Node / HKLM）」与「跳转到注册表键」。
- **搜索结果多选批处理**：底部搜索结果面板支持复选框及 `Ctrl+点击` / `Shift+点击` 多选，可直接**批量删除选中项**（单事务提交、一键 `Ctrl+Z` 全部撤销）或**批量导出为标准 UTF-16LE `.reg` 文件**。
- **查找并替换（`Ctrl+H`）**：针对当前搜索命中或选中项中的字符串值（`REG_SZ` / `REG_EXPAND_SZ` / `REG_MULTI_SZ`）提供实时「替换前 → 替换后」差异预览与区分大小写开关，兼容演练模式，确认后单事务批量写入并支持一键 `Ctrl+Z` 完整回退。
- **子键与值跨路径复制 / 粘贴（`Ctrl+C` / `Ctrl+V`）**：支持在左侧树递归复制整棵子键或在右侧值表复制单个/多个值，粘贴到任意目标键时自动生成不冲突名称（如 `原名 - 副本`），所有粘贴均纳入事务日志并完整支持跨重启 `Ctrl+Z` / `Ctrl+Y` 撤销与重做。

### 6. 多标签页、64/32 位视图与镜像切换
- 像浏览器一样用多标签页同时对照多个注册表路径，支持复制标签页、关闭其他 / 右侧标签页与前进后退历史。
- 一键切换 **64 位 / 32 位（WOW64）视图**，无需手动在 `WOW6432Node` 里来回跳转。
- 支持 **`HKCU` ↔ `HKLM` 镜像路径快速跳转**，排查用户级与系统级配置覆盖一目了然。

### 7. 死链扫描、膨胀分析与 AI（MCP）安全接入
- **死链扫描（Dead Reference Linter）**：自动检测卸载项、启动项、图标与命令路径中已失效的文件引用。
- **膨胀分析（Bloat Analyzer）**：按子树统计键值数量与占用字节，快速定位异常庞大的注册表分支。
- **AI（MCP）人工审批接入**：内置 Model Context Protocol (MCP) 服务，独立命令行模式默认只读；开启写入后，AI 只能提交修改提案，所有改动必须经由你在 Regis 窗口内逐项审查批准才会执行，高危系统路径永久禁止 AI 修改。

---

## 常用快捷键

| 快捷键 | 功能 |
| --- | --- |
| `Ctrl + K` | 打开命令面板 |
| `Ctrl + F` / `Ctrl + E` | 全局搜索（键名、值名、值数据） |
| `Ctrl + H` | 打开「查找并替换」（预览差异并单事务批量替换） |
| `Ctrl + C` / `Ctrl + V` | 复制 / 粘贴选中的子键（整棵子树）或值到目标键 |
| `Ctrl + L` / `Alt + D` | 聚焦地址栏并跳转路径 |
| `Ctrl + T` / `Ctrl + W` | 新建标签页 / 关闭当前标签页 |
| `Ctrl + Tab` | 切换标签页 |
| `Alt + ←` / `Alt + →` | 后退 / 前进浏览历史 |
| `F2` | 重命名当前选中的键或值 |
| `Delete` | 删除当前选中的键或值（需确认） |
| `Ctrl + Z` / `Ctrl + Y` | 撤销 / 重做上一次注册表修改 |
| `F5` | 刷新当前键与子键列表 |

---

## 下载与安装

前往 [GitHub Releases](https://github.com/XingLingQAQ/Regis/releases) 下载对应架构的发行包：

| 版本类型 | x64 (AMD64) | ARM64 | 适用场景 |
| --- | --- | --- | --- |
| **安装版（推荐）** | `Regis-Setup-v0.1.0-windows-x64.exe` | `Regis-Setup-v0.1.0-windows-arm64.exe` | 原生 Fluent 2 安装向导，支持自定义目录、快捷方式、用户 `PATH` 注册及 Windows「已安装的应用」一键卸载 |
| **便携版** | `Regis-v0.1.0-windows-x64.zip` | `Regis-v0.1.0-windows-arm64.zip` | 免安装解压即用，适合 U 盘或隔离环境 |

- **如何选择架构**：绝大多数 Intel / AMD 台式机与笔记本选择 **x64 (AMD64)**；搭载骁龙（Snapdragon）等 ARM 处理器的 Windows 11 设备选择 **ARM64**。
- **静默安装 / 卸载**：安装程序支持命令行静默部署（`Regis-Setup-*.exe --silent --dir <目录>`，可选 `--no-desktop-shortcut`、`--no-start-menu`、`--no-path`）与静默卸载（`uninstall.exe --uninstall --silent`）。

---

## 系统要求与使用说明

- **操作系统**：Windows 10 / Windows 11（64 位 x64 与 ARM64）
- **文件组成**：发行目录包含 `regis.exe`（图形界面主程序）与 `regis.com`（命令行转发器），请保持两者位于同一目录。
- **绿色便携模式**：在 `regis.exe` 同目录新建一个空文件 `regis.portable`，即可将配置、撤销日志与索引缓存保存在程序目录内，不写入系统用户目录。
- **命令行常用示例**：

```powershell
# 查看版本与帮助
regis.com --version
regis.com --help

# 查询键值（支持 --json 结构化输出）
regis.com query "HKCU\Software\Microsoft\Windows\CurrentVersion\Run"

# 导出与演练导入 .reg 文件（真实写入需显式传入 --yes）
regis.com export "HKCU\Software\MyApp" backup.reg
regis.com lint backup.reg
regis.com import backup.reg --dry-run

# 抓取快照并对比差异
regis.com snapshot "HKCU\Software\MyApp" before.json
regis.com diff before.json after.json

# 启动只读 MCP stdio 服务供 AI 客户端调用
regis.com mcp --stdio
```

---

<details>
<summary>从源码构建（可选）</summary>

需要 Windows 10/11 x64、Visual Studio C++ 构建工具（MSVC + Windows SDK）与 Rust 1.88+（Edition 2024）。

```powershell
cargo build --release -p regis-app -p regis-cli-shim
Copy-Item -Force target\release\regis-com.exe target\release\regis.com
```

构建完成后，可执行文件位于 `target\release\regis.exe` 与 `target\release\regis.com`。

</details>

---

## 友情链接

- **[LINUX DO](https://linux.do)** —— 真诚、友善、团结、专业的新一代中文技术社区

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
