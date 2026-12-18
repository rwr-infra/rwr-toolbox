import { Component, inject, OnInit, computed, signal } from '@angular/core';
import { CommonModule } from '@angular/common';
import {
    TranslocoDirective,
    TranslocoPipe,
    TranslocoService,
} from '@jsverse/transloco';
import { LucideAngularModule } from 'lucide-angular';
import { open } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import {
    SupportedLocale,
    LOCALES,
    DEFAULT_LOCALE,
} from '../../../i18n/locales';
import { DirectoryService } from './services/directory.service';
import { SteamLaunchService } from './services/steam-launch.service';
import { ThemeService } from '../../shared/services/theme.service';
import {
    normalizeRextBackupLimit,
    REXT_BACKUP_LIMIT_MAX,
    REXT_BACKUP_LIMIT_MIN,
    SettingsService,
} from '../../core/services/settings.service';
import { DatePipe } from '@angular/common';
import {
    PageHeaderComponent,
    SectionTitleComponent,
} from '../../shared/components';

/**
 * Settings component
 * Handles application settings including language switching and directory management
 */
@Component({
    selector: 'app-settings',
    imports: [
        PageHeaderComponent,
        SectionTitleComponent,
        CommonModule,
        TranslocoDirective,
        TranslocoPipe,
        LucideAngularModule,
    ],
    providers: [DatePipe],
    templateUrl: './settings.component.html',
})
export class SettingsComponent implements OnInit {
    private translocoService = inject(TranslocoService);
    private directoryService = inject(DirectoryService);
    private themeService = inject(ThemeService);
    private settingsService = inject(SettingsService);
    /** Input bounds, kept in one place with the service constants. */
    protected readonly rextBackupLimitMin = REXT_BACKUP_LIMIT_MIN;
    protected readonly rextBackupLimitMax = REXT_BACKUP_LIMIT_MAX;
    private steamLaunchService = inject(SteamLaunchService);
    private datePipe = inject(DatePipe);

    private readonly validatingGameInstallDir = signal(false);
    readonly validatingGameInstallDirSig =
        this.validatingGameInstallDir.asReadonly();

    readonly gameInstallDirectorySig = computed(
        () => this.settingsService.settings().gameInstallDirectory,
    );
    readonly gameInstallDirectoryValidationSig =
        this.settingsService.gameInstallDirectoryValidation;
    readonly rextWorkshopDirectoriesSig = computed(
        () => this.settingsService.settings().rextWorkshopDirectories,
    );
    readonly workshopScanEnabledSig = computed(
        () => this.settingsService.settings().workshopScanEnabled,
    );

    readonly disabledWorkshopItemsSig = computed(
        () => this.settingsService.settings().disabledWorkshopItems,
    );
    readonly rextBackupLimitSig = computed(
        () => this.settingsService.settings().rextBackupLimit,
    );

    /** Available locales */
    readonly locales = LOCALES;

    /** Default locale */
    readonly defaultLocale = DEFAULT_LOCALE;

    /** Theme preferences */
    readonly theme = this.themeService.theme;

    /** Steam launch */
    readonly steamLaunchBoolParamsSig = this.steamLaunchService.boolParamsSig;
    readonly steamLaunchKeyValueParamsSig =
        this.steamLaunchService.keyValueParamsSig;
    readonly steamLaunchCustomTokensSig =
        this.steamLaunchService.customTokensSig;
    readonly steamLaunchArgsTextSig = this.steamLaunchService.argsText;
    readonly steamLaunchIsLaunchingSig = this.steamLaunchService.isLaunching;
    readonly steamLaunchErrorKeySig = this.steamLaunchService.errorKey;

    /** Mod archive settings */
    readonly modArchiveEnabledSig = this.settingsService.modArchiveEnabledSig;
    readonly modArchiveDirectorySig =
        this.settingsService.modArchiveDirectorySig;

    /** Game log */
    private readonly gameLogErrorKey = signal<string | null>(null);
    readonly gameLogErrorKeySig = this.gameLogErrorKey.asReadonly();
    private readonly revealingGameLog = signal(false);
    readonly revealingGameLogSig = this.revealingGameLog.asReadonly();

    /** T034: Directory management - readonly directories signal reference */
    readonly directoriesSig = this.directoryService.directoriesSig;
    readonly validatingSig = this.directoryService.validatingSig;
    readonly isAnyValidatingSig = this.directoryService.isAnyValidatingSig;
    readonly validationProgressSig =
        this.directoryService.validationProgressSig;
    readonly loadingSig = this.directoryService.loadingSig;
    readonly errorSig = this.directoryService.errorSig;

    /** T004: Selected directory ID from SettingsService */
    readonly selectedDirectoryIdSig = computed(
        () => this.settingsService.settings().selectedDirectoryId,
    );

    /** Current locale from Transloco */
    get currentLocale(): SupportedLocale {
        return this.translocoService.getActiveLang() as SupportedLocale;
    }

    ngOnInit(): void {
        // Ensure directories are loaded/revalidated even if the user navigated here first.
        // DirectoryService also auto-initializes on first injection, so this is mostly a no-op.
        void this.directoryService.ensureInitialized();

        // Validate current game install directory (if any) in the background.
        if (this.gameInstallDirectorySig()) {
            void this.onValidateGameInstallDirectory();
        }
    }

    /**
     * Get the current locale value for select binding
     */
    get localeValue(): SupportedLocale {
        return this.currentLocale;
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
     * Get the current theme type
     */
    get currentTheme(): 'light' | 'dark' | 'auto' {
        return this.theme().themeType;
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

    /**
     * T035: Add directory using file dialog
     */
    async onAddDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.dialog.selectScanDirectoryTitle',
                ),
            });
            if (selected && typeof selected === 'string') {
                await this.directoryService.addDirectory(selected);
            }
        } catch (e) {
            console.error('Failed to open directory dialog:', e);
        }
    }

    async onSelectGameInstallDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.dialog.selectGameInstallDirectoryTitle',
                ),
            });
            if (!selected || typeof selected !== 'string') {
                return;
            }

            await this.settingsService.setGameInstallDirectory(selected);
            await this.onValidateGameInstallDirectory();
        } catch (e) {
            console.error('Failed to select game install directory:', e);
        }
    }

    async onClearGameInstallDirectory(): Promise<void> {
        await this.settingsService.setGameInstallDirectory(null);
        await this.onValidateGameInstallDirectory();
    }

    async onValidateGameInstallDirectory(): Promise<void> {
        if (this.validatingGameInstallDir()) return;

        this.validatingGameInstallDir.set(true);
        try {
            await this.settingsService.validateGameInstallDirectory();
        } finally {
            this.validatingGameInstallDir.set(false);
        }
    }

    /**
     * Append one or more Workshop directories.
     *
     * The picker allows a multi-selection; duplicates and empty entries are
     * collapsed by the service, so selecting an already-configured directory
     * leaves the list unchanged.
     */
    onToggleWorkshopScan(event: Event): void {
        const enabled = (event.target as HTMLInputElement).checked;
        // Each list re-reads the switch on its next scan (page entry or an
        // explicit refresh), so persisting is enough; no cross-feature event
        // is needed and none is emitted.
        void this.settingsService.setWorkshopScanEnabled(enabled);
    }

    async onAddRextWorkshopDirectories(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: true,
                title: this.translocoService.translate(
                    'settings.rextWorkshop.selectDirectoryTitle',
                ),
            });
            if (!selected) return;
            const picked = Array.isArray(selected) ? selected : [selected];
            await this.settingsService.setRextWorkshopDirectories([
                ...this.rextWorkshopDirectoriesSig(),
                ...picked,
            ]);
        } catch (e) {
            console.error('Failed to select REXT Workshop directory:', e);
        }
    }

    async onRemoveRextWorkshopDirectory(path: string): Promise<void> {
        await this.settingsService.setRextWorkshopDirectories(
            this.rextWorkshopDirectoriesSig().filter((entry) => entry !== path),
        );
    }

    /** Restores a Workshop item the user removed from the toolbox lists. */
    async onRestoreWorkshopItem(itemId: string): Promise<void> {
        await this.settingsService.setWorkshopItemEnabled(itemId, true);
    }

    async onClearRextWorkshopDirectories(): Promise<void> {
        await this.settingsService.setRextWorkshopDirectories([]);
    }

    /**
     * Persist the REXT transaction backup retention limit.
     *
     * An empty or non-numeric input falls back to the default and an
     * out-of-range number is clamped; the input is rewritten immediately so
     * the field never keeps text the store rejected.
     */
    async onRextBackupLimitChange(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        const next = normalizeRextBackupLimit(
            Number.parseInt(target.value, 10),
        );
        target.value = String(next);
        await this.settingsService.setRextBackupLimit(next);
    }

    /**
     * T036: Remove directory by ID
     */
    async onRemoveDirectory(directoryId: string): Promise<void> {
        await this.directoryService.removeDirectory(directoryId);
    }

    /**
     * T037: Revalidate directory
     */
    async onRevalidateDirectory(directoryId: string): Promise<void> {
        await this.directoryService.revalidateDirectory(directoryId);
    }

    /**
     * Toggle active state of a directory
     */
    async onToggleActive(directoryId: string): Promise<void> {
        await this.directoryService.toggleActive(directoryId);
    }

    /**
     * T004: Check if a directory is currently selected
     */
    isDirectorySelected(directoryId: string): boolean {
        return this.selectedDirectoryIdSig() === directoryId;
    }

    /**
     * T004: Handle directory selection change
     */
    async onDirectorySelect(directoryId: string): Promise<void> {
        await this.directoryService.setSelectedDirectory(directoryId);
    }

    /**
     * Format a timestamp for display
     * @param timestamp Unix timestamp in milliseconds
     * @returns Formatted date string or empty string if timestamp is 0
     */
    async onToggleSteamBoolParam(paramId: string, event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        await this.steamLaunchService.setBoolParamEnabled(
            paramId,
            Boolean(target?.checked),
        );
    }

    async onLaunchSteamGame(): Promise<void> {
        try {
            await this.steamLaunchService.launchGame();
        } catch {
            // Error message is handled via steamLaunchErrorKeySig.
        }
    }

    async onCopySteamArgsText(): Promise<void> {
        await this.steamLaunchService.copyArgsTextToClipboard();
    }

    async onAddSteamKeyValue(): Promise<void> {
        await this.steamLaunchService.setKeyValueParam('key', 'value');
    }

    async onRemoveSteamKeyValue(key: string): Promise<void> {
        await this.steamLaunchService.removeKeyValueParam(key);
    }

    async onSteamKeyValueKeyChange(
        oldKey: string,
        newKey: string,
    ): Promise<void> {
        // Move value to a new key.
        const current = this.steamLaunchKeyValueParamsSig();
        const value = current[oldKey] ?? '';
        await this.steamLaunchService.removeKeyValueParam(oldKey);
        await this.steamLaunchService.setKeyValueParam(newKey, value);
    }

    async onSteamKeyValueValueChange(
        key: string,
        value: string,
    ): Promise<void> {
        await this.steamLaunchService.setKeyValueParam(key, value);
    }

    async onSteamCustomTokensChange(multiline: string): Promise<void> {
        await this.steamLaunchService.setCustomTokensFromText(multiline);
    }

    formatTimestamp(timestamp: number): string {
        if (timestamp === 0) return '';
        return this.datePipe.transform(timestamp, 'short') || '';
    }

    async onToggleModArchive(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        await this.settingsService.setModArchiveEnabled(
            Boolean(target?.checked),
        );
    }

    async onSelectModArchiveDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.modArchive.selectDirectoryTitle',
                ),
            });
            if (selected && typeof selected === 'string') {
                await this.settingsService.setModArchiveDirectory(selected);
            }
        } catch (e) {
            console.error('Failed to select mod archive directory:', e);
        }
    }

    async onClearModArchiveDirectory(): Promise<void> {
        await this.settingsService.setModArchiveDirectory(null);
    }

    async onOpenGameLog(): Promise<void> {
        this.revealingGameLog.set(true);
        this.gameLogErrorKey.set(null);
        try {
            const res = await invoke<{
                kind: string;
                expectedPath?: string;
                message?: string;
            }>('reveal_rwr_game_log');
            if (res.kind === 'notFound')
                this.gameLogErrorKey.set('settings.gameLog.notFound');
            else if (res.kind === 'failed') {
                console.error(
                    '[Settings] reveal rwr_game.log failed:',
                    res.message,
                );
                this.gameLogErrorKey.set('settings.gameLog.error');
            }
        } catch (e) {
            console.error('[Settings] reveal_rwr_game_log invoke failed:', e);
            this.gameLogErrorKey.set('settings.gameLog.error');
        } finally {
            this.revealingGameLog.set(false);
        }
    }
}
