# Task: REXT 插件管理 CP4+CP6 —— EXE 补丁与 VERSIONINFO、gameFiles/RExtCore 生命周期、打包器

- Risk: 高 —— EXE 补丁/恢复与 VERSIONINFO 写入是全项目最高风险代码路径；本任务全部测试在沙箱合成 fixture 上进行，绝不触碰真实游戏目录；真实 EXE 上的端到端验证需用户单独授权后另行执行
- Commit policy: auto（沿用）
- Branch: feature/rext-plugins（延续）
- 依据：v0.7 spec §5.1/§8/§9.4–9.7/§9.13/§9.14；CP1–CP5 已提交（bd2d337、b739c68、6fabab4、78a44ad、f9d56fd、111a98d）
- golden 参考：仓库根样本 zip（installed/rwr_game.exe 补丁后样本 + build_report 指纹 `22743f71…4b27` + originalGameSha256 `303fdba4…8fec`）；样本 .rextpkg 时间戳为确定性 1980-01-01

## Goal

补齐 v0.7 规范中工具箱剩余全部能力：PE 读取与节区指纹（§8.3）、EXE 补丁应用（§8.2）、VERSIONINFO 四 Tag 写入（§8.4）、EXE 状态识别（§8.5）、gameFiles 安装（§6.5/§9.8）、RExtCore 安装/禁用/启用/卸载生命周期命令（§9.4–9.7，含原版 EXE 备份与恢复）、`.rextpkg` 打包器（§9.14，注释保留回填 + 确定性时间戳）。全部在沙箱 fixture 上验证。

## Scope

必须完成：
- CP4a PE 与指纹（src-tauri/src/rext/pe.rs）：
  - DOS/COFF/可选头/节区表最小读取（stdlib 级，无 PE 库依赖）；§8.3 指纹算法（`RWR-PATCHED-SECTIONS-v1\0` + 非 .rsrc 节区编码）；golden 断言：样本补丁后 EXE 实算 == `22743f71e8412bfca0d817234bff74abcc53398a0af8f3739280337c82934b27`（可选集成测试，REXT_SAMPLE_ZIP 启用；常规单测用合成 PE fixture 硬编码向量）
  - EXE 状态识别（§8.5）：原版（SHA-256 命中）/受管理修改版（四 Tag 完整）/未知（阻断）
- CP4b 补丁与 VERSIONINFO（src-tauri/src/rext/patch.rs + versioninfo.rs）：
  - §8.2 补丁应用：定长覆盖、FOA 升序、范围/互不重叠校验、base64 解码非空
  - §8.4 VERSIONINFO：从零构建 RT_VERSION 资源树（OriginalSha256/SectionFingerprint/GameVersion/PatchedTimestamp）并写入 .rsrc——支持原 EXE 无 VERSIONINFO（样本实测如此，仅图标）与已有 VERSIONINFO 两种情况；写入后节区指纹必须不变（.rsrc 排除在指纹外的性质；在样本补丁后 EXE 上做不变性测试）
  - PE 完整性维护：.rsrc 增长时节区表/后续节区 raw 偏移的修正、文件布局一致性
- CP4c gameFiles 与 RExtCore 生命周期（installer.rs 扩展 + commands.rs 接线）：
  - gameFiles 安装（§6.5 目标规则已在 manifest 校验；安装时逐文件落盘 + 卸载时 §9.12.3 哈希对比恢复）
  - RExtCore 安装（§9.4）：原版/受管理判定（§8.5）、原版备份、staging 应用 patchInfo、写 Tag、指纹回填安装目录 manifest、ogre_init.cfg 生成（§5.1 固定内容）、空 plugins.yaml 初始化
  - RExtCore 禁用/启用（§9.5，要求子插件全部禁用、原版恢复/重新补丁）与卸载（§9.7）；更新（§9.6）不含（需要新旧两版 fixture 联动，归后续真实验证阶段，注释声明）
  - commands.rs：rext_install_core / rext_uninstall_core（§9.2 游戏锁同样适用）
- CP6 打包器（src-tauri/src/rext/pack.rs + 命令 rext_pack）：
  - §9.14：输入插件工程目录 → 校验（复用 manifest/package 校验）→ 回填 sha256（YAML 标量级更新，保留注释与排版）→ 确定性 ZIP 时间戳（1980-01-01，对齐样本）→ `<name>-<version>.rextpkg`
  - golden round-trip：从样本 zip 提取 EnhancedUX 包内容重打包，字节级对比原包（确定性时间戳使该对比可行）

明确不做：
- 真实游戏目录/真实 EXE 上的任何执行（用户后续授权后经 UI 使用）
- RExtCore 更新流程（§9.6，注释声明后续）
- Workshop 下载；UI 面改动仅限 commands 新增的接线（rext_install_core/uninstall_core 按钮可在现有页面加，最小化）
- VERSIONINFO 签名/防篡改（spec §12 明确不做）

## Decisions

- PE 解析手写最小实现（节区表 + 资源目录遍历），不引入 goblin/pelite——spec 只需节区表与指纹（2026-12-06 实算已验证 stdlib 可行）
- VERSIONINFO 写入策略：优先原位利用 .rsrc 现有空隙重建资源目录；空间不足则扩展节区并修正后续节区 raw 偏移；写入后必须复算指纹并断言不变
- 打包器时间戳固定 1980-01-01（对齐样本管线，使 golden 对比可行）
- gameFiles 安装从 `unsupported_feature` 改为完整实现（CP4 范围内完成 §6.5/§9.12.3）
- 真实 EXE 端到端（用户游戏目录）不在本任务：开发验证 = 合成 PE fixture + 样本补丁后 EXE 的指纹不变性；真实路径属用户使用行为，首次使用前建议用 Steam 校验恢复原版（§8.5/§9.15）

## Acceptance

成功路径：
- 合成 PE fixture（含 .rsrc/.reloc 多节区）经补丁+Tag 写入后：FOA 写入点字节正确、四 Tag 可被标准 VERSIONINFO 解析读取、节区指纹等于预期（计算自补丁后节区）
- 样本补丁后 EXE 加 Tag：节区指纹保持 `22743f71…4b27`（可选集成测试）
- 合成原版 EXE + 合成 core 包 → rext_install_core：EXE 补丁写入、Tag 就位、原版备份存在且哈希==originalExeSha256、ogre_init.cfg/空 plugins.yaml/Configs/Logs 落盘、安装目录 manifest 指纹已回填
- disable core → EXE 恢复原版字节；enable core → 重新补丁+Tag；uninstall core → EXE 原版 + RExtCore 目录删除（子插件已禁用前置）
- gameFiles：IMExt 形态包（字体文件）安装落盘到游戏相对路径；卸载时哈希等于安装值→恢复备份、已被修改→不覆盖并记录冲突
- 打包器：fixture 工程目录 → 产出 .rextpkg → 用现有 validate_package 校验通过；EnhancedUX 样本 round-trip 字节级一致
失败/边界路径：
- 未知修改版 EXE（无 Tag 且哈希不匹配任何已知原版）→ install_core 阻断
- FOA 越界/重叠/非升序 patchInfo → 拒绝；Tag 写入空间不足且扩展失败 → 结构化错误
- 禁用 core 时存在已启用子插件 → 阻断；原版备份缺失/哈希不符 → 阻断（§9.7）
- 打包器：patchInfo 的 plugin 包拒绝；entryDll 缺失/多个 DLL 声明冲突；目标路径违规
不允许发生：
- 测试写盘逃出 temp_dir；任何测试读取/写入真实游戏目录
- 补丁/Tag 写入后节区指纹变化（除预期补丁本身外）
- 静默放宽 Acceptance

## Evidence

- 自动检查：`cargo test`（全绿，含 pe/patch/versioninfo/pack 新测试）；`cargo test rext_sample -- --include-ignored`（REXT_SAMPLE_ZIP，含指纹 golden 与 round-trip）；`cargo clippy --all-targets -- -D warnings`；`cargo fmt --check`；前端如有接线改动 `pnpm build` + UI grep
- 人工检查：真实游戏 EXE 的首次补丁由用户执行（单独授权，建议先 Steam 校验）
- 高风险 diff（必须人工阅读，列出区域）：patch.rs 补丁应用主函数、versioninfo.rs 资源树构建与 .rsrc 布局修正、installer.rs 的 RExtCore 安装/禁用/卸载事务

## Checkpoints

- [x] 1. PE 与指纹：pe.rs + 状态识别 + 合成 fixture 单测 + 指纹 golden（样本可选集成）
      证据：cargo test 全绿（pe 20 测试含逐前缀零 panic 矩阵）｜ commit：76b5e1b
- [x] 2. 补丁与 VERSIONINFO：patch.rs + versioninfo.rs + 样本指纹不变性测试
      证据：cargo test 全绿（样本加 Tag 指纹保持 22743f71…）｜ commit：b5bee0d
- [x] 3. gameFiles + RExtCore 生命周期 + 命令接线：installer/commands 扩展 + e2e 沙箱测试
      证据：cargo test 全绿（16 条 core 生命周期/事务回滚/游戏锁测试）｜ commit：6707d2b
- [x] 4. 打包器：pack.rs + rext_pack 命令 + round-trip golden
      证据：cargo test 全绿（23 pack 测试）+ EnhancedUX 样本 round-trip 条目级一致（REXT_SAMPLE_ZIP 集成 3 passed）｜ commit：bb10887

## Pitfalls

（继承归档 pitfalls；新增见下）
- 样本无原版 EXE：补丁应用无法用真实前后对验证 → 合成 PE fixture + 样本补丁后 EXE 的「加 Tag 指纹不变」测试补位
- 补丁写入可命中 PE 头区域（样本 foa 616 即节区表头）→ 实现不得做节区语义解释，仅范围+重叠检查
- .rsrc 不是最后一个节区（样本中 .reloc 在后）→ .rsrc 扩展必须平移 .reloc 并修正节区表

## Sources

- spec §5.1/§8 全部/§9.4–9.7/§9.12.3/§9.13/§9.14
- 已验证指纹算法记录（CP1 实算 == build_report）；样本 .rsrc 实测（仅 RT_ICON/RT_GROUP_ICON，无 VERSIONINFO）
- `src-tauri/src/rext/{installer,commands,manifest,package}.rs` 现有 API 与测试 fixture 模式
