import {
    Component,
    inject,
    OnInit,
    OnDestroy,
    ChangeDetectionStrategy,
    computed,
    effect,
    signal,
} from '@angular/core';

import { FormsModule } from '@angular/forms';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { HotkeyService } from './services/hotkey.service';
import {
    IHotkeyConfigItem,
    IHotkeyConflict,
} from '../../shared/models/hotkeys.models';
import {
    EmptyStateComponent,
    PageHeaderComponent,
} from '../../shared/components';

@Component({
    selector: 'app-hotkeys',
    imports: [
        PageHeaderComponent,
        EmptyStateComponent,
        FormsModule,
        LucideDynamicIcon,
        TranslocoDirective,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './hotkeys.component.html',
})
export class HotkeysComponent implements OnInit, OnDestroy {
    private hotkeyService = inject(HotkeyService);
    private transloco = inject(TranslocoService);

    // Use signals directly from service (refactored to Signal pattern)
    readonly loading = this.hotkeyService.loadingSig;
    readonly error = this.hotkeyService.errorSig;
    readonly profiles = this.hotkeyService.profilesSig;
    readonly currentConfig = this.hotkeyService.currentConfigSig;
    readonly activeProfile = this.hotkeyService.activeProfileSig;

    /** Currently selected profile in the inline editor (falls back to active, then first). */
    readonly selectedProfileId = signal<string | null>(null);
    readonly selectedProfile = computed(() => {
        const list = this.profiles().profiles;
        const id = this.selectedProfileId();
        return (
            list.find((p) => p.id === id) ??
            this.activeProfile() ??
            list[0] ??
            null
        );
    });

    // Inline editor draft state for selectedProfile()
    inlineProfileId: string | null = null;
    inlineLoadedUpdatedAt: number | null = null;
    inlineTitle = '';
    inlineConfig: IHotkeyConfigItem[] = [];
    inlineDirty = false;

    // UI State
    activeTab: 'read' | 'profiles' = 'read';
    showCreateModal = false;
    showDeleteConfirm = false;
    profileToDelete: string | null = null;
    showImportFromClipboardModal = false;
    clipboardImportError: string | null = null;
    shareError: string | null = null;

    /** Real missing-file state, set only from the readFromGame error path. */
    readonly hotkeysFileMissing = signal(false);

    /** Auto-dismissed success feedback (apply / share / import). */
    readonly successMessageKey = signal<string | null>(null);
    readonly successDescriptionKey = signal<string | null>(null);
    private successTimer: ReturnType<typeof setTimeout> | undefined;

    // New/Edit Profile Form
    newProfileTitle = '';
    newProfileConfig: IHotkeyConfigItem[] = [];
    editingProfileId: string | null = null;

    constructor() {
        effect(() => {
            const selected = this.selectedProfile();
            if (!selected) {
                this.inlineProfileId = null;
                this.inlineLoadedUpdatedAt = null;
                this.inlineTitle = '';
                this.inlineConfig = [];
                this.inlineDirty = false;
                return;
            }

            const switched = selected.id !== this.inlineProfileId;
            const refreshed =
                !this.inlineDirty &&
                selected.updatedAt !== this.inlineLoadedUpdatedAt;
            if (switched || refreshed) {
                this.inlineProfileId = selected.id;
                this.inlineLoadedUpdatedAt = selected.updatedAt;
                this.inlineTitle = selected.title;
                this.inlineConfig = selected.config.map((item) => ({
                    ...item,
                }));
                this.inlineDirty = false;
            }
        });
    }

    ngOnInit(): void {
        this.hotkeyService.initialize().subscribe({
            error: (err) => console.error('Failed to initialize:', err),
        });
    }

    ngOnDestroy(): void {
        clearTimeout(this.successTimer);
    }

    /**
     * Read hotkeys from game
     */
    onReadFromGame(): void {
        this.hotkeyService.readFromGame().subscribe({
            next: (config) => {
                this.hotkeysFileMissing.set(false);
                const defaultProfileTitle = this.transloco.translate(
                    'hotkeys.default_profile_title',
                );
                this.hotkeyService
                    .syncReadConfigToProfilesWhenEmpty(
                        defaultProfileTitle,
                        config,
                    )
                    .subscribe({
                        error: (err) =>
                            console.error('Failed to sync profiles:', err),
                    });
            },
            error: (err) => {
                // The service maps Tauri errors to i18n keys; a missing
                // hotkeys.xml surfaces the create-and-auto-import action.
                if (err === 'hotkeys.hotkeys_file_missing') {
                    this.hotkeysFileMissing.set(true);
                }
                console.error('Failed to read hotkeys:', err);
            },
        });
    }

    onCreateDefaultHotkeys(): void {
        const defaultProfileTitle = this.transloco.translate(
            'hotkeys.default_profile_title',
        );

        this.hotkeyService
            .createDefaultHotkeysAndActivateProfile(defaultProfileTitle)
            .subscribe({
                next: () => {
                    this.hotkeysFileMissing.set(false);
                    this.showAutoDismissSuccess(
                        'hotkeys.import_success',
                        'hotkeys.create_default_success_desc',
                    );
                },
                error: (err) =>
                    console.error('Failed to create default hotkeys:', err),
            });
    }

    /**
     * Create or update profile
     */
    onCreateProfile(): void {
        if (!this.newProfileTitle.trim()) {
            return;
        }

        if (this.editingProfileId) {
            // Update existing profile
            this.hotkeyService
                .updateProfile(this.editingProfileId, {
                    title: this.newProfileTitle,
                    config: this.newProfileConfig,
                })
                .subscribe({
                    next: () => {
                        this.inlineDirty = false;
                        this.closeModal();
                    },
                    error: (err) =>
                        console.error('Failed to update profile:', err),
                });
        } else {
            // Create new profile
            this.hotkeyService
                .createProfile({
                    title: this.newProfileTitle,
                    config: this.newProfileConfig,
                })
                .subscribe({
                    next: (created) => {
                        this.selectedProfileId.set(created.id);
                        this.closeModal();
                    },
                    error: (err) =>
                        console.error('Failed to create profile:', err),
                });
        }
    }

    /**
     * Close modal and reset form
     */
    closeModal(): void {
        this.newProfileTitle = '';
        this.newProfileConfig = [];
        this.editingProfileId = null;
        this.showCreateModal = false;
    }

    /**
     * Open create modal with optional initial config
     */
    openCreateModal(initialConfig?: IHotkeyConfigItem[]): void {
        this.editingProfileId = null;
        this.newProfileTitle = '';
        this.newProfileConfig = initialConfig
            ? initialConfig.map((item) => ({ ...item }))
            : [];
        this.showCreateModal = true;
    }

    /**
     * Open edit modal for existing profile
     */
    openEditProfileModal(id: string): void {
        const profile = this.profiles()?.profiles.find((p) => p.id === id);
        if (!profile) {
            console.error('Profile not found:', id);
            return;
        }

        this.editingProfileId = id;
        this.newProfileTitle = profile.title;
        this.newProfileConfig = profile.config.map((item) => ({ ...item }));
        this.showCreateModal = true;
    }

    /**
     * Add new hotkey to new profile
     */
    onAddHotkey(): void {
        this.newProfileConfig.push({ label: '', value: '' });
    }

    /**
     * Remove hotkey from new profile
     */
    onRemoveHotkey(index: number): void {
        this.newProfileConfig.splice(index, 1);
    }

    /**
     * Delete profile
     */
    onDeleteProfile(id: string): void {
        this.profileToDelete = id;
        this.showDeleteConfirm = true;
    }

    confirmDelete(): void {
        if (this.profileToDelete) {
            const deletedId = this.profileToDelete;
            this.hotkeyService.deleteProfile(deletedId).subscribe({
                next: () => {
                    if (this.selectedProfileId() === deletedId) {
                        this.selectedProfileId.set(null);
                    }
                    this.showDeleteConfirm = false;
                    this.profileToDelete = null;
                },
                error: (err) => console.error('Failed to delete:', err),
            });
        }
    }

    /**
     * Apply profile to game
     */
    onApplyProfile(id: string): void {
        this.hotkeyService.applyProfile(id).subscribe({
            next: () =>
                this.showAutoDismissSuccess(
                    'hotkeys.apply_success',
                    'hotkeys.apply_success_desc',
                ),
            error: (err) => console.error('Failed to apply profile:', err),
        });
    }

    /**
     * Export profile
     */
    async onExportProfile(id: string): Promise<void> {
        try {
            await this.hotkeyService.exportProfile(id);
        } catch (err) {
            console.error('Failed to export:', err);
        }
    }

    /**
     * Import profile
     */
    async onImportProfile(): Promise<void> {
        try {
            await this.hotkeyService.importProfile();
        } catch (err) {
            console.error('Failed to import:', err);
        }
    }

    /**
     * Open hotkeys.xml in external editor
     */
    async onOpenInEditor(): Promise<void> {
        try {
            await this.hotkeyService.openInEditor();
        } catch (err) {
            console.error('Failed to open editor:', err);
        }
    }

    /**
     * Switch tab
     */
    switchTab(tab: 'read' | 'profiles'): void {
        this.activeTab = tab;
    }

    /**
     * Get game path (first valid scan directory)
     */
    get gamePath(): string | undefined {
        return this.hotkeyService.getConfiguredGamePath() ?? undefined;
    }

    /**
     * Check if game path is configured
     */
    get isGamePathConfigured(): boolean {
        return !!this.gamePath;
    }

    /**
     * Share profile to clipboard
     */
    async onShareProfile(id: string): Promise<void> {
        this.shareError = null;

        try {
            await this.hotkeyService.shareProfile(id);
            this.showAutoDismissSuccess(
                'hotkeys.share_success',
                'hotkeys.share_success_desc',
            );
        } catch (err) {
            console.error('Failed to share profile:', err);
            this.shareError =
                typeof err === 'string' ? err : 'hotkeys.share_failed';
        }
    }

    /**
     * Import profile from clipboard
     */
    async onImportFromClipboard(): Promise<void> {
        this.clipboardImportError = null;

        try {
            const isValid = await this.hotkeyService.validateClipboard();
            if (!isValid) {
                this.clipboardImportError = 'hotkeys.import_invalid_format';
                this.showImportFromClipboardModal = true;
                return;
            }

            await this.hotkeyService.importProfileFromClipboard();
            this.showAutoDismissSuccess(
                'hotkeys.import_success',
                'hotkeys.import_success_desc',
            );
        } catch (err) {
            this.clipboardImportError = this.mapClipboardErrorToKey(err);
            this.showImportFromClipboardModal = true;
        }
    }

    /**
     * Show an inline success notice that dismisses itself after a short delay.
     */
    private showAutoDismissSuccess(
        messageKey: string,
        descriptionKey?: string,
    ): void {
        clearTimeout(this.successTimer);
        this.successMessageKey.set(messageKey);
        this.successDescriptionKey.set(descriptionKey ?? null);
        this.successTimer = setTimeout(() => {
            this.successMessageKey.set(null);
            this.successDescriptionKey.set(null);
            this.successTimer = undefined;
        }, 2500);
    }

    getDisplayText(message: string | null): string {
        if (!message) {
            return '';
        }

        const looksLikeI18nKey = /^[A-Za-z0-9_.-]+$/.test(message);
        return looksLikeI18nKey ? this.transloco.translate(message) : message;
    }

    private mapClipboardErrorToKey(error: unknown): string {
        const rawMessage =
            typeof error === 'string'
                ? error
                : error instanceof Error
                  ? error.message
                  : '';

        switch (rawMessage) {
            case 'Invalid format':
            case 'Invalid share format':
                return 'hotkeys.import_invalid_format';
            case 'Clipboard is empty':
                return 'hotkeys.clipboard_empty';
            default:
                return rawMessage.startsWith('hotkeys.')
                    ? rawMessage
                    : 'hotkeys.import_failed';
        }
    }

    /**
     * Select a profile in the inline editor
     */
    selectProfile(id: string): void {
        if (this.selectedProfileId() === id) {
            return;
        }
        this.inlineDirty = false;
        this.selectedProfileId.set(id);
    }

    onInlineEdit(): void {
        this.inlineDirty = true;
    }

    onAddInlineHotkey(): void {
        this.inlineConfig.push({ label: '', value: '' });
        this.inlineDirty = true;
    }

    onRemoveInlineHotkey(index: number): void {
        this.inlineConfig.splice(index, 1);
        this.inlineDirty = true;
    }

    onCancelInlineEdit(): void {
        const selected = this.selectedProfile();
        if (!selected) {
            return;
        }
        this.inlineTitle = selected.title;
        this.inlineConfig = selected.config.map((item) => ({ ...item }));
        this.inlineLoadedUpdatedAt = selected.updatedAt;
        this.inlineDirty = false;
    }

    onSaveInlineProfile(): void {
        const selected = this.selectedProfile();
        if (
            !selected ||
            !this.inlineTitle.trim() ||
            this.inlineConfig.length === 0
        ) {
            return;
        }
        this.hotkeyService
            .updateProfile(selected.id, {
                title: this.inlineTitle,
                config: this.inlineConfig.map((item) => ({ ...item })),
            })
            .subscribe({
                next: () => {
                    this.inlineDirty = false;
                },
                error: (err) =>
                    console.error('Failed to save inline profile:', err),
            });
    }

    /**
     * Dismiss the inline success notice manually
     */
    dismissSuccess(): void {
        clearTimeout(this.successTimer);
        this.successTimer = undefined;
        this.successMessageKey.set(null);
        this.successDescriptionKey.set(null);
    }

    /**
     * Close clipboard modal
     */
    closeClipboardModal(): void {
        this.showImportFromClipboardModal = false;
        this.clipboardImportError = null;
    }

    /**
     * Duplicate values inside the profile being created/edited (empty rows
     * do not count). Re-evaluated on every CD pass, which is fine for the
     * small row counts of a hotkey profile.
     */
    get newProfileConflicts(): IHotkeyConflict[] {
        return this.hotkeyService.detectConflicts(
            this.newProfileConfig.filter(
                (item) => item.value.trim().length > 0,
            ),
        );
    }

    get conflictValuesText(): string {
        return this.newProfileConflicts
            .map((conflict) => conflict.keyCombination)
            .join(', ');
    }

    get inlineConflicts(): IHotkeyConflict[] {
        return this.hotkeyService.detectConflicts(
            this.inlineConfig.filter((item) => item.value.trim().length > 0),
        );
    }

    get inlineConflictValuesText(): string {
        return this.inlineConflicts
            .map((conflict) => conflict.keyCombination)
            .join(', ');
    }

    /**
     * Format timestamp to readable date string
     */
    formatDate(timestamp: number): string {
        const lang = this.transloco.getActiveLang();
        const locale = lang?.startsWith('zh') ? 'zh-CN' : 'en-US';
        return new Date(timestamp).toLocaleString(locale, { hour12: false });
    }
}
