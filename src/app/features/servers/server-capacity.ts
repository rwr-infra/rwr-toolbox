import type { Server } from '../../shared/models/server.models';

/**
 * Capacity `tag-mono` modifier classes colored by occupancy.
 * Shared by the Servers table and Dashboard favorite servers table.
 */
export function getCapacityBadgeClass(server: Server): string {
    const { currentPlayers, maxPlayers } = server;
    const occupancy = maxPlayers > 0 ? currentPlayers / maxPlayers : 0;

    if (currentPlayers === 0) return '';
    if (occupancy >= 1.0 || currentPlayers >= maxPlayers) return 'tag-err';
    if (occupancy >= 0.8) return 'tag-warn';
    // >=60% gets info (blue): the theme maps secondary to the same amber
    // as warning, so it could not be told apart from the >=80% tier.
    if (occupancy >= 0.6) return 'tag-info';
    return 'tag-ok';
}

/**
 * i18n key + params for the capacity badge tooltip, translated in the template.
 */
export function getCapacityTitle(server: Server): {
    key: string;
    params: Record<string, number | string>;
} {
    const { currentPlayers, maxPlayers } = server;
    const occupancy = maxPlayers > 0 ? currentPlayers / maxPlayers : 0;
    if (currentPlayers === 0) {
        return { key: 'servers.capacity_empty', params: {} };
    }
    if (occupancy >= 1.0 || currentPlayers >= maxPlayers) {
        return { key: 'servers.capacity_full', params: {} };
    }
    return {
        key: 'servers.capacity_percent',
        params: { percent: Math.round(occupancy * 100) },
    };
}
