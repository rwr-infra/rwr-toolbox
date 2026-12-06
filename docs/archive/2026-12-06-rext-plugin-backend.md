# REXT 插件管理后端（协议 / 扫描 / 安装事务）

- 日期：2026-12-06
- 风险：高（目标为用户游戏目录内插件事务；本任务全程沙箱，未触碰真实游戏目录）
- Commits：bd2d337（CP1 协议层）→ b739c68（CP2 扫描与状态）→ 6fabab4（lint 基线修复）→ 78a44ad（CP3 安装事务）
- 相关 ADR：无（决策均记录于 TASK Decisions，见 `docs/tasks/…/TASK.md` 归档前版本与本文）
- 依据规范：`../rext-sdk/docs/RExt插件分发、安装与加载方案.md` v0.7
- golden 样本：仓库根「插件化打包示例文件…261205.zip」（4 个 .rextpkg + installed/ 树 + build_report）

## 结果

工具箱获得经真实样本验证的 REXT 插件管理 Rust 后端（`src-tauri/src/rext/`，未接 Tauri 命令与 UI）：`.rextpkg`/manifest 严格解析校验、strict X.Y.Z 与 §7.3 兼容判断、依赖区间匹配、游戏/Workshop 扫描与状态推导、plugins.yaml 原子读写、§9.3 事务骨架（staging/备份/journal/回滚）与子插件安装/启用/禁用/卸载。147 测试（146+1 样本集成）；全 crate clippy/rustfmt 干净。

## 关键决策

| 决策 | 原因 | 否决方案及原因 |
| --- | --- | --- |
| 接受未加引号的版本标量 | 样本是 SDK 管线实际输出，严格执行拒收全部现有包 | 严格执行 §6.1 引号规则 |
| YAML 用 yaml-rust2 事件级校验 | 需拒绝 alias/anchor/多文档/重复 key，serde 层表达不了 | serde_yaml（停止维护且无法查重复 key） |
| 依赖区间只接受 `> >= < <=` + strict X.Y.Z | spec 未定义算子集，取 fail-closed | 接受 semver crate 全语法（^ ~ 等）过宽 |
| `.rextpkg` 资源上限 10k 条目 / 256 MiB / 1 GiB | DiffB 高严重度：解压炸弹可 OOM 校验进程 | 无上限 |
| 「安装并启用」= 两个顺序事务 | §9.8 末尾原文；启用失败保留 installed | 原子组合事务（spec 无此语义） |
| 卸载删除 defaults/<name> 模板 | §9.12 step 6 原文；主线程派发指令曾写错，以 spec 为准 | 保留模板（违反 spec） |
| 安装校验反向依赖区间 | 已装 A 依赖 B 区间时装区间外 B 会破坏 A | 只查前向依赖 |
| 事务回滚=精确同步恢复 | created_dirs 条件反向曾致嵌套目录残留 | 仅恢复备份内条目 |
| gameFiles 安装归 CP4+（unsupported_feature） | 与真实游戏目录写入同授权门 | CP3 内实现（超出沙箱边界） |

## 确立的规范

- `src-tauri/src/rext/` 子模块组织；错误一律结构化枚举（`code()` 原因码 + `spec_ref()` 章节），禁止裸字符串错误
- 所有 rext 测试只在 `std::env::temp_dir()` 沙箱写盘（`sandbox()` helper 断言前缀），fixture 全合成零二进制入库；真实样本走 `REXT_SAMPLE_ZIP` 可选集成测试（`#[ignore]`）
- 名称/路径匹配一律大小写不敏感（Windows 语义），输出保留原始大小写
- plugins.yaml 是工具箱唯一写入的生成文件：完整重生成、临时文件+同卷原子替换、不保留注释
- 节区指纹 golden 向量（build_report `22743f71…4b27`）留存在 CP1 实算验证记录中，CP4 实现时直接复用为测试断言

## Pitfalls

- **编辑工具会整体翻转既有文件行尾（双向）**：每次编辑后必查 `git diff --stat` 与语义 diff（`--ignore-cr-at-eol`）是否一致，不一致先归一化再冻结；仓库行尾混杂（部分 LF 部分 CRLF）是根因
- **commit 草稿按 in-scope 代理预选**：并行 implementer 在写文件时提交其他 checkpoint，必须逐文件核对选择集（曾把 CP3 WIP 卷入 CP2 提交，经用户豁免 soft reset 重建）
- **样本与 spec 偏差**：manifest 版本未加引号、依赖区间单比较器、补丁后 EXE 无 VERSIONINFO（Tag 写入是工具箱职责，CP4）；补丁写入可命中 PE 节区表头（foa 616），工具箱不做语义解释只做范围+重叠检查
- **样本缺原版 EXE**：补丁应用只能合成 PE fixture 测试；加 Tag 后节区指纹不变（.rsrc 排除在指纹外）可用于补丁后样本上的验证
- **gpg 签名在非交互环境会超时**（commit.gpgsign=true，agent 缓存过期）：需用户解锁后重试

## 剩余风险 / 后续

- CP4+：EXE 补丁 + 节区指纹回填 + VERSIONINFO 四 Tag（需原版 EXE，样本只有补丁后版；需显式授权触真实游戏目录）
- CP5：Tauri 命令层 + 前端 `features/rext/` UI + **游戏安装锁/游戏未运行检查（§9.2 step 7，已声明）** + 错误码 i18n 映射
- CP6：`.rextpkg` 打包器（§9.14，含注释保留的 sha256 回填）
- 已接受的债：成功提交后 Committed journal 与长期 backups 累积（CP4 状态库清理策略）；提交后 journal 残留 Prepared 的歧义由 CP4 恢复流程消解；`#[cfg(unix)]` 故障注入分支未在 Linux 实测；items/weapons 双表格合并债与本任务无关仍悬
- 仓库行尾混杂建议加 `.gitattributes`（全局策略变更，影响面大，单独任务处理）

## 指针

- `src-tauri/src/rext/{mod,manifest,compat,package,state,scanner,installer}.rs`
- TASK（含完整 Decisions/Pitfalls）：`docs/tasks/2026-12-06-rext-plugin-backend/TASK.md`（归档确认后删除）
- 高风险人工复核点（建议阅读）：`installer.rs` 事务核心 `commit()`/`rollback_from_journal()`（约 :600-750、:1850-1950）与 `restore_directory_exact`
