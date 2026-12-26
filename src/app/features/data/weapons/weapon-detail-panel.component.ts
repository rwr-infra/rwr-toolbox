import {
    Component,
    computed,
    inject,
    input,
    output,
    ChangeDetectionStrategy,
} from '@angular/core';
import { animate, style, transition, trigger } from '@angular/animations';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { Weapon } from '../../../shared/models/weapons.models';
import { WeaponIconCacheService } from './services/weapon-icon-cache.service';

/**
 * Overlay and side panel showing the selected weapon's fields, image, stance
 * accuracies and file actions. Icon data comes from the host component's cache.
 */
@Component({
    selector: 'app-weapon-detail-panel',
    standalone: true,
    imports: [TranslocoPipe, LucideDynamicIcon],
    templateUrl: './weapon-detail-panel.component.html',
    changeDetection: ChangeDetectionStrategy.Eager,
    animations: [
        trigger('slideIn', [
            transition(':enter', [
                style({ transform: 'translateX(100%)' }),
                animate(
                    '300ms ease-out',
                    style({ transform: 'translateX(0)' }),
                ),
            ]),
            transition(':leave', [
                animate(
                    '250ms ease-in',
                    style({ transform: 'translateX(100%)' }),
                ),
            ]),
        ]),
    ],
})
export class WeaponDetailPanelComponent {
    private weaponIcons = inject(WeaponIconCacheService);

    readonly isOpen = input.required<boolean>();
    readonly weapon = input<Weapon | null>(null);

    readonly close = output<void>();
    readonly openInEditor = output<Weapon>();
    readonly copyPath = output<Weapon>();

    // Feature 007: Icon mapping for weapon types
    readonly WEAPON_ICONS: Record<string, string> = {
        // Assault rifles
        assault_rifle: 'crosshair',
        rifle_assault: 'crosshair',
        m4: 'crosshair',
        ak47: 'crosshair',

        // SMGs
        smg: 'crosshair',
        submachine_gun: 'crosshair',
        mp5: 'crosshair',

        // Pistols
        pistol: 'crosshair',
        sidearm: 'crosshair',

        // Sniper rifles
        sniper: 'crosshair',
        sniper_rifle: 'crosshair',

        // LMGs
        lmg: 'zap',
        machine_gun: 'zap',

        // Shotguns
        shotgun: 'crosshair',

        // Heavy weapons
        rpg: 'zap',
        rocket_launcher: 'zap',
    };

    readonly iconUrl = computed(() => {
        const weapon = this.weapon();
        return weapon ? this.weaponIcons.getIconUrl(weapon) : '';
    });

    readonly iconLoading = computed(() => {
        const weapon = this.weapon();
        return weapon
            ? this.weaponIcons.loadingIcons().has(weapon.key || '')
            : false;
    });

    /** Feature 007: Get icon name for weapon type (for detail panel display) */
    getIconForWeaponType(weaponType: string): string {
        const icon = this.WEAPON_ICONS[weaponType];
        if (!icon) {
            console.warn(
                `[WeaponsComponent] No icon mapping for weapon type: "${weaponType}". Using fallback "box" icon.`,
            );
            return 'box';
        }
        return icon;
    }

    /** Handle image load error */
    onWeaponImageError(): void {
        // Image loading failed - silently ignore
    }
}
