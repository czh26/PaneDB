# PaneDB

> 轻量、极速、现代多窗格可视化数据库工作台（Rust + Tauri v2 + React 19），内置**只读 + 异步审批制 AI MCP 服务器**。

## 核心特性

### 1. 五大数据库引擎 + 本地文件即查（全纯 Rust，Windows 零外部依赖）
- **PostgreSQL**（`tokio-postgres` + 原生二进制 `NUMERIC` 无损解码 + `CancelToken`）
- **MySQL / MariaDB**（`mysql_async` + `rustls/ring` + `KILL QUERY` 取消）
- **SQL Server**（`tiberius` 纯 Rust TDS + `rustls`，无需安装 ODBC Driver）
- **Redis**（`SCAN` 渐进扫描 + 分隔符前缀树 + String/Hash/List/Set/ZSet/Stream + 只读白名单 CLI）
- **MongoDB**（Extended JSON 文档树/表格/原文视图 + Find / 聚合管道 + 嵌套 `$out`/`$merge` 只读拦截）
- **本地文件 SQL 引擎**（Apache Arrow **DataFusion**，拖拽或挂载 CSV / TSV / JSON / NDJSON / Parquet 秒级跨文件 SQL 联查）
- **内置纯 Rust SSH 隧道**（`russh` 跳板机本地转发）与 **Windows 系统凭据管理器**安全托管密码

### 2. 严格「只读 + 异步汇总变更单」AI MCP 协同
- 内置本地 Streamable HTTP MCP Server（仅监听 `127.0.0.1`，常量时间 Bearer Token + `Host`/`Origin` DNS 重绑定防护），并附带独立 stdio 桥接程序 `panedb-mcp-bridge.exe`。
- **绝对无直接写/删 MCP 工具**：AI 仅能只读探查（AST 只读守卫 + 强制敏感字段脱敏），需要写/删时调用 `submit_change_proposal` 汇总成多步骤变更单并立即返回 `proposalId`（零等待、零超时）。
- 客户端审批中心自动执行**实时只读预检（`COUNT(*)` + 样本行）**，支持逐条勾选/微调、生产/高危二次确认、变更前自动保存「时间胶囊」，同意后由 PaneDB 本地事务自主执行。

### 3. 差异化开发者体验
- **多窗格自由分屏**（Dockview）+ **外键跨窗格穿透 X-Ray**（`Ctrl+Click` 外键单元格右侧分屏直达关联行）+ **Redis X-Ray**
- **左右多窗格实时对比（Live Diff）**：结构差异（Schema Diff + 双向同步 DDL 预览）与按主键对齐的数据值差异（Data Diff + 单元格级新旧高亮 + 同步 SQL 预览）
- **连接 URI 一键粘贴解析**：在新建连接弹窗或 `Ctrl+K` 命令面板直接粘贴 `postgres://`、`mysql://`、`mssql://`、`redis://`、`rediss://`、`mongodb://`、`mongodb+srv://` 或 SQL Server `Server=...;Database=...;` 自动填表
- **引擎层隐私脱敏模式**（投屏一键打码手机号/邮箱/密码/证件号）
- **时间胶囊（Time Capsule）**：Safe Edit 与 AI 变更前自动备份受影响原始行并生成逆向恢复 SQL
- **Safe Edit + 实时高危 SQL 诊断 + 可视化 `EXPLAIN` 执行计划 + 可视化表设计器 + 流式导出/批量导入 + Developer Copy As（SQL IN / Markdown / JSON / INSERT / TSV / TS·Rust·Go·Java 实体代码）**

---

## 本地开发与构建

### 环境要求
- Rust 1.85+（Windows `x86_64-pc-windows-msvc`）
- Node.js 20+ & npm

### 开发运行
```powershell
npm install
npm run tauri dev
```

### 全量检查与测试
```powershell
# 前端类型检查与分包构建
npm run build

# 全 Workspace 单元测试（panedb-core / panedb-sql / panedb-storage / panedb-drivers / panedb-mcp）
cargo test --workspace

# 零警告静态检查
cargo clippy --workspace --all-targets -- -D warnings
```

### 打包 Windows 正式安装包（NSIS + MSI）与 MCP stdio 桥接程序
```powershell
# 构建独立 MCP stdio 桥接可执行文件（target/release/panedb-mcp-bridge.exe）
cargo build --release -p panedb-mcp --bin panedb-mcp-bridge

# 打包 Windows NSIS (.exe) 与 MSI (.msi) 安装包
npm run tauri build
```

---

## AI MCP 客户端接入

1. 在 PaneDB 顶部工具栏点击 **MCP** 打开 **AI MCP 审批中心**，启动内置服务。
2. 在连接配置中勾选需要向 AI 暴露的数据库（生产环境默认关闭，且强制脱敏）。
3. 在「MCP 服务与接入」页一键复制 **Streamable HTTP 配置** 或 **stdio 桥接配置（`panedb-mcp-bridge.exe`）** 粘贴至 Claude Desktop / Cursor / Windsurf 等支持 MCP 的客户端。
