import { Component, inject, ChangeDetectionStrategy } from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    SupportedLocale,
    LOCALES,
    DEFAULT_LOCALE,
} from '../../../i18n/locales';
import { ThemeService } from '../../shared/services/theme.service';

/**
 * Language and theme preference panel.
 */
@Component({
    selector: 'app-settings-general',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-general.component.html',
})
export class SettingsGeneralComponent {
    private translocoService = inject(TranslocoService);
    private themeService = inject(ThemeService);

    /** Available locales */
    readonly locales = LOCALES;

    /** Default locale */
    readonly defaultLocale = DEFAULT_LOCALE;

    /** Theme preferences */
    readonly theme = this.themeService.theme;

    /** Current locale from Transloco */
    get currentLocale(): SupportedLocale {
        return this.translocoService.getActiveLang() as SupportedLocale;
    }

    /**
     * Get the current locale value for select binding
     */
    get localeValue(): SupportedLocale {
        return this.currentLocale;
    }

    /**
     * Get the current theme type
     */
    get currentTheme(): 'light' | 'dark' | 'auto' {
        return this.theme().themeType;
    }

    /**
     * Change the application language
     * Stores preference and updates Transloco active language
     * @param event Change event from select element
     */
    onLocaleChange(event: Event): void {
        const target = event.target as HTMLSelectElement;
        if (target?.value) {
            this.changeLocale(target.value as SupportedLocale);
        }
    }

    /**
     * Change the application language
     * Stores preference in localStorage and updates Transloco
     * @param locale New locale to set
     */
    changeLocale(locale: SupportedLocale): void {
        // Store locale preference in localStorage
        localStorage.setItem('locale', locale);

        // Update Transloco active language (runtime switch)
        this.translocoService.setActiveLang(locale);
    }

    /**
     * Change the application theme
     * @param event Change event from select element
     */
    async onThemeChange(event: Event): Promise<void> {
        const target = event.target as HTMLSelectElement;
        if (target?.value) {
            const newTheme = target.value as 'light' | 'dark' | 'auto';
            await this.themeService.setTheme(newTheme);
        }
    }
}
