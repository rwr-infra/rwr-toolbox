# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.8.2] - 2027-01-02

### Fixed

- **REXT double vertical scrollbar & blank bottom area**: anchored the screen-reader live region (`p.sr-only`) inside `<section class="panel relative">` in `src/app/features/rext/rext-available-panel.component.html` (`top-0 left-0`), switched the outer shell `div.flex.h-screen` and `<main>` in `src/app/app.component.html` from `overflow-hidden` to `overflow-clip`, and added `relative` to `[data-main-scroll]`. Previously, an unanchored `sr-only` element could escape to `<body>` and allow `scrollIntoView()` / focus to shift the shell upward, leaving a second outer scrollbar and blank space below the footer.
- **REXT config files preserved byte-for-byte on install/update**: removed automatic YAML deep-merge backfill (`yaml-rust2`) from `src-tauri/src/rext/installer/game_files.rs` and dropped the unused `config_merged` / `configMerged` report fields. Existing plugin and `RExtCore` configuration files are now kept verbatim — preserving comments, formatting, key order, and third-party YAML parser compatibility (no leading `---` document marker and no premature `Schema Version` writes) — while `.rext-manager/defaults/<name>/<version>/` continues to refresh on every install or update.

### Internal

- Added `assertNoDocumentVerticalOverflow()` in `e2e/fixtures.ts` and a `/mods/rext` Playwright regression test in `e2e/navigation.spec.ts` exercising the `Jump to packages` `scrollIntoView()` path while verifying `window.scrollY === 0`, `shell.scrollTop === 0`, `main.scrollTop === 0`, and footer alignment.
- Replaced REXT config auto-merge unit tests in `src-tauri/src/rext/installer/tests.rs` with byte-for-byte preservation tests covering missing-key configs with comments, blank files, and `RExtCore` updates.

### 中文

**修复**

- **REXT 插件页双垂直滚动条与底部大片空白**：在 `src/app/features/rext/rext-available-panel.component.html` 的 `<section class="panel relative">` 内锚定读屏通知元素（`p.sr-only top-0 left-0`），并将 `src/app/app.component.html` 中外层壳 `div.flex.h-screen` 与 `<main>` 的 `overflow-hidden` 改为 `overflow-clip`、为 `[data-main-scroll]` 增加 `relative`。此前未锚定的 `sr-only` 元素会逃逸至 `<body>`，在 `scrollIntoView()` / 聚焦跳转时顶走整个壳层，造成外侧出现第二条滚动条且底栏下方留白。
- **REXT 安装/升级时原样保留已有配置文件**：移除 `src-tauri/src/rext/installer/game_files.rs` 中的 YAML 自动深合并回填（`yaml-rust2`），并清理未使用的 `config_merged` / `configMerged` 报告字段。已有插件与 `RExtCore` 配置文件现在逐字节保留，不再丢失注释/空行/键顺序、不再产生首行 `---` 标记或提前写入 `Schema Version`（兼容较旧的第三方 YAML 解析器）；`.rext-manager/defaults/<name>/<version>/` 仍会在每次安装或升级时正常刷新。

**内部**

- 在 `e2e/fixtures.ts` 新增 `assertNoDocumentVerticalOverflow()`，并在 `e2e/navigation.spec.ts` 新增 `/mods/rext` 回归测试，实测点击 `Jump to packages` 触发 `scrollIntoView()` 后 `window.scrollY`、`shell.scrollTop`、`main.scrollTop` 保持为 `0` 且底栏紧贴视口底部。
- 将 `src-tauri/src/rext/installer/tests.rs` 中原配置自动合并单测替换为逐字节保留测试，覆盖缺键含注释文件、空文件及 `RExtCore` 升级场景。

## [0.8.1] - 2026-12-31

### Fixed

- **`/data` package multi-select trigger contrast**: scoped `bg-input-surface`, `border`, and `border-subtle` on the package filter button in `src/app/features/data/shared/package-multi-select.component.html` strictly to the unselected state (`selectedKeys().length === 0`). Previously, `@layer utilities` `bg-input-surface` overrode daisyUI's `btn-primary` background while leaving inverted `--color-primary-content` text, making the selected package label invisible in both light and dark themes.

### Internal

- Added `btn-surface-override` static rule to `scripts/check-ui.mjs` (comment-stripping with preserved line numbers, quote-aware opening tag scanning, exact class token matching) to forbid mixing unconditional `bg-input-surface` with semantic `btn-*` classes on `<button>` / `<a>`.
- Added light and dark Playwright E2E regression tests in `e2e/navigation.spec.ts` verifying `html[data-theme]`, `btn-primary` class toggling, and settled post-transition contrast (`>= 4.5:1`) when selecting and clearing packages on `/data`.

### 中文

**修复**

- **`/data` 多选包过滤按钮选中后文字不可见**：在 `src/app/features/data/shared/package-multi-select.component.html` 中将 `bg-input-surface`、`border` 与 `border-subtle` 限制为仅在未选中态（`selectedKeys().length === 0`）生效。此前 `@layer utilities` 中的 `bg-input-surface` 会压制 daisyUI `btn-primary` 背景色，但保留反色文字 `--color-primary-content`，导致浅色与深色主题下选中包名/数量后完全看不见。

**内部**

- 在 `scripts/check-ui.mjs` 新增 `btn-surface-override` 静态规则（保留行号剔除注释、引号感知标签扫描、精确 class token 匹配），禁止 `<button>` / `<a>` 将无条件 `bg-input-surface` 与语义 `btn-*` 类混用。
- 在 `e2e/navigation.spec.ts` 新增浅色与深色双主题 Playwright E2E 回归用例，校验 `html[data-theme]`、`btn-primary` 类切换，以及在 `/data` 选中与清空包后 CSS 过渡完成时的真实对比度（`>= 4.5:1`）。

## [0.8.0] - 2026-12-31

### Added

- **Local single-player saves viewer (`/saves`)**: inspect local single-player savegames with real playtime (`profileStats.timePlayedSecs`), locale-aware datetimes, folder reveal, and a right slide-in detail drawer aligned with `/data`.
- **Offline map preview**: click the eye button on `/servers`, `/saves`, or `/dashboard` to open a local offline map preview modal with zoom, pan, and reset (symlink-contained and size-capped at `16 MiB`).
- **Steam Workshop `media/packages` auto-discovery & summary**: automatically detects unpacked Workshop game packages (respecting `disabledWorkshopItems` and `workshopScanEnabled`), excludes `.rextpkg`-only items, and displays a collapsible per-item resource summary (packages, weapons, items, maps, files, size) on `/data`.
- **Data table multi-select package filter & `packageName` column**: filter Weapons and Items across base game and multiple Workshop packages with a searchable multi-select dropdown scoped by `${sourceDirectory}::${packageName}` (handles duplicate package names across mods).
- **REXT batch install, config/log viewer & update guidance**:
  - Multi-select batch install in Available Packages with dependency-aware handling and localized errors.
  - Per-plugin config/log viewer modal (`rext_open_plugin_dir`, bounded reads, symlink guards, empty-file copy disabled).
  - Optional `manifest.yaml` `description` support (plain text or locale map, 4 KiB cap, quoted null-like strings preserved) rendered across Core, Installed Plugins, and Available Packages via a memoized `rextDescription` pipe with regional variant fallback.
  - Zoomable, focus-trapped REXT preview lightbox (`50%–400%`, wheel zoom, double-click `100% ↔ 200%`, `Escape` yields to shell overlays).
  - Dashboard REXT update notice/badge and `/mods/rext` top update banner with **Update all** / **Update compatible packages** preserving disabled states.
  - Package row actions now distinguish **Install**, **Update**, **Reinstall** (same version, refresh icon), and **Downgrade**, plus keyboard-operable copy-path buttons with source label + filename layout.
- **Settings page IA redesign**: reorganized into domain-grouped sections (General, Game Path + compact game log, Steam Launch, Workshop, balanced RWRMI Mod Archive / REXT cards, and Data Scan Directories) with explicit RWRMI archive scope hints and non-blocking warnings.
- **Expanded weapon combat stats (`rwrops` parity)**: added 11 optional combat fields across Rust, TypeScript, and the Weapon Detail Panel (`resultClass`, `damage`, `blastRadius`, `blastPush`, `accuracyFactor`, `sustainedFireGrowStep`, `sustainedFireDiminishRate`, `speedModifier`, `commonnessValue`, `canShootStanding`, `canShootCrouching`).
- **UI & quality gates**: added zero-dependency `scripts/check-ui.mjs` (`pnpm check:ui`) enforcing style rules, exported icon registrations, i18n key/placeholder parity, sRGB gamut, and 96 WCAG contrast pairs.

### Changed

- **Streaming server pings**: `PingService.pingServersStream()` emits each server latency immediately as soon as its worker finishes across `/servers` and `/dashboard`, with session-level ping caching (skipping already-cached rows on re-entry while keeping timeouts retryable) and separated manual/batch loading states.
- **WCAG AA / 1.4.11 theme & typography polish**: added AA-safe `--text-muted` / `@theme inline --color-muted` (migrated all `text-base-content/50` usages), `--border-control` input boundaries, decoupled `primary`/`success` and `secondary`/`warning` hues, lifted dark `--color-error`, and `--*-fg` tokens for tint badges/chips; unified REXT panel L1/L2/L3 typography and converged competing `btn-primary` actions.
- **REXT core policy badge**: renamed `"No auto-update"` / `"无自动更新"` to **`"Manual updates only"`** / **`"仅手动更新"`** for clarity.
- **Dashboard polish**: added server capacity occupancy badges, replaced the duplicate Ping Favorites quick action with `/saves`, and updated README intro banners (`assets/intro_en.png`, `assets/intro_cn.png`).
- **Windows CJK font fallback & `html[lang]` sync**: synced `document.documentElement.lang` (`zh-CN` / `en`) and improved `--font-sans` / `--font-mono` fallback stacks without bundling heavy TTF fonts.
- **Bundle & release size optimization**: replaced `@angular/animations` with CSS transitions, converted Lucide icon registry to pure `LucideIconData`, and added Rust `[profile.release]` (`lto`, `codegen-units = 1`, `strip`, `opt-level = "s"`).

### Fixed

- **Missing weapons (`qlu_11.weapon` & 300+ Workshop weapons)**: replaced strict `quick_xml::de` parsing with a tolerant single-pass `quick_xml::Reader` parser and zero-alloc `sanitize_rwr_xml()` preprocessor (strips UTF-8 BOM, normalizes `<!---`/`--->` and inner `--` comments while preserving empty `<!---->`, escapes bare `&` in quoted attributes with bounded O(1) entity checks, handles duplicate attributes, non-contiguous sibling tags, and top-level `<weapons><weapon>` wrappers while enforcing strict direct-child scoping and end-name validation). Local corpus verification improved to `7,479 / 7,483` (`99.95%`), restoring `qlu_11`, `smaw`, `tti`, `ares_shrike`, `suomi`, and `model_500`.
- **`/data` blank space & large-table tab-switch latency**: replaced CDK virtual scroll dual-table sync with a single sticky `<table class="ide-table">`, fixed cross-package key collisions and Web Worker batch `requestId`/trailing-flush bugs, and optimized warm tab switching for 6,500 weapons / 10,500 raw items via lazy keep-alive `[hidden]` tabs with ARIA linkage, `OnPush`, empty/whitespace search `[innerHTML]` bypass, `aria-hidden="true"` row icons, and `WeakMap` + `refreshEpoch`-guarded negative icon caching.
- **`Ctrl+K` command palette keyboard scrolling**: scrolled the highlighted item into view inside `#app-palette-list` (preserving top/bottom wrap padding and resetting scroll on query changes) and switched hover tracking to `pointermove` ignoring stationary pointers.
- **Search icons & packaged changelog**: fixed `/servers` and `/players` left search icon z-index visibility, and embedded `CHANGELOG.md` at compile time (`include_str!`) so the About page displays release history in packaged builds.
- **Overlay `Escape` coordination & RWRMI hardening**: honored `event.defaultPrevented` and `[data-shell-overlay]` priority across modals/drawers, and validated unique extraction destinations (`rwrmi.duplicate_destination`) before overwriting backups.

### Internal

- Migrated unit tests from Karma/Jasmine to Angular 22 Vitest (`pnpm test`, `src/testing/test-providers.ts`) and added Playwright E2E smoke suite (`pnpm test:e2e`) covering top-level routes, `/hotkeys`, all `/mods/*` routes, configured `/mods/rext`, Settings IA, and `Ctrl+K` scroll regression.
- Upgraded non-Tauri-bound Rust crates (`reqwest 0.13.5`, `zip 9.10.1`, `walkdir 3.1.1`, `quick-xml 0.43.0`, etc.) to address CVEs; left Tauri-bound crates untouched.
- Updated `AGENTS.md` with the 3-tier UI verification protocol, performance budgets/hot-path rules, upfront verification alignment, and script-repeated-work guidelines.

### 中文

**新增**

- **本地单人存档检视器（`/saves`）**：支持查看本地单人存档的真实游玩时长（`profileStats.timePlayedSecs`）、按语言格式化的时间戳、打开存档目录，以及与 `/data` 一致的右侧滑入详情抽屉。
- **离线地图预览**：在 `/servers`、`/saves`、`/dashboard` 点击眼睛图标即可打开本地离线地图预览弹窗，支持缩放、拖拽与重置（含符号链接包含校验与 `16 MiB` 大小上限）。
- **Steam 创意工坊 `media/packages` 自动发现与汇总**：自动识别包含解包游戏资源的创意工坊条目（遵守 `disabledWorkshopItems` 与 `workshopScanEnabled`），跳过纯 `.rextpkg` 包，并在 `/data` 顶部展示可折叠的条目汇总（包数、武器、物品、地图、文件数、体积）。
- **数据表多选包过滤与 `packageName` 列**：支持通过可搜索的多选下拉框按 `${sourceDirectory}::${packageName}` 跨本体与多个创意工坊包筛选武器与物品（区分不同工坊的同名包）。
- **REXT 批量安装、配置/日志查看与更新引导**：
  - 「可安装插件包」支持多选批量安装、依赖感知与本地化错误提示。
  - 新增单插件配置/日志查看弹窗（`rext_open_plugin_dir`、有界读取、符号链接防护、空文件禁用复制）。
  - 可选解析 `manifest.yaml` 中的 `description`（支持纯文本或多语言映射，`4 KiB` 上限，保留带引号的类 null 字符串），通过记忆化 `rextDescription` 管道按区域变体优先回退展示于全部 3 个面板。
  - REXT 预览图灯箱（`50%–400%` 缩放、滚轮、双击 `100% ↔ 200%`、焦点陷阱、`Escape` 让位全局浮层）。
  - 仪表盘 REXT 更新提示/角标与 `/mods/rext` 顶部更新横幅，支持「一键更新 / 更新兼容包」且保留核心与插件的禁用状态。
  - 行内操作按版本关系区分 **安装 / 更新 / 重装 / 降级**；路径行改为「来源短标 + 文件名」并附带键盘可达的复制完整路径按钮。
- **设置页信息架构重构**：按领域重组为通用、游戏路径与日志、Steam 启动、创意工坊、对称布局的 RWRMI 模组归档 / REXT 卡片与数据扫描目录，明确 RWRMI 归档适用范围并补充非阻塞警告。
- **武器战斗字段扩展（对齐 `rwrops`）**：在 Rust、TypeScript 与武器详情面板新增 11 项可选字段（弹头类型、爆炸伤害、爆炸半径、爆炸击退、精度倍率、后坐力增长/恢复、移速修正、出现权重、可站姿/蹲姿射击）。
- **UI 自动化门禁**：新增零依赖 `scripts/check-ui.mjs`（`pnpm check:ui`），统一校验样式规范、导出图标注册表、双语 i18n 键/占位符一致性、sRGB 色域与 96 组 WCAG 对比度。

**变更**

- **流式服务器 Ping**：`PingService.pingServersStream()` 在 `/servers` 与 `/dashboard` 实现「来一个结果出一个延迟」，叠加会话级 ping 缓存（重进跳过已缓存行、超时保持可重试）与手动/批量 loading 状态分离。
- **WCAG AA / 1.4.11 主题与排版优化**：新增 `--text-muted` / `@theme inline --color-muted`（全仓迁移 `text-base-content/50`）、`--border-control` 控件边界、解耦 `primary`/`success` 与 `secondary`/`warning` 色相、提亮暗色 `--color-error` 并新增 `--*-fg` 浅底文字令牌；统一 REXT 三面板 L1/L2/L3 层级，收敛竞争的 `btn-primary` 按钮。
- **REXT 核心徽章文案**：将 `"无自动更新"` / `"No auto-update"` 改为 **`"仅手动更新"`** / **`"Manual updates only"`**。
- **仪表盘打磨**：新增服务器容量占用徽标、将重复的「Ping 收藏」快捷按钮替换为 `/saves`，并重绘 README 介绍头图（`assets/intro_en.png`、`assets/intro_cn.png`）。
- **Windows 中文字体回退与 `html[lang]` 同步**：同步 `document.documentElement.lang`（`zh-CN` / `en`）并优化 `--font-sans` / `--font-mono` 系统字体回退链（零额外字体体积）。
- **包体积与发布构建优化**：移除 `@angular/animations` 改用 CSS 过渡，Lucide 图标表改为纯 `LucideIconData`，并添加 Rust `[profile.release]` 优化配置。

**修复**

- **缺失武器修复（`qlu_11.weapon` 及 300+ 工坊武器）**：将严格的 `quick_xml::de` 替换为单遍容错 `quick_xml::Reader` 与零分配快路径 `sanitize_rwr_xml()`（剥离 UTF-8 BOM、规范化 `<!---`/`--->` 与注释内 `--` 且保留空注释 `<!---->`、O(1) 有界实体检查并转义属性内裸 `&`、容忍重复属性、支持非连续重复标签与顶层 `<weapons><weapon>` 包装，同时保持直接子节点作用域与闭合校验）。本机全量语料实测成功 **`7,479 / 7,483`（`99.95%`）**，`qlu_11`、`smaw`、`tti`、`ares_shrike`、`suomi`、`model_500` 全部恢复。
- **`/data` 留白与大数据量 Tab 切换卡顿**：改为单表 sticky `<table class="ide-table">`，修复跨包键碰撞与 Web Worker 批量扫描 `requestId` / 尾随 flush 缺陷；针对 6,500 武器 / 10,500 原始物品落地懒加载保活 `[hidden]` Tab（含 ARIA 关联）、`OnPush`、空/纯空白搜索绕过 `[innerHTML]`、装饰图标 `aria-hidden="true"`、`WeakMap` 键缓存与 `refreshEpoch` 保护的图标负缓存。
- **`Ctrl+K` 命令面板方向键滚动**：在 `#app-palette-list` 内自动将高亮项滚动进视口（循环边界保留上下留白、输入筛选重置到顶部），并将悬停选择改为忽略静止指针的 `pointermove`。
- **搜索图标与打包后更新日志**：修复 `/servers` 与 `/players` 左侧搜索图标层级遮挡，并通过编译期 `include_str!` 内嵌 `CHANGELOG.md`，解决打包后关于页面无内容问题。
- **浮层 `Escape` 协同与 RWRMI 加固**：统一遵守 `event.defaultPrevented` 与 `[data-shell-overlay]` 优先级；解压前校验目标路径唯一性（`rwrmi.duplicate_destination`）。

**内部**

- 单元测试由 Karma/Jasmine 迁移至 Angular 22 Vitest（`pnpm test`），新增 Playwright E2E 冒烟套件（`pnpm test:e2e`），覆盖全部顶层路由、`/hotkeys`、全部 `/mods/*` 子路由、配置态 `/mods/rext`、设置页布局与 `Ctrl+K` 滚动回归。
- 升级非 Tauri 绑定的 Rust 依赖以修复 CVE（保持 Tauri 绑定版本不变）。
- 更新 `AGENTS.md`，补充三层 UI 验证规范、性能预算与热路径规则、需求前对齐验证流程及重复工作脚本化准则。

## [0.7.0] - 2026-12-26

### Added

- **Precision IDE UI (Scheme E)**: redesigned desktop workspace with cool slate light/dark themes aligned to daisyUI v5, a collapsible sidebar (`232px` ↔ `64px` rail at `<= 900px` with mobile expand overlay), breadcrumb topbar, compact `28px` status bar, and global overlays:
  - `Ctrl/Cmd+K` command palette for jumping across pages and actions.
  - `Ctrl+S` toggleable right status drawer.
  - `Ctrl+/` keyboard shortcuts reference modal and `Ctrl+D` quick add directory.
  - Layered `Esc` dismissal (modal → palette → drawer).
- **REXT one-click Install All**: the Available Packages panel header now offers **Install All (N)** to install, update, or enable `RExtCore` first and then install and enable all compatible sub-plugins in topological dependency order (Kahn's algorithm, case-insensitive, alphabetical tie-break). Missing/broken core, missing dependencies, and cycles are reported before writing to disk; execution runs serially with live header progress and stops on first error to preserve rollback.
- **Steam game install auto-detection**: detect the Running With Rifles installation directory from Steam automatically in Settings.
- **Server list type filter & URL column**: filter servers by Official / Mod type and view server URLs in the table.

### Changed

- **Dashboard Quick Actions**: replaced the lower-frequency **Bundle Workshop** shortcut with **REXT Plugins** (`/mods/rext`).
- **Action-flow & loading feedback**: buttons across Servers, Players, Dashboard, Data, Mods (Install / Bundle / Assets), REXT, Hotkeys, Settings, and About now prevent wrapping (`whitespace-nowrap` / `shrink-0`) and consistently expose `aria-busy` and spinner/rotation states while busy.
- **Inline directory error guidance**: Settings displays `errorResolution` guidance inline next to validation errors rather than only inside hover tooltips.
- **Scroll-mode toggle icons**: server table scrolling-mode toggle uses layout icons for clearer meaning.
- **Icons**: migrated icon rendering across the app to `@lucide/angular`.

### Fixed

- **Servers "Ping Page" & "Join" UX**: **Ping Page** now shows a loading spinner while the server list or pings are in flight instead of appearing statically disabled; the sticky **Join** column is widened (`w-24 min-w-24`) so clicking **Join** never wraps onto two lines; sibling **Join** buttons lock while a launch is in flight; and the sidebar amber **Join selected server** CTA reflects active joining state with a spinner.
- **Bundle button double indicator**: fixed Bundle / Generate Default Config buttons displaying both a spinner and static icon while loading.
- **Theme switching**: `ThemeService.setTheme` applies light/dark immediately before best-effort persistence, and auto mode now follows dark system theme on Windows/macOS.
- **Dashboard stat card heights**: all four summary cards stay equal height regardless of whether a description slot is populated.
- **Shortcut mapping**: fixed `Ctrl+5..8` navigation mismatch so `Ctrl+4` opens Data, `Ctrl+5` opens RWRMI Mods, `Ctrl+6` opens Hotkeys, `Ctrl+7` opens Settings, and `Ctrl+8` opens About.
- **macOS `.app` bundle path handling**: unified case-insensitive, trailing-slash-safe `normalize_macos_app` across directory validation, package resolution, Steam library root lookup, and hotkeys fallback.
- **Hotkeys import**: importing a profile now preserves exported profile data.

### Internal

- Upgraded Angular `20.3` → `22.3.4` and Tauri `2.11` → `2.13.1`; pinned Node `24` via `mise.toml`.
- Exposed sorted `dependencies` on REXT `AvailablePackage` / `AvailablePackageView` (`src-tauri/src/rext/` and `src/app/shared/models/rext.models.ts`).
- Added `ShellStateService` and shared `ping-cell` component; enforced strict TypeScript indexing and hardened IPC boundaries; modularized Rust and Angular feature modules (settings, REXT, weapons, items, RWRMI installer, and unit tests).

### 中文

**新增**

- **Precision IDE 界面（Scheme E）**：重构桌面工作台，采用对齐 daisyUI v5 的冷灰浅/暗主题、可折叠侧栏（`232px` ↔ `<= 900px` 下 `64px` 图标栏，支持临时展开浮层）、面包屑顶栏、`28px` 状态底栏与全局浮层：
  - `Ctrl/Cmd+K` 全局命令面板，快速跳转页面与操作。
  - `Ctrl+S` 可切换右侧状态抽屉。
  - `Ctrl+/` 快捷键参考弹窗与 `Ctrl+D` 快速添加目录。
  - `Esc` 分层关闭（弹窗 → 命令面板 → 抽屉）。
- **REXT 一键全量安装**：在「可安装插件包」面板头新增 **「一键全量安装（N）」**，先安装/更新/启用 `RExtCore`，再按依赖拓扑顺序（Kahn 算法、大小写不敏感、字典序决胜）串行安装并启用全部兼容子插件；动手前预检缺失/损坏 Core、缺失依赖与循环依赖，执行中在顶栏展示实时进度，遇错即停以保留回滚。
- **Steam 游戏目录自动检测**：支持在设置中自动检测 Running With Rifles 的 Steam 安装目录。
- **服务器类型筛选与 URL 列**：支持按官方 / Mod 类型筛选服务器，并在表格中展示服务器 URL。

**变更**

- **仪表盘快捷操作**：将低频的「打包工坊」入口替换为高频的 **「REXT 插件」**（`/mods/rext`）。
- **操作反馈与防换行**：统一排查并优化 Servers、Players、Dashboard、Data、Mods（安装/打包/归档）、REXT、Hotkeys、Settings、About 的按钮加载态（补齐 spinner / 旋转动画、`aria-busy`、`whitespace-nowrap` 与 `shrink-0`）。
- **目录错误建议内联展示**：设置页校验错误修复建议从 hover tooltip 改为内联显示。
- **滚动模式切换图标**：服务器列表滚动模式切换改为更直观的布局图标。
- **图标体系**：全站图标迁移至 `@lucide/angular`。

**修复**

- **服务器「Ping 当前页」与「加入」体验**：进入页面加载及 Ping 过程中按钮显示 spinner 而非纯置灰；操作列加宽至 `w-24 min-w-24` 修复点击「加入」时换行问题，启动期间锁定其他行「加入」按钮；左上角琥珀色「加入选中服务器」同步显示 spinner 与禁用态。
- **打包页双图标冲突**：修复「打包」与「生成默认配置」加载时 spinner 与静态图标同时显示的问题。
- **主题切换**：`ThemeService.setTheme` 改为先应用 DOM 主题再尽力持久化，并修复 Windows/macOS 自动模式下跟随系统暗色主题的问题。
- **仪表盘统计卡等高**：四张统计卡在有无副标题描述时保持一致高度。
- **快捷键映射**：修复 `Ctrl+5..8` 错位，对齐侧栏顺序（`Ctrl+4` 数据、`Ctrl+5` RWRMI、`Ctrl+6` 热键、`Ctrl+7` 设置、`Ctrl+8` 关于）。
- **macOS `.app` 路径归一化**：在目录校验、包解析、Steam 库根目录推导与热键回退路径中统一复用不区分大小写且兼容末尾斜杠的 `normalize_macos_app`。
- **热键导入**：修复导入配置时丢失已导出数据的问题。

**内部变更**

- Angular 从 `20.3` 升级至 `22.3.4`，Tauri 从 `2.11` 升级至 `2.13.1`，通过 `mise.toml` 固定 Node `24`。
- REXT `AvailablePackage` / `AvailablePackageView` 透出已排序的 `dependencies` 字段（前后端同步）。
- 新增 `ShellStateService` 与共享 `ping-cell` 组件；开启严格 TypeScript 索引检查并加固 IPC 边界；拆分并模块化 Rust 与 Angular 各功能模块。

## [0.6.0] - 2026-12-19

### Added

- **Steam Workshop for both mod types**: subscribed RWR Workshop items are detected automatically from every Steam library of the game's client and shown in two places:
  - On **Install** (RWRMI), items that ship an installable mod archive (a zip containing `config.json`) are listed with one-click install; the archive is extracted with the same rules as "install from file", and files it overwrites are backed up first so the previous state can be restored.
  - On **REXT Plugins**, `.rextpkg` packages are discovered at the first level of each Workshop item directory.
  - A new **Scan the Workshop** switch in Settings turns both lists off entirely (no filesystem reads); a removed item can be restored from Settings.
- **Multiple REXT scan directories**: the Settings list accepts several directories (for example one Workshop project per sub-plugin or a local folder), removes or clears them individually, and falls back to the Steam-derived items when empty. The old single-directory setting is migrated. Duplicate packages collapse to the highest version.
- **Automatic dependency enabling**: enabling a sub-plugin now enables its installed dependency chain first (dependencies before dependents, transitive, deduplicated). Missing, broken, version-mismatched, conflicting or cyclic dependencies still fail with a structured error and write nothing.
- **Per-item removal**: any Workshop item can be hidden from the RWRMI and REXT lists without touching the files on disk; Settings lists the removed items and can restore them.
- **Dependency errors name the plugin**: dependency failures now say which plugin needs which dependency (and the required version), instead of a generic sentence.

### Changed

- **REXT scan directories** (renamed from "REXT Workshop directories"): they can hold any directory with `.rextpkg` packages; the Steam Workshop auto-detection is a fallback when the list is empty.
- **RWRMI Workshop listing** shows only items with an installable archive — unpacked working copies are no longer listed. Cross-library duplicates collapse to the copy with installable content.
- The disabled RExtCore badge is now solid red for clear contrast in both themes, and its hint explains the state in plain words.

### Fixed

- A larger stale Workshop copy (an item without archive or recognized content) could shadow the installable copy of the same subscription across libraries; the installable copy now wins.
- Installing a Workshop item over existing files lost the rollback backup the previous copy path created; overwritten files are backed up again.
- Chinese label for the install action reads “安装并启用”.

### 中文

**新增**

- **创意工坊（RWRMI + REXT）**：自动从游戏所在 Steam 客户端的全部库发现已订阅的 RWR 创意工坊内容——安装页列出带可安装压缩包（含 `config.json` 的 zip）的项目并支持一键安装（覆盖前备份，可恢复）；REXT 插件页从每个工坊项目第一层发现 `.rextpkg`。设置新增「扫描创意工坊」总开关，关闭后两侧都不读取工坊目录；移除的项目可在设置中恢复。
- **REXT 扫描目录可配置多个**：每个子插件可各用独立的创意工坊项目或本地目录；支持添加、逐项移除、清空；留空时回退自动推导 Steam 创意工坊项目；旧单目录设置自动迁移。同插件多版本合并取最高。
- **启用子插件自动启用依赖链**：递归启用已安装的前置依赖（依赖在前、传递、去重）；缺失/损坏/版本不符/冲突/循环仍给出结构化错误且不写入。
- **依赖错误带上下文**：明确指出「哪个插件需要哪个依赖（及版本）」。

**变更**

- 「REXT Workshop 目录」改名为「REXT 扫描目录」——它可指向任意含 `.rextpkg` 的目录，Steam 工坊自动推导只是列表为空时的回退。
- RWRMI 工坊列表只列出带可安装压缩包的项目（解包工作目录不再列出）；跨库重复项合并时优先选择可安装的那份。
- RExtCore 禁用态徽章改为实心红色（亮/暗主题下对比更清晰）。

**修复**

- 修复同一订阅在多个 Steam 库存在副本时，较大的陈旧副本（无压缩包/无可识别内容）会遮蔽可安装副本的问题。
- 修复工坊项目覆盖安装时丢失备份（无法回滚）的问题。
- 中文文案「装并启用」改为「安装并启用」。

## [0.5.0] - 2026-12-15

### Added

- **REXT Plugins**: a new "REXT Plugins" page (Local Mods ▸ REXT Plugins in the sidebar) manages REXT add-ons:
  - Scans installed plugins and `.rextpkg` packages in the Steam Workshop folder. The Workshop folder is detected automatically from the Steam game installation (`appmanifest` → `workshop/content/<id>/<item>`); the Settings override still wins when set.
  - Install, enable, disable and uninstall sub-plugins with dependency-aware cascades: reordering that would put a plugin before one it depends on warns first but can be forced; uninstalling a plugin that other enabled plugins require offers to remove them together; disabling RExtCore disables its sub-plugins in one action; "Install and enable" also enables the required dependencies.
  - Load-order arrows move an enabled plugin up or down in `plugins.yaml` — the order is the Hook registration priority.
  - Package previews (thumbnail and description) for available packages, a status badge per plugin, and an "Open backups folder" action.
- **RExtCore management**: install, enable, disable, uninstall and **Update from package…**.
  - Installing writes the EXE patch and VERSIONINFO identity tags and keeps a pristine backup; disabling and uninstalling restore it. Disable/uninstall also comment out an external `Plugin=RExtCore` line in the game-root `ogre_init.cfg`, so the old loader path cannot keep loading the core.
  - Updating a core package for the same game baseline replaces the core while keeping configuration, logs, `ogre_init.cfg` and plugin order; installing the same version repairs it. A package built for a different game baseline is refused with a plain-language message.
  - Every install entry point (file dialog, Workshop list, core card) recognises a core package and routes to install or update as appropriate.
- **Backup retention**: a Settings field caps how many transaction backups are kept (default 20; the pristine EXE backup is never removed).
- **Config backfill on reinstall**: reinstalling a plugin with kept configuration merges missing default keys from the package into the existing config while preserving your values (files with nothing to add are left byte-for-byte untouched).

### Changed

- **Faster REXT page**: scan, package-kind and preview work runs off the UI thread; previews are cached by package mtime; route chunks preload after startup so page switches no longer wait on chunk loading.
- **Quieter and faster actions**: the game-process probe no longer flashes a console window, its result is cached briefly, and slow machines get a longer probe budget with a retry instead of failing every action.
- **Plain-language errors**: REXT errors, scan warnings and broken-plugin reasons now show translated zh/en messages (the technical code stays as a secondary line). For example, a changed `rwr_game.exe` reads "the game executable has been modified — the game may have updated; wait for a RExtCore update" instead of raw fingerprint/VERSIONINFO mismatch details.
- **Lenient manifests**: unknown manifest fields (for example a future `description`) are ignored instead of rejecting the package; required fields, types and sha256 format remain strict.
- **Sidebar**: "Local Mods" is now a two-level group (RWRMI Mods / REXT Plugins) with a single highlighted entry that stays expanded while you switch tabs. The RWRMI tab strip (Install / Package / Assets) is hidden on the standalone REXT page.

### Fixed

- Uninstalling a sub-plugin from the page failed because the command required a `force` argument the page never sent; the uninstall dialog now has an explicit "also uninstall plugins that depend on this one" checkbox.
- Enabling RExtCore on a shipped test tree demanded a pristine backup although the EXE was still pristine; enabling a pristine declared build now patches in place and creates the backup. Same-version core installs are treated as repair instead of erroring.
- Opening the backups folder opened the Documents folder first (mixed path separators); fixed.
- The REXT page could show blank state if you left and returned while its first scan was in flight; the scan now cancels on teardown and the loading flag always resets.

### Internal

- New Rust `rext` backend under `src-tauri/src/rext/`: manifest/compat/package/state/scanner/installer/commands, a hand-written PE reader, the §8.2 patch applier, the §8.4 VERSIONINFO writer, the §9.14 deterministic `rext_pack` packager, plus 330+ unit/integration tests and sample-package goldens gated by `REXT_SAMPLE_ZIP`.
- Tauri commands: mutating commands are async with a fail-closed game-running lock; `rext_scan` / `rext_package_kind` / `rext_package_preview` moved to `spawn_blocking`; the game probe is cached with an injectable clock for tests.
- Checkpoint archives: `docs/archive/2026-12-06-rext-*.md`, `2026-12-07-rext-*.md`, `2026-12-13-rext-ux.md`, `2026-12-14-rext-feedback2.md`; agent workflow rules in `CLAUDE.md`.

## [0.4.0] - 2026-08-14

### Changed

- **New Look**: The whole app moves to a purpose-built military theme — warm olive greys, olive-drab green as the primary colour, amber as the accent, and tighter corners throughout. Light and dark are both hand-tuned rather than borrowed from a stock theme, and every colour pairing meets WCAG AA contrast (4.61:1 at the tightest).
- **Readable Text**: Raised the minimum font size to 12px. Roughly a hundred places were previously set at 9–11px, including table cells, badges and detail-panel labels, which made dense pages hard to read on smaller screens.
- **Calmer Pages**: Section titles, empty states, pagination and toolbars now look the same everywhere instead of drifting page by page. Removed the rule under each page title and the doubled borders around cards, so pages read with less visual noise.
- **Chinese Text Rendering**: Added a proper CJK font stack (PingFang SC / Microsoft YaHei / Noto Sans CJK), so Chinese text no longer falls back to whatever the system picks.

### Fixed

- **Dark Theme**: Several elements were unreadable or lost their styling in dark mode — the sidebar's selected item used a fixed purple that ignored the theme, server capacity badges and search highlighting used fixed light-mode colours, and the changelog, markdown blocks, table row selection and custom scrollbars had silently stopped picking up any theme colour at all. All of these now follow the active theme.
- **Mod Format Hint**: The filename pattern on the mod install page was grey text on a blue panel and effectively invisible (1.7:1 contrast). It now sits on a soft panel in a monospace face at full strength.
- **Tab Strips**: Tab bars on the local mods, hotkeys and mods pages had lost their background and rendered as plain text.
- **Startup Screen**: The pre-launch loading screen now matches the app's theme and follows your system's light/dark setting instead of always showing dark.

### Internal

- Introduced a shared component layer (page header, section title, empty state, pagination, label/value pair, stat card, filter toolbar) plus a search-highlight pipe, replacing markup that had been hand-written on every page.
- Only the two custom themes are bundled now instead of all 35 daisyUI themes.
- Completed the daisyUI v5 migration: removed class names and CSS variables that had silently stopped working, and dropped an unreferenced stylesheet.
- Finished the signals migration — `BehaviorSubject` and `toSignal()` bridges are gone from the app.
- Removed three scaffold pages that shipped as placeholder text.

## [0.3.0] - 2026-06-29

### Added

- **Update Notifications**: The app now alerts you when a new version is available.
  - A red dot badge appears on the "About" menu item in the sidebar when an update is detected.
  - The About page shows a prominent banner with a "Download from GitHub Releases" button to get the latest version.

- **Game Log Access**: Quickly open the `rwr_game.log` file location from the Settings page with a single click — useful for troubleshooting or sharing logs.

## [0.2.1] - 2026-06-25

### Added

- **Localized Name Display & Search**: Weapons and items now show their localized name (from RWR's bundled `misc_text*.xml` translation files) below the English name.
  - New Rust `localization` module with a `get_game_translations` Tauri command that parses RWR's localization files.
  - New frontend `GameTranslationService` exposing a reactive translation map.
  - Weapon and item search now matches against localized names, so users can find entries by their translated names.

### Changed

- **About Page**: The version history is now split into per-version cards with left-aligned layout, each version shown with a version badge and date.

## [0.2.0] - 2026-04-30

### Added

- **Mod Archive (Assets)**: New tab for managing archived mod packages.
  - Automatically saves a copy of installed mod zips to a configurable directory after successful installation.
  - Archive deduplication via MD5 hash comparison (skips identical content, renames different content with timestamp).
  - Browse archived mods with metadata (title, version, game version, authors).
  - Re-install archived mods through the full Install wizard (Step 2 → Step 3 with file selection).
  - Delete archived packages with confirmation dialog.
  - New Tauri commands: `archive_mod`, `list_mod_archives`, `delete_mod_archive`.
- **Selective File Installation**: Install mods with granular file-level control.
  - File selection modal in Install Step 2, showing path and size per file.
  - `.txt` files are unchecked by default; all other files are checked by default.
  - Select All / Invert Selection quick actions.
  - Real-time estimated installation size display.
  - Rust `extract_zip` now supports `selected_files` filtering; `read_info` returns `file_entries` with size metadata.
- **Launch Loading Screen**: Pure CSS dual-ring spinner with loading dots animation, displayed before Angular bootstraps.

### Changed

- `ModInstallOptions` now includes `selectedFiles` array for filtered installation.
- `OutputConfig` (Rust) / `ModReadInfo` (TS) now includes `file_entries` with per-file size data.
- Re-install from Assets tab now navigates to the Install wizard instead of direct installation.

### Fixed

- Fixed duplicate archive creation when re-installing from Assets (introduced `skipArchive` flag).
- Fixed `selectAndReadModFile` return type to correctly expose `path` and `info`.

## [0.1.0] - 2026-01-21

### Added

- Multi-directory scanning support for weapons and items.
- Real-time server browser with favorite tracking.
- Global player statistics search across invasion and pacific databases.
- Initial mod management (installation and bundling).
- Hotkey profile management.
- Dynamic theme switching (Light/Dark).
- Search term highlighting in data tables.

### Fixed

- Fixed main thread blocking issue during directory scanning.
- Improved Windows file path handling for editor integration.

### Removed

- Obsolete "Extract" button from Dashboard.
