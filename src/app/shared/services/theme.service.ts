import { Injectable, signal, computed } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { ThemePreference, SystemTheme } from '../../shared/models/theme.models';

@Injectable({
    providedIn: 'root',
})
export class ThemeService {
    private themeSig = signal<ThemePreference>({
        themeType: 'dark',
        isAutoDetect: true,
        lastUpdated: Date.now(),
    });

    private systemThemeListenersRegistered = false;

    readonly theme = this.themeSig.asReadonly();
    readonly isDarkTheme = computed(() => {
        const pref = this.theme();
        if (pref.themeType === 'dark') return true;
        if (pref.themeType === 'auto' && pref.autoDetectedTheme === 'dark')
            return true;
        return false;
    });

    async initialize(): Promise<void> {
        try {
            const stored = await invoke<ThemePreference | null>(
                'get_theme_preference',
            );
            if (stored && stored.themeType !== 'auto') {
                this.themeSig.set(stored);
                this.applyTheme(stored.themeType);
            } else {
                // Stored auto preference always re-detects the current system
                // theme instead of trusting the cached autoDetectedTheme.
                await this.detectAndApplySystemTheme();
            }
        } catch (error) {
            console.error('Failed to load theme preference:', error);
            await this.detectAndApplySystemTheme();
        } finally {
            // Register after the initial theme is resolved so system events
            // are not dropped while themeSig still holds its default value.
            this.registerSystemThemeListeners();
        }
    }

    async setTheme(themeType: 'light' | 'dark' | 'auto'): Promise<void> {
        if (themeType === 'auto') {
            await this.detectAndApplySystemTheme();
            return;
        }

        // Explicitly narrow type since 'auto' check doesn't narrow unions
        const lightOrDark: 'light' | 'dark' = themeType as 'light' | 'dark';
        const preference: ThemePreference = {
            themeType: lightOrDark,
            isAutoDetect: false,
            lastUpdated: Date.now(),
            autoDetectedTheme: null,
        };

        this.themeSig.set(preference);
        this.applyTheme(lightOrDark);

        // Persisting is best-effort; failure must not block applying the theme.
        try {
            await invoke('set_theme_preference', { preference });
        } catch (error) {
            console.error('Failed to persist theme preference:', error);
        }
    }

    private async detectAndApplySystemTheme(): Promise<void> {
        let detectedTheme: 'light' | 'dark';
        try {
            const systemTheme = await invoke<SystemTheme>('get_system_theme');
            if (
                systemTheme.themeType === 'light' ||
                systemTheme.themeType === 'dark'
            ) {
                detectedTheme = systemTheme.themeType;
            } else {
                detectedTheme = this.prefersDarkFromBrowser()
                    ? 'dark'
                    : 'light';
            }
        } catch (error) {
            console.error('Failed to detect system theme:', error);
            detectedTheme = this.prefersDarkFromBrowser() ? 'dark' : 'light';
        }

        const preference: ThemePreference = {
            themeType: 'auto',
            isAutoDetect: true,
            lastUpdated: Date.now(),
            autoDetectedTheme: detectedTheme,
        };

        this.themeSig.set(preference);
        this.applyTheme(detectedTheme);

        // Persisting is best-effort; failure must not affect the applied theme.
        try {
            await invoke('set_theme_preference', { preference });
        } catch (error) {
            console.error('Failed to persist theme preference:', error);
        }
    }

    private registerSystemThemeListeners(): void {
        if (this.systemThemeListenersRegistered) return;
        this.systemThemeListenersRegistered = true;

        if (
            typeof window !== 'undefined' &&
            typeof window.matchMedia === 'function'
        ) {
            const mediaQuery = window.matchMedia(
                '(prefers-color-scheme: dark)',
            );
            if (typeof mediaQuery.addEventListener === 'function') {
                mediaQuery.addEventListener('change', (event) => {
                    this.applySystemThemeDetected(
                        event.matches ? 'dark' : 'light',
                    );
                });
            }
        }

        try {
            getCurrentWindow()
                .onThemeChanged(({ payload }) => {
                    this.applySystemThemeDetected(
                        payload === 'dark' ? 'dark' : 'light',
                    );
                })
                .catch((error) => {
                    console.error(
                        'Failed to listen for window theme changes:',
                        error,
                    );
                });
        } catch (error) {
            console.error(
                'Failed to subscribe to window theme changes:',
                error,
            );
        }
    }

    private applySystemThemeDetected(detectedTheme: 'light' | 'dark'): void {
        const current = this.theme();
        if (current.themeType !== 'auto') return;

        // Both the matchMedia and Tauri listeners can fire for the same change;
        // avoid redundant state/persist writes.
        if (current.autoDetectedTheme === detectedTheme) {
            this.applyTheme(detectedTheme);
            return;
        }

        const preference: ThemePreference = {
            themeType: 'auto',
            isAutoDetect: true,
            lastUpdated: Date.now(),
            autoDetectedTheme: detectedTheme,
        };

        this.themeSig.set(preference);
        this.applyTheme(detectedTheme);

        // Best-effort persistence; failure is ignored.
        invoke('set_theme_preference', { preference }).catch((error) => {
            console.error('Failed to persist detected system theme:', error);
        });
    }

    private prefersDarkFromBrowser(): boolean {
        return (
            typeof window !== 'undefined' &&
            typeof window.matchMedia === 'function' &&
            window.matchMedia('(prefers-color-scheme: dark)').matches
        );
    }

    private applyTheme(themeType: 'light' | 'dark'): void {
        // Both values are set explicitly: the dark theme declares prefersdark,
        // so an absent data-theme resolves to dark on OS dark mode.
        document.documentElement.setAttribute('data-theme', themeType);
    }
}
