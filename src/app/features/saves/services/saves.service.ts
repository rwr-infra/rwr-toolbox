import { Injectable, signal } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { LocalSavesView } from '../../../shared/models/saves.models';

/**
 * Loads local RWR single-player saves from the Rust backend (`read_local_saves`).
 */
@Injectable({ providedIn: 'root' })
export class SavesService {
    private readonly dataState = signal<LocalSavesView | null>(null);
    private readonly loadingState = signal<boolean>(false);
    private readonly errorKeyState = signal<string | null>(null);
    private readonly errorDetailState = signal<string | null>(null);
    private loadGeneration = 0;

    readonly dataSig = this.dataState.asReadonly();
    readonly loadingSig = this.loadingState.asReadonly();
    readonly errorKeySig = this.errorKeyState.asReadonly();
    readonly errorDetailSig = this.errorDetailState.asReadonly();

    async load(): Promise<void> {
        const gen = ++this.loadGeneration;
        this.loadingState.set(true);
        this.errorKeyState.set(null);
        this.errorDetailState.set(null);
        try {
            const view = await invoke<LocalSavesView>('read_local_saves');
            if (gen !== this.loadGeneration) return;
            this.dataState.set(view);
        } catch (error) {
            if (gen !== this.loadGeneration) return;
            this.errorKeyState.set('saves.errors.loadFailed');
            this.errorDetailState.set(
                error instanceof Error ? error.message : String(error),
            );
        } finally {
            if (gen === this.loadGeneration) {
                this.loadingState.set(false);
            }
        }
    }

    async revealFolder(folderName?: string): Promise<void> {
        this.errorKeyState.set(null);
        this.errorDetailState.set(null);
        try {
            await invoke('reveal_save_folder', {
                folderName: folderName ?? null,
            });
        } catch (error) {
            this.errorKeyState.set('saves.errors.openFolderFailed');
            this.errorDetailState.set(
                error instanceof Error ? error.message : String(error),
            );
        }
    }
}
