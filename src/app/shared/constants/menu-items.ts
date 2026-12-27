import { MenuItem } from '../interfaces/menu-item.interface';

/**
 * Main navigation menu structure for RWR Toolbox
 * Labels and descriptions are keys for Transloco translation
 *
 * Visual order places Local Mods before Data; shortcuts stay strictly mapped
 * via AppComponent.getShortcutEntries() (sorted by shortcut number):
 *   Ctrl+1..4 -> Dashboard / Servers / Players / Data
 *   Ctrl+5    -> RWRMI (/mods/install; its highlight also covers
 *                /mods/bundle and /mods/assets)
 *   Ctrl+6..8 -> Hotkeys / Settings / About
 * The Local Mods group itself carries no shortcut: pressing Ctrl+N resolves
 * against items that own both a shortcut and a link (group has none), so the
 * mapping can never drift back to the old off-by-one behavior.
 */
export const MAIN_MENU_ITEMS: MenuItem[] = [
    {
        label: 'menu.dashboard',
        icon: 'layout-dashboard',
        link: '/dashboard',
        shortcut: 'Ctrl+1',
        description: 'menu.dashboard_desc',
    },
    {
        label: 'menu.servers',
        icon: 'server',
        link: '/servers',
        shortcut: 'Ctrl+2',
        description: 'menu.servers_desc',
    },
    {
        label: 'menu.players',
        icon: 'users',
        link: '/players',
        shortcut: 'Ctrl+3',
        description: 'menu.players_desc',
    },
    {
        label: 'menu.mods',
        icon: 'package',
        description: 'menu.mods_desc',
        children: [
            {
                label: 'menu.mods_rwrmi',
                icon: 'package',
                link: '/mods/install',
                shortcut: 'Ctrl+5',
                description: 'menu.mods_rwrmi_desc',
            },
            {
                label: 'menu.mods_rext',
                icon: 'puzzle',
                link: '/mods/rext',
                description: 'menu.mods_rext_desc',
            },
        ],
    },
    {
        label: 'menu.data',
        icon: 'database',
        link: '/data',
        shortcut: 'Ctrl+4',
        description: 'menu.data_desc',
    },
    {
        label: 'menu.saves',
        icon: 'hard-drive',
        link: '/saves',
        description: 'menu.saves_desc',
    },
    {
        label: 'menu.hotkeys',
        icon: 'keyboard',
        link: '/hotkeys',
        shortcut: 'Ctrl+6',
        description: 'menu.hotkeys_desc',
    },
    {
        label: 'menu.settings',
        icon: 'settings',
        link: '/settings',
        shortcut: 'Ctrl+7',
        description: 'menu.settings_desc',
    },
    {
        label: 'menu.about',
        icon: 'info',
        link: '/about',
        shortcut: 'Ctrl+8',
        description: 'menu.about_desc',
    },
];
