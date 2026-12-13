see @AGENTS.md

# Agent workflow rules（agent 工作流长期规则；项目规范见 AGENTS.md / docs/，任务历史见 docs/archive/）

- **行尾**：本仓库 LF/CRLF 混杂。任何编辑后先比对 `git diff --stat` 与语义 diff（`git diff --ignore-cr-at-eol`）；发现整文件行尾翻转，先按 HEAD 方向归一化再冻结/提交。
- **REXT 集成测试**：`REXT_SAMPLE_ZIP=<样本zip> cargo test rext_sample -- --include-ignored`（默认 ignored，无环境变量时自动跳过；单元测试直接 `cargo test rext`）。
- **并行子代理下的 checkpoint 提交**：commit 草稿按 in-scope 代理预选改动，提交前必须逐文件核对选择集，防止卷入其他在飞子代理的 WIP。untracked 过程文件（diff 快照、TASK 等）的 `drop()` 不生效——用 `d.only(*paths)` 限定范围；被多个代理改过的文件默认按代理拆 hunk 会漏行——显式 `d.take(path)` 全文件展开；提交后用 `git show --stat` + 关键符号 grep 复核完整性。
- **Tauri 2 命令模型**：可能超过几十毫秒的命令一律 `async fn`——同步命令在 webview IPC 调度线程内联执行，长耗时探测（tasklist 等）会冻结整个 UI。长耗时系统探测必须带可注入时钟的 TTL 缓存或走 `spawn_blocking`；跨命令共享的探测结果按进程全局语义缓存（探测的是"进程是否在跑"，与 game_dir 无关）。
