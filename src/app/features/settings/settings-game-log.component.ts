import { Component, signal, ChangeDetectionStrategy } from '@angular/core';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { invoke } from '@tauri-apps/api/core';

/**
 * Game log card.
 */
@Component({
    selector: 'app-settings-game-log',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-game-log.component.html',
})
export class SettingsGameLogComponent {
    /** Game log */
    private readonly gameLogErrorKey = signal<string | null>(null);
    readonly gameLogErrorKeySig = this.gameLogErrorKey.asReadonly();
    private readonly revealingGameLog = signal(false);
    readonly revealingGameLogSig = this.revealingGameLog.asReadonly();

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
