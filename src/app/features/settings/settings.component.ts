import { Component, ChangeDetectionStrategy } from '@angular/core';
import { TranslocoDirective } from '@jsverse/transloco';
import { PageHeaderComponent } from '../../shared/components';
import { SettingsDirectoriesComponent } from './settings-directories.component';
import { SettingsGameLogComponent } from './settings-game-log.component';
import { SettingsGeneralComponent } from './settings-general.component';
import { SettingsModArchiveComponent } from './settings-mod-archive.component';
import { SettingsSteamLaunchComponent } from './settings-steam-launch.component';

/**
 * Settings page shell: language/theme, Steam launch, mod archive, game log
 * and directory management are split into their own components.
 */
@Component({
    selector: 'app-settings',
    standalone: true,
    imports: [
        PageHeaderComponent,
        TranslocoDirective,
        SettingsGeneralComponent,
        SettingsSteamLaunchComponent,
        SettingsModArchiveComponent,
        SettingsGameLogComponent,
        SettingsDirectoriesComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings.component.html',
})
export class SettingsComponent {}
