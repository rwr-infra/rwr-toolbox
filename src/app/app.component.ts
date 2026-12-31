import {
    Component,
    HostListener,
    signal,
    computed,
    inject,
    OnInit,
    ChangeDetectionStrategy,
    DestroyRef,
} from '@angular/core';

import {
    RouterLink,
    RouterOutlet,
    Router,
    NavigationEnd,
} from '@angular/router';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { filter } from 'rxjs';
import { MenuItem } from './shared/interfaces/menu-item.interface';
import { MAIN_MENU_ITEMS } from './shared/constants/menu-items';
import { SettingsService } from './core/services/settings.service';
import { ScrollingModeService } from './features/shared/services/scrolling-mode.service';
import { ThemeService } from './shared/services/theme.service';
import { VersionCheckService } from './core/services/version-check.service';
import { ShellStateService } from './core/services/shell-state.service';
import { SteamLaunchService } from './features/settings/services/steam-launch.service';
import { UpdatePromptComponent } from './core/components/update-prompt.component';

/** One row in the Ctrl+K command palette. */
interface PaletteItem {
    key: string;
    typeKey: string;
    titleKey: string;
    /** Non-i18n annotation shown in mono on the right (e.g. "Ctrl+5"). */
    sub: string;
    action: () => void;
}

type ThemeMode = 'auto' | 'light' | 'dark';

@Component({
    selector: 'app-root',
    imports: [
        RouterOutlet,
        RouterLink,
        LucideDynamicIcon,
        TranslocoDirective,
        UpdatePromptComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './app.component.html',
})
export class AppComponent implements OnInit {
    private router = inject(Router);
    private settingsService = inject(SettingsService);
    private scrollingModeService = inject(ScrollingModeService);
    private themeService = inject(ThemeService);
    private versionCheckService = inject(VersionCheckService);
    private transloco = inject(TranslocoService);

    readonly shellState = inject(ShellStateService);
    readonly steamLaunch = inject(SteamLaunchService);

    updateStatus = this.versionCheckService.updateStatus;
    readonly hasUpdate = computed(() => this.updateStatus().isAvailable);
    readonly theme = this.themeService.theme;

    menuItems = MAIN_MENU_ITEMS;
    currentYear = new Date().getFullYear();

    private destroyRef = inject(DestroyRef);
    private readonly activeLang = signal<string>(
        this.transloco.getActiveLang() || 'zh',
    );

    /** Current URL as a signal: breadcrumb and servers-route flag recompute. */
    private readonly routeUrl = signal(this.router.url);

    async ngOnInit(): Promise<void> {
        await this.themeService.initialize();
        await this.scrollingModeService.loadMode();
        this.narrowViewport.set(
            window.innerWidth <= AppComponent.NARROW_BREAKPOINT,
        );
        this.syncShellRouteFlags(this.router.url);
        this.syncDocumentLang(this.activeLang());
        this.transloco.langChanges$
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe((lang) => {
                this.activeLang.set(lang);
                this.syncDocumentLang(lang);
            });
        this.router.events
            .pipe(
                filter((e) => e instanceof NavigationEnd),
                takeUntilDestroyed(this.destroyRef),
            )
            .subscribe(() => {
                this.routeUrl.set(this.router.url);
                this.syncShellRouteFlags(this.router.url);
                this.closeSidebarOverlay();
            });
    }

    // ── UI state ────────────────────────────────────────────────────────
    showShortcutsModal = signal(false);

    /** Manual collapse toggle; true = 64px rail. */
    readonly sidebarCollapsed = signal(false);
    /** Viewport <= 900px (auto-rail). */
    readonly narrowViewport = signal(false);
    /** <=900px temporary expanded rail; backdrop visible while true. */
    readonly sidebarOverlayOpen = signal(false);

    readonly commandPaletteOpen = this.shellState.commandPaletteOpen;
    readonly statusDrawerOpen = this.shellState.statusDrawerOpen;

    readonly paletteQuery = signal('');
    readonly paletteActiveIndex = signal(0);
    private lastPalettePointerPos: { x: number; y: number } | null = null;

    private static readonly NARROW_BREAKPOINT = 900;

    // ── Derived shell state ────────────────────────────────────────────
    /** 64px rail: manual collapse or narrow viewport without temp expand. */
    readonly railMode = computed(
        () =>
            this.sidebarCollapsed() ||
            (this.narrowViewport() && !this.sidebarOverlayOpen()),
    );

    /** Amber CTA while a server is selected on the servers route. */
    readonly joinMode = computed(
        () =>
            this.shellState.isServersRoute() &&
            this.shellState.selectedServer() !== null,
    );

    readonly launching = this.steamLaunch.isLaunching;
    readonly joiningServer = this.shellState.joiningServer;
    readonly launchErrorKey = this.steamLaunch.errorKey;

    readonly launchError = computed(() => {
        const key = this.launchErrorKey();
        if (!key) return '';
        const text = this.transloco.translate(key);
        return text === key || !text
            ? this.transloco.translate('app.cta.launch_failed')
            : text;
    });

    readonly gamePathValidation = computed(() =>
        this.settingsService.gameInstallDirectoryValidation(),
    );
    readonly gamePathValid = computed(
        () => this.gamePathValidation()?.valid === true,
    );
    readonly gamePathInvalid = computed(() => {
        const validation = this.gamePathValidation();
        return validation !== null && validation.valid !== true;
    });
    readonly gamePathIconClass = computed(() =>
        this.gamePathInvalid()
            ? 'h-3.5 w-3.5 shrink-0 text-warning'
            : 'h-3.5 w-3.5 shrink-0 text-base-content/70',
    );

    readonly apiStatus = this.shellState.apiStatus;
    readonly apiStatusLabel = computed(() => {
        switch (this.apiStatus()) {
            case 'connected':
                return this.transloco.translate('common.api_connected');
            case 'connecting':
                return this.transloco.translate('common.api_connecting');
            case 'error':
                return this.transloco.translate('common.api_error');
            default:
                return this.transloco.translate('common.api_idle');
        }
    });

    readonly lastUpdatedLabel = computed(() => {
        const updatedAt = this.shellState.lastUpdatedAt();
        if (updatedAt === null) {
            return this.transloco.translate('common.last_update_never');
        }
        const locale = this.activeLang().startsWith('zh') ? 'zh-CN' : 'en-US';
        return new Date(updatedAt).toLocaleTimeString(locale, {
            hour12: false,
        });
    });

    readonly versionLabel = computed(() => {
        const version = this.updateStatus().currentVersion;
        return version ? `v${version}` : 'v0.8.1';
    });

    readonly favoriteServerCount = computed(
        () =>
            this.settingsService
                .settings()
                .favorites.filter((f) => f.type === 'server').length,
    );

    readonly themeLabelKey = computed(() => {
        const mode = this.theme().themeType;
        return mode === 'auto'
            ? 'settings.themeAuto'
            : mode === 'light'
              ? 'settings.themeLight'
              : 'settings.themeDark';
    });

    /** Settings directory section anchor for Ctrl+D / CTA warning link. */
    private static readonly SETTINGS_DIRECTORY_ANCHOR =
        'app-settings-directories';

    private syncShellRouteFlags(url: string): void {
        this.shellState.setIsServersRoute(url.startsWith('/servers'));
    }

    private syncDocumentLang(lang: string): void {
        document.documentElement.lang = lang.startsWith('zh') ? 'zh-CN' : 'en';
    }

    @HostListener('window:resize')
    onWindowResize(): void {
        const narrow = window.innerWidth <= AppComponent.NARROW_BREAKPOINT;
        this.narrowViewport.set(narrow);
        if (!narrow) {
            this.closeSidebarOverlay();
        }
    }

    /** Sidebar layout classes: rail / desktop expanded / narrow overlay. */
    readonly sidebarClass = computed(() => {
        if (this.narrowViewport() && this.sidebarOverlayOpen()) {
            return 'fixed top-0 bottom-0 left-0 w-[232px] z-50 shadow-lg';
        }
        return this.railMode()
            ? 'w-16 relative sidebar-rail'
            : 'w-[232px] relative';
    });

    // ── Sidebar ────────────────────────────────────────────────────────
    toggleSidebar(): void {
        if (this.narrowViewport()) {
            // <=900px: the toggle expands/collapses the temporary overlay.
            this.sidebarOverlayOpen.update((open) => !open);
            return;
        }
        this.sidebarCollapsed.update((collapsed) => !collapsed);
    }

    closeSidebarOverlay(): void {
        this.sidebarOverlayOpen.set(false);
    }

    /** Closing the rail via navigation also closes the temp overlay. */
    onNavClick(): void {
        if (this.sidebarOverlayOpen()) {
            this.sidebarOverlayOpen.set(false);
        }
    }

    /** Exact match or prefix match (RWRMI child covers /mods/* tabs). */
    isActive(link: string | any[]): boolean {
        const linkStr = typeof link === 'string' ? link : link.join('/');
        const url = this.routeUrl();
        return url === linkStr || url.startsWith(linkStr + '/');
    }

    /**
     * Controlled expansion state per group label. Native <details> toggling
     * races with router navigation (a child click collapsed the group), so
     * expansion is a plain signal: the summary toggles it explicitly, child
     * navigation forces it open, and tab switches inside the group leave it
     * untouched.
     */
    private readonly expandedGroups = signal<Set<string>>(new Set());

    private groupKey(item: MenuItem): string {
        return item.label ?? item.icon ?? '';
    }

    isExpanded(item: MenuItem): boolean {
        return (
            this.expandedGroups().has(this.groupKey(item)) ||
            this.hasActiveChild(item)
        );
    }

    toggleGroup(item: MenuItem): void {
        const next = new Set(this.expandedGroups());
        const key = this.groupKey(item);
        if (next.has(key)) {
            next.delete(key);
        } else {
            next.add(key);
        }
        this.expandedGroups.set(next);
    }

    /**
     * Child highlight with in-group tab awareness: the RWRMI child stays lit
     * for every RWRMI tab route (/mods/install, /mods/bundle, /mods/assets),
     * not only the exact /mods/install path; the REXT child lights only on
     * /mods/rext.
     */
    childActive(child: MenuItem): boolean {
        const link = child.link;
        if (!link || typeof link !== 'string') {
            return false;
        }
        if (link === '/mods/install') {
            return (
                this.isActive('/mods/install') ||
                this.isActive('/mods/bundle') ||
                this.isActive('/mods/assets')
            );
        }
        return this.isActive(link);
    }

    /** True while any child route of the group is active (keeps it open). */
    hasActiveChild(item: MenuItem): boolean {
        return (item.children ?? []).some((child: MenuItem) =>
            this.childActive(child),
        );
    }

    /** Rail-mode compact label: the "<name>_short" variant of the child key. */
    railChildLabel(child: MenuItem): string {
        return this.transloco.translate(`${child.label ?? ''}_short`);
    }

    // ── Breadcrumb ─────────────────────────────────────────────────────
    /** Leaf label key for the current route, including /mods/* second level. */
    readonly breadcrumbLeaf = computed(() =>
        this.resolveBreadcrumbLeaf(this.routeUrl()),
    );

    private resolveBreadcrumbLeaf(url: string): string | null {
        const path = url.split('?')[0]?.split('#')[0] ?? '';
        if (path === '/' || path === '') return null;
        if (path.startsWith('/mods')) {
            const sub = path.slice('/mods'.length).replace(/^\//, '');
            if (sub === 'install' || sub === '') return 'menu.mods_rwrmi';
            if (sub === 'bundle') return 'menu.mods_bundle';
            if (sub === 'assets') return 'menu.mods_assets';
            if (sub === 'rext') return 'menu.mods_rext';
            return 'menu.mods';
        }
        if (path.startsWith('/data')) return 'menu.data';
        if (path.startsWith('/saves')) return 'menu.saves';
        if (path.startsWith('/dashboard')) return 'menu.dashboard';
        if (path.startsWith('/servers')) return 'menu.servers';
        if (path.startsWith('/players')) return 'menu.players';
        if (path.startsWith('/hotkeys')) return 'menu.hotkeys';
        if (path.startsWith('/settings')) return 'menu.settings';
        if (path.startsWith('/about')) return 'menu.about';
        return null;
    }

    // ── Primary CTA ────────────────────────────────────────────────────
    async onLaunchGame(): Promise<void> {
        try {
            await this.steamLaunch.launchGame();
        } catch {
            // errorKey signal carries the i18n key; surfaced via launchError.
        }
    }

    onJoinSelectedServer(): void {
        this.shellState.requestJoinSelectedServer();
    }

    onGamePathWarningClick(event: Event): void {
        event.preventDefault();
        this.goToSettingsDirectory();
    }

    /** Ctrl+D / CTA: /settings with the directories section focused. */
    async goToSettingsDirectory(): Promise<void> {
        const currentPath = this.router.url.split(/[?#]/)[0];
        if (currentPath !== '/settings') {
            await this.router.navigate(['/settings']);
        }
        // The settings page renders child cards inside its own outlet; wait
        // one frame for the section to exist before focusing it.
        setTimeout(() => {
            const section = document.querySelector(
                AppComponent.SETTINGS_DIRECTORY_ANCHOR,
            );
            if (!(section instanceof HTMLElement)) return;
            section.setAttribute('tabindex', '-1');
            section.scrollIntoView({ behavior: 'smooth', block: 'start' });
            section.focus({ preventScroll: true });
        });
    }

    // ── Theme / status chip labels ─────────────────────────────────────
    async onToggleTheme(): Promise<void> {
        const current = this.theme().themeType;
        const nextTheme: ThemeMode =
            current === 'auto'
                ? 'light'
                : current === 'light'
                  ? 'dark'
                  : 'auto';
        await this.themeService.setTheme(nextTheme);
    }

    readonly themeButtonTitle = computed(() => {
        const label = this.transloco.translate(this.themeLabelKey());
        return `${this.transloco.translate('settings.theme')}: ${label}`;
    });

    readonly statusChipTitle = computed(() => {
        const api = this.apiStatusLabel();
        const path = this.gamePathValid()
            ? this.transloco.translate('common.path_valid')
            : this.gamePathInvalid()
              ? this.transloco.translate('common.path_invalid')
              : this.transloco.translate('common.not_set');
        return `${api} · ${this.transloco.translate('common.game_path')}: ${path}`;
    });

    // ── Panels / modals / palette ──────────────────────────────────────
    showShortcuts(): void {
        this.showShortcutsModal.set(true);
    }

    closeShortcuts(): void {
        this.showShortcutsModal.set(false);
    }

    toggleStatusPanel(): void {
        this.shellState.toggleStatusDrawer();
    }

    private buildPaletteItems(): PaletteItem[] {
        const items: PaletteItem[] = [];
        for (const item of this.menuItems) {
            if (item.divider) continue;
            if (item.link && !item.children) {
                items.push({
                    key: `page:${String(item.link)}`,
                    typeKey: 'app.palette.type_page',
                    titleKey: item.label ?? '',
                    sub: item.shortcut ?? '',
                    action: () => this.router.navigate([item.link]),
                });
            }
            for (const child of item.children ?? []) {
                if (!child.link) continue;
                items.push({
                    key: `page:${String(child.link)}`,
                    typeKey: 'app.palette.type_page',
                    titleKey: child.label ?? '',
                    sub: child.shortcut ?? '',
                    action: () => this.router.navigate([child.link]),
                });
            }
        }
        items.push(
            {
                key: 'action:launch',
                typeKey: 'app.palette.type_action',
                titleKey: 'app.palette.action_launch',
                sub: '',
                action: () => void this.onLaunchGame(),
            },
            {
                key: 'action:theme',
                typeKey: 'app.palette.type_action',
                titleKey: 'app.palette.action_theme',
                sub: '',
                action: () => void this.onToggleTheme(),
            },
            {
                key: 'action:openSettings',
                typeKey: 'app.palette.type_action',
                titleKey: 'app.palette.action_open_settings',
                sub: '',
                action: () => void this.goToSettingsDirectory(),
            },
            {
                key: 'action:toggleDrawer',
                typeKey: 'app.palette.type_action',
                titleKey: 'app.palette.action_toggle_drawer',
                sub: 'Ctrl+S',
                action: () => this.toggleStatusPanel(),
            },
            {
                key: 'action:shortcuts',
                typeKey: 'app.palette.type_action',
                titleKey: 'app.palette.action_shortcuts',
                sub: 'Ctrl+/',
                action: () => this.showShortcuts(),
            },
        );
        return items;
    }

    readonly paletteItems = computed(() => {
        const query = this.paletteQuery().trim().toLowerCase();
        const items = this.buildPaletteItems();
        if (!query) return items;
        return items.filter((item) => {
            const title = this.transloco.translate(item.titleKey).toLowerCase();
            const type = this.transloco.translate(item.typeKey).toLowerCase();
            return (
                title.includes(query) ||
                type.includes(query) ||
                item.sub.toLowerCase().includes(query)
            );
        });
    });

    onPaletteInput(value: string): void {
        this.paletteQuery.set(value);
        this.paletteActiveIndex.set(0);
        this.scrollPaletteItemIntoView(0, this.paletteItems().length);
    }

    onPalettePointerMove(index: number, event: PointerEvent): void {
        const last = this.lastPalettePointerPos;
        if (last && last.x === event.clientX && last.y === event.clientY) {
            return;
        }
        this.lastPalettePointerPos = { x: event.clientX, y: event.clientY };
        this.paletteActiveIndex.set(index);
    }

    onPaletteKeydown(event: KeyboardEvent): void {
        const list = this.paletteItems();
        if (event.key === 'ArrowDown') {
            event.preventDefault();
            if (list.length) {
                const next = (this.paletteActiveIndex() + 1) % list.length;
                this.paletteActiveIndex.set(next);
                this.scrollPaletteItemIntoView(next, list.length);
            }
        } else if (event.key === 'ArrowUp') {
            event.preventDefault();
            if (list.length) {
                const next =
                    (this.paletteActiveIndex() - 1 + list.length) % list.length;
                this.paletteActiveIndex.set(next);
                this.scrollPaletteItemIntoView(next, list.length);
            }
        } else if (event.key === 'Enter') {
            event.preventDefault();
            const item = list[this.paletteActiveIndex()];
            if (item) this.executePaletteItem(item);
        }
    }

    private scrollPaletteItemIntoView(index: number, total: number): void {
        if (total === 0) return;
        const listEl = document.getElementById('app-palette-list');
        if (!listEl) return;
        if (index === 0) {
            listEl.scrollTop = 0;
            return;
        }
        if (index === total - 1) {
            listEl.scrollTop = listEl.scrollHeight;
            return;
        }
        const itemEl = listEl.children.item(index);
        if (itemEl instanceof HTMLElement) {
            itemEl.scrollIntoView({ block: 'nearest' });
        }
    }

    executePaletteItem(item: PaletteItem): void {
        this.toggleCommandPalette(false);
        item.action();
    }

    openCommandPalette(): void {
        this.paletteQuery.set('');
        this.paletteActiveIndex.set(0);
        this.lastPalettePointerPos = null;
        this.shellState.toggleCommandPalette(true);
        setTimeout(() => {
            document.getElementById('app-palette-input')?.focus();
        });
    }

    toggleCommandPalette(open?: boolean): void {
        this.shellState.toggleCommandPalette(open);
    }

    onPaletteBackdropClick(event: MouseEvent): void {
        if (event.target === event.currentTarget) {
            this.toggleCommandPalette(false);
        }
    }

    onDrawerBackdropClick(event: MouseEvent): void {
        if (event.target === event.currentTarget) {
            this.toggleStatusPanel();
        }
    }

    readonly selectedServerAddress = computed(() => {
        const server = this.shellState.selectedServer();
        if (!server) return '';
        return `${server.address}:${server.port}`;
    });

    // ── Global keyboard handling ───────────────────────────────────────
    private isEditableTarget(target: EventTarget | null): boolean {
        if (!(target instanceof HTMLElement)) return false;
        const tag = target.tagName;
        return (
            tag === 'INPUT' ||
            tag === 'TEXTAREA' ||
            tag === 'SELECT' ||
            target.isContentEditable
        );
    }

    @HostListener('window:keydown', ['$event'])
    handleKeyboard(event: KeyboardEvent): void {
        const mod = event.ctrlKey || event.metaKey;

        // Ctrl/Cmd+K: command palette (works everywhere, incl. inputs).
        if (mod && event.key.toLowerCase() === 'k') {
            event.preventDefault();
            if (this.commandPaletteOpen()) {
                this.toggleCommandPalette(false);
            } else {
                this.openCommandPalette();
            }
            return;
        }

        // Ctrl+1..8: navigate menu targets (skip typing contexts).
        if (mod && /^[1-9]$/.test(event.key)) {
            if (this.isEditableTarget(event.target)) return;
            event.preventDefault();
            const shortcut = `Ctrl+${event.key}`;
            const target = this.getShortcutEntries().find(
                (entry) => entry.shortcut === shortcut,
            )?.link;
            if (target) {
                this.router.navigate([target]);
            }
            return;
        }

        // Ctrl+S: toggle status drawer (ignore typing contexts).
        if (mod && event.key.toLowerCase() === 's') {
            if (this.isEditableTarget(event.target)) return;
            event.preventDefault();
            this.toggleStatusPanel();
            return;
        }

        // Ctrl+D: jump to /settings and focus the directory section.
        if (mod && event.key.toLowerCase() === 'd') {
            if (this.isEditableTarget(event.target)) return;
            event.preventDefault();
            void this.goToSettingsDirectory();
            return;
        }

        // Ctrl+/: shortcuts modal.
        if (mod && event.key === '/') {
            event.preventDefault();
            this.showShortcuts();
            return;
        }

        // Esc: close shortcuts modal -> palette -> drawer, one layer at a
        // time; also collapses the <=900px temp rail expansion.
        if (event.key === 'Escape') {
            if (event.defaultPrevented) return;
            this.onEscape();
        }
    }

    onEscape(): void {
        if (this.showShortcutsModal()) {
            this.closeShortcuts();
        } else if (this.commandPaletteOpen()) {
            this.toggleCommandPalette(false);
        } else if (this.statusDrawerOpen()) {
            this.toggleStatusPanel();
        } else if (this.sidebarOverlayOpen()) {
            this.closeSidebarOverlay();
        }
    }

    // ── Shortcut table (modal) ─────────────────────────────────────────
    /**
     * Flatten menu entries that carry a shortcut. Group titles (e.g. Mods)
     * resolve to their keyed child, so the modal and Ctrl+1..8 share one list.
     */
    private getShortcutEntries(): {
        label: string;
        link: string;
        shortcut: string;
    }[] {
        return this.menuItems
            .filter((item) => !item.divider)
            .flatMap((item) =>
                item.link && item.shortcut
                    ? [
                          {
                              label: item.label ?? '',
                              link: String(item.link),
                              shortcut: item.shortcut,
                          },
                      ]
                    : (item.children ?? [])
                          .filter((c) => Boolean(c.shortcut && c.link))
                          .map((c) => ({
                              label: c.label ?? '',
                              link: String(c.link),
                              shortcut: c.shortcut!,
                          })),
            )
            .sort(
                (a, b) =>
                    parseInt(a.shortcut.replace(/\D+/g, ''), 10) -
                    parseInt(b.shortcut.replace(/\D+/g, ''), 10),
            );
    }

    /** Menu entries with shortcuts; group titles resolve to their keyed child. */
    getShortcutItems(): { label: string; shortcut: string }[] {
        return this.getShortcutEntries().map(({ label, shortcut }) => ({
            label,
            shortcut,
        }));
    }
}
