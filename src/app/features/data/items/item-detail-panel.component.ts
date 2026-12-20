import { Component, computed, inject, input, output } from '@angular/core';
import {
    animate,
    state,
    style,
    transition,
    trigger,
} from '@angular/animations';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideAngularModule } from 'lucide-angular';
import {
    GenericItem,
    getItemSlot,
    isCarryItem,
} from '../../../shared/models/items.models';
import { getExtendedValue as resolveExtendedValue } from './item-display.utils';
import { ItemIconCacheService } from './services/item-icon-cache.service';

/** Serialized modifier shape rendered by the detail panel. */
interface ItemModifierView {
    _id?: string;
    class?: string;
    value?: number | null;
    inputCharacterState?: string;
    outputCharacterState?: string;
    consumesItem?: boolean;
}

/**
 * Overlay and side panel showing the selected item's fields, image, modifiers
 * and file actions. Icon data comes from the host component's icon cache.
 */
@Component({
    selector: 'app-item-detail-panel',
    standalone: true,
    imports: [TranslocoPipe, LucideAngularModule],
    templateUrl: './item-detail-panel.component.html',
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
export class ItemDetailPanelComponent {
    private itemIcons = inject(ItemIconCacheService);

    readonly isOpen = input.required<boolean>();
    readonly item = input<GenericItem | null>(null);

    readonly close = output<void>();
    readonly openInEditor = output<GenericItem>();
    readonly copyPath = output<GenericItem>();

    // Feature 007: Icon mapping for item types
    readonly ITEM_ICONS: Record<string, string> = {
        // Medical items
        medkit: 'heart',
        bandage: 'heart',
        first_aid: 'heart',
        health: 'heart',

        // Protection
        armor: 'shield',
        helmet: 'shield',
        vest: 'shield',
        body_armor: 'shield',

        // Food/Consumables
        food: 'coffee',
        ration: 'coffee',
        drink: 'coffee',
        consumable: 'coffee',

        // Ammunition
        ammunition: 'package',
        ammo: 'package',
        magazine: 'package',
        bullet: 'package',

        // Explosives
        grenade: 'sparkles',
        explosive: 'sparkles',
        c4: 'sparkles',
        rocket: 'sparkles',

        // Equipment/Tools
        tool: 'wrench',
        radio: 'radio',
        equipment: 'wrench',
    };

    readonly getExtendedValue = resolveExtendedValue;

    readonly iconUrl = computed(() => {
        const item = this.item();
        return item ? this.itemIcons.getIconUrl(item) : '';
    });

    readonly iconLoading = computed(() => {
        const item = this.item();
        return item ? this.itemIcons.loadingIcons().has(item.key || '') : false;
    });

    /** Get slot value for display (null-safe for VisualItem) */
    getItemSlotValue(): string | undefined {
        const item = this.item();
        return item ? getItemSlot(item) : undefined;
    }

    /** Feature 007: Get icon name for item type (for detail panel display) */
    getIconForItemType(itemType: string): string {
        const icon = this.ITEM_ICONS[itemType];
        if (!icon) {
            console.warn(
                `[ItemsComponent] No icon mapping for item type: "${itemType}". Using fallback "box" icon.`,
            );
            return 'box';
        }
        return icon;
    }

    /** Handle image load error */
    onItemImageError(): void {
        // Image loading failed - silently ignore
    }

    /** Helper to safely check if item has capacity */
    hasCapacity(item: GenericItem): boolean {
        return item.capacity !== null && item.capacity !== undefined;
    }

    /** Helper to safely check if item has commonness */
    hasCommonness(item: GenericItem): boolean {
        return item.commonness !== null && item.commonness !== undefined;
    }

    /** Helper to safely check if item has modifiers */
    hasModifiers(item: GenericItem): boolean {
        return (
            item.modifiers !== null &&
            item.modifiers !== undefined &&
            item.modifiers.length > 0
        );
    }

    /** Helper to safely get capacity */
    getCapacity(item: GenericItem): any {
        return item.capacity;
    }

    /** Helper to safely get commonness */
    getCommonness(item: GenericItem): any {
        return item.commonness;
    }

    /** Helper to safely get modifiers */
    getModifiers(item: GenericItem): ItemModifierView[] {
        return item.modifiers || [];
    }

    /** Helper to safely get transformOnConsume from CarryItem */
    getTransformOnConsume(item: GenericItem): string | undefined {
        return isCarryItem(item) ? item.transformOnConsume : undefined;
    }

    /** Helper to safely get timeToLive from CarryItem */
    getTimeToLive(item: GenericItem): number | undefined {
        return isCarryItem(item) ? item.timeToLive : undefined;
    }

    /** Helper to safely get draggable from CarryItem */
    getDraggable(item: GenericItem): boolean | undefined {
        return isCarryItem(item) ? item.draggable : undefined;
    }

    /** Type guard to check if item is a CarryItem (exposed for template) */
    readonly isCarryItem = isCarryItem;
}
