see @AGENTS.md

# Agent workflow rules（agent 工作流长期规则；项目规范见 AGENTS.md / docs/，任务历史见 docs/archive/）

- **行尾**：本仓库 LF/CRLF 混杂。任何编辑后先比对 `git diff --stat` 与语义 diff（`git diff --ignore-cr-at-eol`）；发现整文件行尾翻转，先按 HEAD 方向归一化再冻结/提交。
- **REXT 集成测试**：`REXT_SAMPLE_ZIP=<样本zip> cargo test rext_sample -- --include-ignored`（默认 ignored，无环境变量时自动跳过；单元测试直接 `cargo test rext`）。
- **并行子代理下的 checkpoint 提交**：commit 草稿按 in-scope 代理预选改动，提交前必须逐文件核对选择集，防止卷入其他在飞子代理的 WIP。
