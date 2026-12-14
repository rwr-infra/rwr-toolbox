# REXT 反馈第二轮（配置回填 / 备份上限 / Core 更新 / 玩家友好错误）

日期：2026-12-14 ｜ 分支：`feature/rext-plugins` ｜ 提交：`2737944` → `6ca5275` → `52c6337` → `2d10a76`

## 目标与结果

修复用户第二轮 4 项反馈：玩家友好错误文案（7 码 zh/en 重写 + broken reasons/扫描警告本地化渲染）、配置缺键深合并回填、事务备份保留上限（设置页可配）、RExtCore 同基线更新（§9.6，含 disabled 分支与跨基线玩家友好错误）。最终 `cargo test` 329+5、双 zip 样本 4/4、全链检查绿。

## 关键决策及原因

| 决策 | 原因 |
|---|---|
| #1 配置深合并丢注释被接受；仅"确实补键"才重写 | yaml-rust2 不保留注释；幂等守卫（内存结构 diff 决定写入）使无补键的卸载重装完全不动文件字节 |
| 空文档（空文件/`---`/null）视为待回填 | 用户空配置 = 未做任何定制，回填默认完全合理；yaml-rust2 0.10.4 把三种形式都解析为非 Hash，需显式归一 |
| #2 上限做成设置页字段（默认 20，UI 5-500） | 用户明确要求可设置；original 备份是恢复基准永不清理；txid 含 hash 不可排序 → 按 mtime；prune 核心为纯函数（注入 mtime）保证可测 |
| #3 范围锁定同基线 + disabled 分支 | 跨基线更新需 SDK 出新基线包才能验证；§9.6 步骤 3（备份==新声明校验）天然阻断，错误码 `installer.exe_baseline_changed` 接玩家文案 |
| §9.6 步骤 4 显式补启用插件 originalExeSha256 预检 | 同基线下按传递性冗余，但消除字面 spec 偏差（一致性审查发现） |
| §9.6 步骤 5（依赖/冲突/顺序重算）不实现 | 同基线更新不改变任何插件清单，重算无对象；TASK Acceptance 5 明文禁止更新改变 plugins.yaml 顺序——与 spec 冲突时 TASK 优先 |
| #4 EXE 被改文案玩家化 | 指纹/VERSIONINFO/摘要等专业词从 headline 移除，保留为次要行；broken reasons/扫描警告复用 `errorHeadline` 目录（RextWarning = RextError 类型同构） |

## 确立的规范/约定

- **YAML 合并模式**（config 回填）：双方 parse（单文档）→ 用户节点克隆递归合并（用户标量/序列优先）→ **内存结构 diff** 决定是否写 → 写经 `stage_bytes`+`replace_file` 入事务。emit/reparse 失败 → 保留（不写不可往返字节）。锚点/别名：loader 已解析，emitter 写展开形式（重写时内联复制，一次性）。
- **报告三分类**：`config_installed` / `config_merged` / `config_preserved` 贯穿 InstallReport/CoreInstallReport/视图/TS 模型。
- **备份保留**：`rext_prune_backups(game_dir, limit)`，prune 核心为纯函数 `prune_oldest(candidates: &[(PathBuf, SystemTime)], limit)`（mtime 注入可测）；`original/` 大小写不敏感排除；失败收集进报告不阻断；limit 钳制下限 1；前端 fire-and-forget（失败仅 console.warn）。
- **core 更新语义**：同版本 → 拒绝（引导重装修复）；降级允许；预检在事务前零写入；事务内备份旧 core 目录（`delete_path` 归档语义）；disabled 分支 EXE/ogre 字节级不动。
- **玩家友好错误**：headline 禁止专业术语（指纹/VERSIONINFO/摘要/Tag）；后果+行动句式（等待 RExtCore 更新 / 校验完整性 / 重装核心）；broken reasons 与扫描警告同享 headline 目录。

## 已确认的 Pitfall

- 子代理 stage 字符串不可信：CpC2Impl 报告 "no code edits yet" 实际已完成全部编辑；CpDImpl 卡同一 stage 1 小时实际 +1123 行。**判断进展以 `git diff --stat` 为准**，停滞判定前先看 diff。
- 测试夹具的插件 `originalExeSha256` 写死 `SHA_EXE` 常量，而 `game_with_original_exe` 用动态哈希——同基线预检会挡住这类异构夹具，需 replace 对齐（TC-CU 夹具已修）。
- GPG 签名缓存极短：每次 commit 都可能要重新解锁；用户手动预热（终端 `echo test | gpg --clearsign`）后提交可成功。
- `PathBuf::join` 不转换字符串内嵌 `/`（BACKUPS_REL bug 前科）——传给 OS shell 的路径必须经 `native_separators`。

## 剩余风险与后续建议

- §9.6 步骤 5（依赖/冲突重算）按 TASK 优先未实现——若未来版本允许更新改变插件清单语义需重审。
- core 更新的真实场景验证（作者改版本重打包 → 工具箱更新）建议在 SDK 群发布后跑一次；样本包内 RExtCore-1.2.2→2.0.0 恰是同基线对，可作手工验证材料。
- prune 在 refresh 前以 microtask 竞争（fire-and-forget），UI 可能短暂显示 pre-prune 状态（审查裁定可接受）。
- items/weapons 等其他同步 Tauri 命令仍有 IPC 阻塞模式（前轮遗留）。

## 指针

- TASK：`docs/tasks/2026-12-13-rext-feedback2/TASK.md`（归档后删除）
- 关键文件：`installer.rs`（`update_rext_core`、`plan_config_files`+合并、`incompatible_enabled_plugins`）、`commands.rs`（`rext_update_core`、`rext_prune_backups`）、`settings.service.ts`（`rextBackupLimit`）、`rext.component.ts`（`errorHeadline` 复用）
- 相关归档：`docs/archive/2026-12-13-rext-ux.md`（第一轮）、`docs/archive/2026-12-07-rext-cp4-cp6.md`（后端基线）
