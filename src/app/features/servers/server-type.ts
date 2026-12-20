import { Server, ServerType } from '../../shared/models/server.models';

/**
 * Classify a server as official, mod, or other.
 * Official: realm is non-blank. Mod: non-official with mod flag set.
 */
export function getServerType(
    server: Pick<Server, 'realm' | 'mod'>,
): ServerType {
    if ((server.realm ?? '').trim().length > 0) {
        return 'official';
    }
    if (server.mod === true) {
        return 'mod';
    }
    return 'other';
}
