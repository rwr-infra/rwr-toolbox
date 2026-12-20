see @AGENTS.md

# Agent workflow rules（agent 工作流长期规则；项目规范见 AGENTS.md）

> `docs/`（计划、归档、UI 规范）是维护者本地笔记，已 gitignore，不在仓库中；任务历史仅本地保留。

- **行尾**：`src` 已统一 LF 且保持 Prettier 干净（`pnpm format:check`）；全局 git 为 `core.autocrlf=false` + `core.eol=lf`，提交不做自动转换。`src` 改动后保持 LF 并跑 `pnpm format:check`。
- **跨端 JSON 契约**：Rust/TS 共享的 JSON 字段必须显式 serde `rename_all`/alias，校验后返回规范化 JSON，避免新旧字段并存写盘。
- **Linux 主题检测**：`tao` 的 `window.theme()` 在缺少 xdg portal 时可能恒返回 Light，保留 `gsettings` 优先，勿用 window.theme 覆盖 Linux。
- **REXT 集成测试**：`REXT_SAMPLE_ZIP=<样本zip> cargo test rext_sample -- --include-ignored`（默认 ignored，无环境变量时自动跳过；单元测试直接 `cargo test rext`）。
- **并行子代理下的 checkpoint 提交**：commit 草稿按 in-scope 代理预选改动，提交前必须逐文件核对选择集，防止卷入其他在飞子代理的 WIP。untracked 过程文件（diff 快照、TASK 等）的 `drop()` 不生效——用 `d.only(*paths)` 限定范围；被多个代理改过的文件默认按代理拆 hunk 会漏行——显式 `d.take(path)` 全文件展开；提交后用 `git show --stat` + 关键符号 grep 复核完整性。
- **Tauri 2 命令模型**：可能超过几十毫秒的命令一律 `async fn`——同步命令在 webview IPC 调度线程内联执行，长耗时探测（tasklist 等）会冻结整个 UI。长耗时系统探测必须带可注入时钟的 TTL 缓存或走 `spawn_blocking`；跨命令共享的探测结果按进程全局语义缓存（探测的是"进程是否在跑"，与 game_dir 无关）。
- **子代理停滞判定与 GPG**：判断子代理进展以 `git diff --stat` 为准，不采信其 stage 字符串（曾两次 stage 显示"未编辑"实际已完成全部工作）；杀掉看似停滞的代理前先查 diff。GPG 签名缓存极短，连续超时后请用户在终端手动 `echo test | gpg --clearsign` 预热再提交。
