import { Component, ChangeDetectionStrategy } from '@angular/core';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { PageHeaderComponent } from '../../shared/components';
import { SettingsDirectoriesComponent } from './settings-directories.component';
import { SettingsGeneralComponent } from './settings-general.component';
import { SettingsModArchiveComponent } from './settings-mod-archive.component';
import { SettingsRextComponent } from './settings-rext.component';
import { SettingsScanDirectoriesComponent } from './settings-scan-directories.component';
import { SettingsSteamLaunchComponent } from './settings-steam-launch.component';
import { SettingsWorkshopComponent } from './settings-workshop.component';

/**
 * Settings page shell grouped by user mental model:
 * General -> Game & Log -> Steam Launch -> Workshop (shared) ->
 * RWRMI Mod Archive & REXT Plugins -> Data Scan Directories.
 */
@Component({
    selector: 'app-settings',
    standalone: true,
    imports: [
        PageHeaderComponent,
        TranslocoDirective,
        LucideDynamicIcon,
        SettingsGeneralComponent,
        SettingsDirectoriesComponent,
        SettingsSteamLaunchComponent,
        SettingsWorkshopComponent,
        SettingsModArchiveComponent,
        SettingsRextComponent,
        SettingsScanDirectoriesComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings.component.html',
})
export class SettingsComponent {}
