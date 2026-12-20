import { Component, inject, ChangeDetectionStrategy } from '@angular/core';
import { CommonModule } from '@angular/common';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { SteamLaunchService } from './services/steam-launch.service';

/**
 * Steam launch parameters card.
 */
@Component({
    selector: 'app-settings-steam-launch',
    standalone: true,
    imports: [CommonModule, TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-steam-launch.component.html',
})
export class SettingsSteamLaunchComponent {
    private steamLaunchService = inject(SteamLaunchService);

    /** Steam launch */
    readonly steamLaunchBoolParamsSig = this.steamLaunchService.boolParamsSig;
    readonly steamLaunchKeyValueParamsSig =
        this.steamLaunchService.keyValueParamsSig;
    readonly steamLaunchCustomTokensSig =
        this.steamLaunchService.customTokensSig;
    readonly steamLaunchArgsTextSig = this.steamLaunchService.argsText;
    readonly steamLaunchIsLaunchingSig = this.steamLaunchService.isLaunching;
    readonly steamLaunchErrorKeySig = this.steamLaunchService.errorKey;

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
}
