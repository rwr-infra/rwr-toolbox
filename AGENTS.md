# rwr-toolbox Development Guidelines

Regenerated from the author's local `docs/` notes. Last updated: 2026-12-20

## Source of Truth

- `docs/` is **local-only** (gitignored, not part of the repository); it is the maintainer's working notes, planning and archives. Do not rely on it existing in a fresh clone.
- The repository itself carries the authoritative rules in this file and the code.
- Required reading order for new contributors/agents: this file, `README.md`, then the code.


## Project Snapshot

- Product: Desktop toolbox for Running With Rifles players/modders
- App type: Angular + Tauri desktop application (not web/mobile-first)
- Current app version: `0.8.2`
- UI baseline: 800x600 minimum, 3840x2160 maximum supported

## Active Technologies

- Frontend: Angular `22.3.4`, TypeScript `6.0.3`, Angular CLI `22.3.2`
- Desktop/backend: Tauri `2.13.1`, Rust (edition `2021`)
- Toolchain: Node `24` (pinned via `mise.toml`), pnpm `10.33.3`
- Styling/UI: Tailwind CSS `4.2.4` (CSS-first, no config file), DaisyUI `5.5.19`
- i18n: Transloco `8.2.0` (runtime i18n only)
- Icons: `@lucide/angular` `1.94.0` via centralized registry
- Data/parsing: `quick-xml` (Rust), `fast-xml-parser` (TypeScript)
- Persistence/config: `tauri-plugin-store`

## Core Principles (Non-Negotiable)

1. Desktop-first UI design
    - Must remain fully usable at `800x600`
    - Must scale correctly up to `4K` without layout breakage
2. Runtime i18n with Transloco
    - No `@angular/localize` build-time i18n
    - No hardcoded user-facing text in templates/components
3. Theme adaptability
    - Two custom daisyUI themes (military `light` / `dark`) in `src/styles.css` are the only source of colour; `themes: false`
    - Custom CSS references theme colours through daisyUI **v5** names: `--color-base-100`, `--color-primary`, `--radius-box`
    - The v4 short names (`--b1`, `--b2`, `--bc`, `--p`, `--rounded-box`) no longer exist and fail silently — never use them
    - No hardcoded Tailwind palette values (`bg-gray-100`, `text-blue-700`) — they do not track the theme
4. Signal-based state management
    - Service state uses Angular `signal()`
    - RxJS is for async flows only
    - Avoid BehaviorSubject as primary state source
5. Documentation-driven development
    - Align implementation decisions with the local `docs/` notes when they exist
6. Icon management
    - Only `@lucide/angular`; dynamic icons use `LucideDynamicIcon` (`<svg lucideIcon=...>` / `[lucideIcon]=...`)
    - Register icons in `src/app/shared/icons/index.ts` before use; dynamic lookup throws on unregistered names
    - The only allowed SVG is the `<svg lucideIcon=...>` host; no hand-written SVG shape tags in templates/components
    - Non-Lucide brand icons (e.g. GitHub) use `lucideLegacyIcon(...)` data in the registry
7. Tailwind-first styling
    - Prefer Tailwind utilities and DaisyUI semantics
    - Only use custom CSS when utility/component patterns cannot express the requirement
8. Shared components before hand-rolled markup
    - `src/app/shared/components/` covers page headers, section titles, empty states, pagination, label/value pairs, stat cards and filter toolbars — use them, do not respell them
    - Every page has exactly one `<app-page-header>` (its h1)
9. Type and de-emphasis scale
    - Minimum font size 12px; arbitrary sizes (`text-[10px]`) are forbidden
    - `text-xs` is the auxiliary tier only; `text-sm` is body default
    - De-emphasise with `text-base-content/70` or AA-safe `text-muted` (`--text-muted`, ≥ 4.76:1 in both themes), never `opacity-*` or `text-base-content/40|50`
    - `uppercase` always carries `tracking-wider` / `tracking-wide`
10. daisyUI v5 class blacklist
    - `form-control`, `label-text`, `input-bordered`, `select-bordered`, `textarea-bordered`, `card-compact`, `tabs-boxed`, `stats-sm`, `timeline-sm`, bare `active` on menu items
    - Check any suspect class with `grep -rl "<class>" node_modules/daisyui/` — no hit means no-op
    - These were removed in v5 and are silent no-ops

## Project Structure

```text
src/
  styles.css            # daisyUI themes + @theme tokens + the four global component classes
  index.html            # pre-boot skeleton (mirrors the themes via prefers-color-scheme)
  app/
    core/               # app-shell only, not reused
      components/ services/ utils/ workers/
    shared/             # reused across features
      components/       # 9 presentational components (barrel: index.ts)
      adapters/ constants/ guards/ icons/ interfaces/ models/ pipes/ services/ utils/
    features/
      dashboard/ servers/ players/ hotkeys/ saves/ rext/ settings/ about/
      data/             # local (tabs) + items + weapons + shared (package filter)
      mods/             # mods-layout + install + bundle + assets
      shared/services/  # cross-feature services only
src-tauri/
```

## Development Commands

Use `pnpm` as the package manager baseline.

```bash
pnpm install
pnpm start          # Angular dev server
pnpm tauri dev      # Tauri desktop development
pnpm check:ui       # Static UI & i18n gate (scripts/check-ui.mjs)
pnpm test           # Angular 22 Vitest unit tests
pnpm test:e2e       # Playwright E2E smoke suite (Edge; PW_CHANNEL="" for Chromium)
pnpm build          # Angular production build
pnpm tauri build    # Tauri desktop production build

cargo fmt           # Rust formatting
cargo clippy        # Rust linting
cargo test          # Rust tests
```

## Engineering Standards

- TypeScript
    - Strict mode
    - Prettier formatting
    - No unused imports
- Rust
    - Keep `cargo fmt` clean
    - Keep `cargo clippy` clean (or document intentional warnings)
- i18n
    - New keys must be added in both:
        - `src/assets/i18n/en.json`
        - `src/assets/i18n/zh.json`
    - Use hierarchical key naming (for example: `menu.dashboard`, `common.yes`)

## Architecture Constraints

- Service-layer state exposes signals directly to components; derived state uses `computed()`. `BehaviorSubject` and `toSignal()` are at zero occurrences — do not reintroduce them. The only `toObservable()` left adapts signals to Angular CDK's Observable API in `shared/adapters/virtual-scroll.adapter.ts`
- Signal updates must follow immutable update patterns
- Angular 22 defaults components to `OnPush`; every component keeps an explicit change-detection strategy (`Eager` for migrated legacy components, `OnPush` for new ones)
- Angular 22 `HttpClient` explicitly opts into XHR via `provideHttpClient(withXhr(), ...)`; `FetchBackend` is untested in the Tauri WebView
- Tauri command calls must include explicit error handling
- User-facing error messages should be i18n keys, not hardcoded strings

## Working Protocol

- Define task boundaries clearly (`What` / `Not What`) before implementation
- Align on the verification flow upfront when scoping a requirement: state which automated checks (`pnpm check:ui`, `pnpm test`, `pnpm test:e2e`, `cargo test`) and which desktop-only manual checks (Tauri WebView2 / live Steam Workshop) define "done"
- Codify repeated work into scripts: when a manual check, multi-step grep, smoke flow, or fixture setup recurs across tasks, turn it into a deterministic script (e.g. `scripts/check-ui.mjs`, `e2e/*.spec.ts`) wired into `package.json` instead of re-running ad-hoc commands
- Deliver small, verifiable increments (MVP first)
- For file overwrite/backup/risky operations, document rollback strategy
- Keep docs updated when project snapshot, architecture guidance, or reusable implementation references change

## Feature Status Snapshot

- Completed: i18n migration, 800x600 layout optimization, servers, settings, dashboard, players, hotkeys
- Completed: UI refactor to the military design system — custom light/dark themes, shared component layer, type and de-emphasis scales, removal of the daisyUI v4 leftovers
- Completed: data management (scanning, filtering, detail panels) per `docs/STATUS.md`
- Completed: Steam Workshop auto-detection — shared `steam_library` module resolves every library of the game's Steam client; the RWRMI install page lists subscribed items that ship an installable root zip (a `config.json` + `media/` package archive) and installs by extracting it (overwritten files are backed up first); REXT derives packages from each library's `workshop/content/270150` first level
- Completed: REXT plugin management — `/mods/rext` page under Local Mods ▸ REXT Plugins (scan, install/enable/disable/uninstall with dependency-aware cascades, load order, previews, backups folder, Workshop multi-directory scan with Steam auto-detect fallback, recursive dependency enable), RExtCore lifecycle (install/enable/disable/uninstall/update), backup retention setting, byte-for-byte preservation of existing configs (versioned defaults stored separately), localized error copy
- Completed: single sticky `<table class="ide-table">` data tables for items/weapons (replaced CDK virtual scroll & dual-table header sync), automatic Workshop `media/packages` discovery with multi-select package filtering, Vitest unit test migration, and Playwright E2E smoke suite

## Performance Budgets & Hot-Path Rules

Measured baseline for `/data` large-table tab switching (6,500 weapons / 10,500 raw items in Edge headless production build; repeat-switch budget):

- **Synchronous click JS**: `<= 16ms` (1 frame at 60Hz; current: `7.1–10.4ms`)
- **First frame (`rAF1`) on warm tab switch**: `<= 16ms` target for pure CSS reveal (`weapons → items` current: `9.4–10.3ms`); background async icon-queue drains must not re-fetch already-resolved or missing icons
- **Second frame (`rAF2` incl. paint/layout)**: `<= 200ms` (current: `129.4–148.5ms`)
- **Zero `DOMParser.parseFromString` / `LucideDynamicIcon.hasA11yAttribute` profiler hits** during idle tab switches
- **Zero redundant `get_texture_path` / `get_item_texture_path` IPCs** on warm tab re-show

Rules that enforce these budgets on high-density tables and multi-tab views:

- **Lazy keep-alive for heavy tabs**: Mount tab content on first visit and hide with `[hidden]` (`role="tabpanel"`) instead of destroying/recreating DOM, observers, and caches via `@if`
- **No `[innerHTML]` on empty search**: Guard `[innerHTML]="... | highlight: searchTerm()"` with `@if (searchTerm())` and render plain `{{ ... }}` otherwise to bypass Angular's XSS sanitizer (`DOMParser`)
- **`OnPush` for data-table trees**: Keep table hosts, filter bars, detail panels, and tab shells on `ChangeDetectionStrategy.OnPush` so Angular skips clean subtrees (note: `[hidden]` keeps components attached, and document-level listeners or template signal updates still schedule checks)
- **`aria-hidden="true"` on decorative row icons**: Short-circuits `@lucide/angular`'s `computedAriaHidden()` and avoids `getAttributeNames().filter().map()` per row per CD cycle
- **Memoize derived cache keys & negative-cache missing lookups**: Cache repeated key computations in a `WeakMap` and store empty icon lookup results in a `missingUrls` `Set` (cleared on manual refresh/rescan)

## UI Verification Protocol

Run in three tiers after UI changes:

### Tier 1 — Static Gate (`pnpm check:ui`)
`scripts/check-ui.mjs` checks `.html`, `.ts` (including inline templates), `.css`, and `src/assets/i18n/{en,zh}.json` with zero external dependencies:
- No arbitrary font sizes (`text-[Npx|rem|em]`), daisyUI v4 classes (`form-control`, `label-text`, `input-bordered`, etc.), or daisyUI v4 variables (`--b1`/`--bc`/`--p`/`--rounded-box`)
- No hardcoded Tailwind palette classes, `opacity-*`, `text-base-content/40|50`, or hardcoded `#hex` / `rgb()` / `hsl()` / `oklch()` literals in `src/app`
- Automated OKLCH → sRGB gamut & WCAG AA (`>= 4.5:1`) / 1.4.11 (`--border-control >= 3.0:1`) contrast assertions across both `light` and `dark` themes in `src/styles.css`
- No bare `active` classes or `uppercase` without `tracking-*` (both `.html` and inline `.ts` templates)
- No hand-written SVG shape primitives (`<svg lucideIcon=...>` hosts are allowed)
- Every static `lucideIcon="name"` is registered in `src/app/shared/icons/index.ts` (including aliases)
- Full key and `{{ placeholder }}` parity between `en.json` and `zh.json`

### Tier 2 — Runtime Smoke (`pnpm test:e2e`)
Playwright covers all top-level and `/mods/*` routes at `800x600`:
- Single `<app-page-header> h1`, zero horizontal overflow, zero empty Lucide SVGs, zero `console.error`
- Locale `html[lang]` sync (`zh-CN` / `en`) and CJK font fallbacks

### Tier 3 — Review Checklist (Manual / Code Review)
- **Visual hierarchy**: distinguish L1 title (`text-sm font-semibold`), L2 body/description (`text-sm text-base-content/70`), and L3 muted metadata/paths (`text-xs font-mono text-muted`, keeping filenames visible with a keyboard-focusable copy/disclosure button rather than hover-only `[title]`)
- **Narrow-screen truncation**: `flex` children use `min-w-0`; `.tag-mono` badges with dynamic names use `max-w-full` + inner `.truncate`
- **Action emphasis**: avoid competing `btn-primary` actions within one viewport; keep secondary/utility/refresh actions as default or ghost buttons
- **Overlays & keyboard**: yield `Escape` to `[data-shell-overlay]`, trap focus inside modals, restore focus on close, respect `prefers-reduced-motion`
- **Desktop-only gaps**: call out anything requiring real Tauri WebView2 verification (e.g. live Steam Workshop scans, local image loading)

## Data Integrity Rules

- **Never hide a Workshop item by deleting its files.** `disabledWorkshopItems` (settings) records item ids the user removed; both the RWRMI list and the REXT derivation filter on it, and Settings restores them. A manually configured Workshop directory has no item id (`workshopItemId` is `null`) and must not offer per-item removal — hiding it would take out an unrelated directory.
- **An RWRMI Workshop item is installable only when its item root ships a zip containing `config.json`** (the package archive `bundle_mod` produces). An unpacked `media/` tree is not installable; the archive is extracted by `extract_zip`. Cross-library duplicate item ids keep the copy that has the installable archive (`copy_rank` in `steam_library.rs`).

## Known Technical Debt

- `features/shared/` and `app/shared/` coexist with overlapping names. `features/shared/` holds only cross-feature services; put new shared code in `app/shared/`.
