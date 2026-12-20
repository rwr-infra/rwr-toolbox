import {
    Component,
    HostListener,
    signal,
    computed,
    inject,
    OnInit,
    ChangeDetectionStrategy,
} from '@angular/core';

import { RouterLink, RouterOutlet, Router } from '@angular/router';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective } from '@jsverse/transloco';
import { open } from '@tauri-apps/plugin-dialog';
import { MenuItem } from './shared/interfaces/menu-item.interface';
import { MAIN_MENU_ITEMS } from './shared/constants/menu-items';
import { DirectoryService } from './features/settings/services/directory.service';
import { ScrollingModeService } from './features/shared/services/scrolling-mode.service';
import { ThemeService } from './shared/services/theme.service';
import { VersionCheckService } from './core/services/version-check.service';
import { UpdatePromptComponent } from './core/components/update-prompt.component';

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
    private directoryService = inject(DirectoryService);
    private scrollingModeService = inject(ScrollingModeService);
    private themeService = inject(ThemeService);
    private versionCheckService = inject(VersionCheckService);

    updateStatus = this.versionCheckService.updateStatus;
    readonly hasUpdate = computed(() => this.updateStatus().isAvailable);
    readonly theme = this.themeService.theme;

    menuItems = MAIN_MENU_ITEMS;
    currentYear = new Date().getFullYear();

    async ngOnInit(): Promise<void> {
        await this.themeService.initialize();
        await this.scrollingModeService.loadMode();
    }

    // UI state
    showStatusPanel = signal(false);
    showShortcutsModal = signal(false);

    isActive(link: string | any[]): boolean {
        const linkStr = typeof link === 'string' ? link : link.join('/');
        // 精确匹配或前缀匹配
        return (
            this.router.isActive(linkStr, false) ||
            this.router.url.startsWith(linkStr + '/')
        );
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

    showShortcuts(): void {
        this.showShortcutsModal.set(true);
    }

    closeShortcuts(): void {
        this.showShortcutsModal.set(false);
    }

    toggleStatusPanel(): void {
        this.showStatusPanel.set(!this.showStatusPanel());
    }

    async onToggleTheme(): Promise<void> {
        const current = this.theme().themeType;
        const nextTheme: 'auto' | 'light' | 'dark' =
            current === 'auto'
                ? 'light'
                : current === 'light'
                  ? 'dark'
                  : 'auto';
        await this.themeService.setTheme(nextTheme);
    }

    /**
     * T058: Add directory using file dialog (Global shortcut Ctrl+D)
     */
    async onAddDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: 'Select Game Directory',
            });
            if (selected && typeof selected === 'string') {
                await this.directoryService.addDirectory(selected);
                // Optional: navigate to settings to see the result
                if (this.router.url !== '/settings') {
                    this.router.navigate(['/settings']);
                }
            }
        } catch (e) {
            console.error('Failed to open directory dialog:', e);
        }
    }

    @HostListener('window:keydown', ['$event'])
    handleKeyboard(event: KeyboardEvent): void {
        // Ctrl+S: Toggle status panel
        if ((event.ctrlKey || event.metaKey) && event.key === 's') {
            event.preventDefault();
            this.toggleStatusPanel();
        }

        // Ctrl+D: Add Directory
        if ((event.ctrlKey || event.metaKey) && event.key === 'd') {
            event.preventDefault();
            this.onAddDirectory();
        }

        // Ctrl+1-9: Navigate to menu items
        if ((event.ctrlKey || event.metaKey) && /^[1-9]$/.test(event.key)) {
            event.preventDefault();
            const index = parseInt(event.key) - 1;
            const topLevelItems = this.menuItems.filter(
                (item) => !item.divider && item.link,
            );
            if (topLevelItems[index]) {
                this.router.navigate([topLevelItems[index].link]);
            }
        }

        // Ctrl+/: Show keyboard shortcuts
        if ((event.ctrlKey || event.metaKey) && event.key === '/') {
            event.preventDefault();
            this.showShortcuts();
        }

        // Escape: Close modals
        if (event.key === 'Escape') {
            if (this.showShortcutsModal()) {
                this.closeShortcuts();
            }
            if (this.showStatusPanel()) {
                this.toggleStatusPanel();
            }
        }
    }

    // Get menu items with shortcuts for display
    getShortcutItems(): { label: string; shortcut: string }[] {
        return this.menuItems
            .filter((item) => !item.divider && item.shortcut)
            .map((item) => {
                // Group titles (no own link) resolve to their first child —
                // Ctrl+N lands on the first entry of the group.
                const target =
                    item.link ?? item.children?.find((c) => c.link)?.link;
                return {
                    label: target ? (item.label ?? '') : '',
                    shortcut: item.shortcut!,
                };
            })
            .filter((entry) => entry.label !== '');
    }
}
