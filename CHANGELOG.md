# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
