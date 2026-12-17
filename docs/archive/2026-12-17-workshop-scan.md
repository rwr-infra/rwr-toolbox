# Steam 创意工坊自动扫描（RWRMI + REXT 共用）

## 目标与结果

玩家订阅的 RWR 创意工坊内容无需手动选目录即可被工具箱发现：RWRMI 安装页列出已订阅工坊模组并支持一键安装；REXT 从工坊 item 首层发现 `.rextpkg`。库发现覆盖 `libraryfolders.vdf` 中的全部 Steam 库。361 Rust 测试 / 5 ignored 全绿，`pnpm build` 与 i18n 834 键对齐通过。

## 关键决策

- **D1（用户）RWRMI 侧「展示 + 一键安装」**，复用既有 `backup` + 缓存 zip 流程，覆盖前可回滚。
- **D2（用户）REXT 只认 item 第一层 `.rextpkg`**（规范 §9.2），不递归——递归会把模组内部同名文件误判为插件包。
- **D3（用户）读 `libraryfolders.vdf` 扫所有 Steam 库**。
- **D6（用户）一键安装只复制 `media/`**：工坊 item 常含截图、xls、其它目录，全部复制会污染游戏目录。代价是根目录散落文件的模组（本机 `852541726/stage_invasion.as` 这类）不会被装全，UI 上以「只复制 media/」的提示说明。
- **D7（实现决策）`game_library_roots` 先判定 `<lib>/steamapps/common/<Game>` 布局，再合并「游戏自身库 + 平台 Steam 根」**。最初实现无条件合并平台根，被两个既有 REXT 扫描测试当场抓住：沙箱夹具会继承开发机的真实工坊内容。修正为「不在 Steam 布局内 → 返回空」。

## 本任务确立的约定

- **app id 单一来源**：`steam_library::RWR_APP_ID`（"270150"），`steam_launch` 与 REXT 推导都引用它。测试夹具里的 `336640` 是合成 appmanifest，不参与真实路径。
- **REXT 推导的 app id** 优先取 `appmanifest_<id>.acf` 中 `installdir` 等于游戏目录名的那个；找不到才回退 `RWR_APP_ID`。
- **工坊扫描三类结果**：`Rext`（首层 `.rextpkg`）/ `Rwrmi`（首层 `media/`）/ `Other`；RWRMI 列表丢弃「Rext 且无 media」的项（那是 REXT 的管辖范围）。
- **安装安全性**：只遍历 `media/`，逐组件校验相对路径（非 `Normal` 组件即拒绝），符号链接跳过，目标目录不存在直接报错而不创建。

## Pitfalls

- **`game_library_roots` 不能用机器上任意 Steam 安装**：测试夹具一旦被真实工坊内容污染，本机装了什么就决定测试结果。必须由游戏自身库 + 其 `libraryfolders.vdf` 决定。
- **i18n 与 TS 模型文件行尾**：`cat >>` 追加会把 LF 文件写成混合行尾（`mod.models.ts` 曾 112 CRLF / 130 LF），`git diff` 显示 232 行改动。脚本改 JSON 后需还原 CRLF，TS 文件需还原 LF。
- **`appmanifest` 匹配必须比对 `installdir`**：只按「目录存在」匹配会在多游戏库下选中错误 app id（中途版本的缺陷，已修）。

## 剩余风险 / 后续

- 工坊 item 根目录散落文件的模组（非 `media/`）不会被安装；若将来要支持，需要按扩展名白名单而非整目录。
- 大 item（本机最大 102MB）复制是同步 `fs::copy`，未做进度上报；极端情况下安装按钮会有可感知停顿。
- `Rext` 分类只看首层；某些作者把 `.rextpkg` 放进 `media/` 则既不被 REXT 发现、也会在 RWRMI 侧显示为「无模组文件」。
- `workshop_item_updated_times` 仅作展示元数据，未参与「是否需要更新」判断。

## 指针

- 后端：`src-tauri/src/steam_library.rs`（库发现 + item 扫描 + ACF）、`src-tauri/src/rwrmi.rs`（`rwrmi_scan_workshop` / `rwrmi_install_workshop_item` / `rwrmi_open_workshop_item`）、`src-tauri/src/rext/scanner.rs`（`derive_workshop_dirs`）
- 前端：`src/app/features/mods/install/*`、`src/app/features/mods/services/mod.service.ts`、`src/app/shared/models/mod.models.ts`
- Commit：`904ada7`（CP1）、`551024c`（CP2）、`e61492f`（CP3）、`4d4162d`（后端命令）、`ea5960f`（前端）
- TASK：`docs/tasks/2026-12-17-workshop-scan/TASK.md`
