import {
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    ElementRef,
    HostListener,
    Injector,
    OnInit,
    ViewChild,
    afterNextRender,
    computed,
    inject,
    signal,
} from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    EmptyStateComponent,
    LabelValueComponent,
    MapPreviewModalComponent,
    PageHeaderComponent,
    SectionTitleComponent,
    StatCardComponent,
} from '../../shared/components';
import type { MapPreviewTarget } from '../../shared/services/map-preview.service';
import { SaveSlotType, SaveSlotView } from '../../shared/models/saves.models';
import { SavesService } from './services/saves.service';
import { ShellStateService } from '../../core/services/shell-state.service';

@Component({
    selector: 'app-saves',
    standalone: true,
    imports: [
        TranslocoDirective,
        LucideDynamicIcon,
        PageHeaderComponent,
        StatCardComponent,
        SectionTitleComponent,
        LabelValueComponent,
        MapPreviewModalComponent,
        EmptyStateComponent,
    ],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './saves.component.html',
})
export class SavesComponent implements OnInit {
    private savesService = inject(SavesService);
    private shellState = inject(ShellStateService);
    private transloco = inject(TranslocoService);
    private destroyRef = inject(DestroyRef);
    private injector = inject(Injector);

    @ViewChild('drawerPanel')
    private drawerPanelRef?: ElementRef<HTMLElement>;
    @ViewChild('drawerCloseBtn')
    private drawerCloseBtnRef?: ElementRef<HTMLButtonElement>;
    private previousFocus: HTMLElement | null = null;
    private readonly activeLang = signal<string>(
        this.transloco.getActiveLang() || 'en',
    );

    readonly data = this.savesService.dataSig;
    readonly loading = this.savesService.loadingSig;
    readonly errorKey = this.savesService.errorKeySig;
    readonly errorDetail = this.savesService.errorDetailSig;

    readonly searchTerm = signal('');
    readonly typeFilter = signal<'all' | SaveSlotType>('all');
    readonly selectedFolder = signal<string | null>(null);
    readonly mapPreviewTarget = signal<MapPreviewTarget | null>(null);

    readonly summary = computed(() => this.data()?.summary ?? null);

    readonly kdRatio = computed(() => {
        const s = this.summary()?.stats;
        if (!s) return '0.00';
        if (s.deaths === 0) return s.kills.toFixed(2);
        return (s.kills / s.deaths).toFixed(2);
    });

    readonly filteredSaves = computed(() => {
        const saves = this.data()?.saves ?? [];
        const term = this.searchTerm().trim().toLowerCase();
        const type = this.typeFilter();

        return saves.filter((slot) => {
            if (type !== 'all' && slot.saveType !== type) {
                return false;
            }
            if (!term) {
                return true;
            }
            const haystack = [
                slot.folderName,
                slot.header?.mapName ?? '',
                slot.header?.factionName ?? '',
                slot.person?.name ?? '',
                slot.header?.localSoldierName ?? '',
                slot.header?.localUsername ?? '',
                slot.profileUsername ?? '',
            ]
                .join(' ')
                .toLowerCase();
            return haystack.includes(term);
        });
    });

    readonly selectedSave = computed<SaveSlotView | null>(() => {
        const folder = this.selectedFolder();
        if (!folder) return null;
        return (
            this.filteredSaves().find((s) => s.folderName === folder) ?? null
        );
    });

    constructor() {
        this.transloco.langChanges$
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe((lang) => this.activeLang.set(lang));
    }

    ngOnInit(): void {
        void this.savesService.load();
    }

    onRefresh(): void {
        void this.savesService.load();
    }

    onOpenRootFolder(): void {
        void this.savesService.revealFolder();
    }

    onOpenSlotFolder(slot: SaveSlotView, event?: Event): void {
        event?.stopPropagation();
        void this.savesService.revealFolder(slot.folderName);
    }

    onSelectSave(slot: SaveSlotView): void {
        if (this.selectedFolder() === slot.folderName) {
            this.onCloseDetail();
            return;
        }
        if (!this.selectedFolder()) {
            this.previousFocus =
                document.activeElement instanceof HTMLElement
                    ? document.activeElement
                    : null;
        }
        this.selectedFolder.set(slot.folderName);
        afterNextRender(
            () => {
                if (this.selectedSave()) {
                    this.drawerCloseBtnRef?.nativeElement.focus();
                }
            },
            { injector: this.injector },
        );
    }

    onCloseDetail(): void {
        if (!this.selectedFolder()) return;
        this.selectedFolder.set(null);
        const returnFocus = this.previousFocus;
        this.previousFocus = null;
        if (returnFocus?.isConnected) {
            afterNextRender(
                () => {
                    returnFocus.focus();
                },
                { injector: this.injector },
            );
        }
    }

    @HostListener('document:keydown', ['$event'])
    onKeydown(event: KeyboardEvent): void {
        if (!this.selectedSave() || this.mapPreviewTarget()) return;
        if (
            this.shellState.statusDrawerOpen() ||
            document.querySelector('[data-shell-overlay]')
        ) {
            return;
        }
        if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            this.onCloseDetail();
            return;
        }
        if (event.key === 'Tab') {
            const container = this.drawerPanelRef?.nativeElement;
            if (!container) return;
            const focusables = Array.from(
                container.querySelectorAll<HTMLElement>(
                    'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
                ),
            );
            if (focusables.length === 0) return;
            const first = focusables[0]!;
            const last = focusables[focusables.length - 1]!;
            const active = document.activeElement as HTMLElement | null;
            if (event.shiftKey) {
                if (
                    !active ||
                    active === first ||
                    !container.contains(active)
                ) {
                    event.preventDefault();
                    last.focus();
                }
            } else if (
                !active ||
                active === last ||
                !container.contains(active)
            ) {
                event.preventDefault();
                first.focus();
            }
        }
    }

    onPreviewMap(slot: SaveSlotView, event?: Event): void {
        event?.stopPropagation();
        const mapPath = slot.header?.mapPath;
        if (!mapPath) return;
        this.mapPreviewTarget.set({
            mapName: slot.header?.mapName || mapPath,
            mapId: mapPath,
        });
    }

    closeMapPreview(): void {
        this.mapPreviewTarget.set(null);
    }

    onSearchInput(event: Event): void {
        this.searchTerm.set((event.target as HTMLInputElement).value);
    }

    onTypeFilterChange(event: Event): void {
        this.typeFilter.set(
            (event.target as HTMLSelectElement).value as 'all' | SaveSlotType,
        );
    }

    hasDisplayedMetagame(slot: SaveSlotView): boolean {
        const m = slot.metagame;
        if (!m) return false;
        return (
            m.enemyAiAccuracy != null ||
            m.fellowAiAccuracy != null ||
            m.xpFactor != null ||
            m.rpFactor != null ||
            m.stageCount > 0
        );
    }

    saveTypeBadgeClass(type: SaveSlotType): string {
        switch (type) {
            case 'campaign':
                return 'tag-ok';
            case 'battle':
                return 'tag-info';
            case 'default':
                return 'tag-warn';
            default:
                return '';
        }
    }

    /**
     * RWR writes `total_playing_time="0.000000"` into `game.xml` headers on
     * most saves while recording the actual duration in `*.profile`.
     */
    slotPlayTimeSecs(slot: SaveSlotView): number | null {
        const profile = slot.profileStats?.timePlayedSecs;
        if (
            typeof profile === 'number' &&
            Number.isFinite(profile) &&
            profile > 0
        ) {
            return profile;
        }
        const header = slot.header?.totalPlayingTimeSecs;
        if (
            typeof header === 'number' &&
            Number.isFinite(header) &&
            header > 0
        ) {
            return header;
        }
        if (
            typeof profile === 'number' &&
            Number.isFinite(profile) &&
            profile >= 0
        ) {
            return profile;
        }
        if (
            typeof header === 'number' &&
            Number.isFinite(header) &&
            header >= 0
        ) {
            return header;
        }
        return null;
    }

    formatFinite(value: number | null | undefined, digits: number): string {
        if (typeof value !== 'number' || !Number.isFinite(value)) {
            return '-';
        }
        return value.toFixed(digits);
    }

    formatDuration(seconds: number | null | undefined): string {
        if (
            typeof seconds !== 'number' ||
            !Number.isFinite(seconds) ||
            seconds < 0
        ) {
            return '-';
        }
        if (seconds > 0 && seconds < 60) {
            return this.transloco.translate('saves.duration.seconds', {
                seconds: Math.round(seconds),
            });
        }
        const totalMins = Math.floor(seconds / 60);
        const hours = Math.floor(totalMins / 60);
        const mins = totalMins % 60;
        if (hours > 0) {
            return this.transloco.translate('saves.duration.hoursMinutes', {
                hours,
                minutes: mins,
            });
        }
        return this.transloco.translate('saves.duration.minutes', {
            minutes: mins,
        });
    }

    formatBytes(bytes: number): string {
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
    }

    formatTimestamp(ms: number): string {
        if (!ms) return '-';
        const locale = this.activeLang().startsWith('zh') ? 'zh-CN' : 'en-US';
        return new Date(ms).toLocaleString(locale, { hour12: false });
    }

    formatHeaderDatetime(raw: string | null | undefined): string {
        const trimmed = raw?.trim();
        if (!trimmed) return '-';
        const parsed = Date.parse(trimmed);
        if (!Number.isFinite(parsed)) {
            return trimmed;
        }
        return this.formatTimestamp(parsed);
    }
}
