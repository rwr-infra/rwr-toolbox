import { lucideLegacyIcon, type LucideIconData } from '@lucide/angular';

/**
 * Pure icon data table for `LucideDynamicIcon`.
 *
 * Importing `Lucide*` component classes from `@lucide/angular` embeds a
 * full Angular `@Component` template per icon (~4 kB × 85 ≈ 340 kB in
 * `main.js`). Registering plain `LucideIconData` via `lucideLegacyIcon`
 * keeps `LucideDynamicIcon` identical while cutting that overhead by ~90%.
 *
 * GitHub is a legacy brand icon preserved here for the About page.
 */
const GITHUB_ICON = lucideLegacyIcon('github', [
    [
        'path',
        {
            d: 'M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.08-1.25-.27-2.48-1-3.5.28-1.15.28-2.35 0-3.5 0 0-1 0-3 1.5-2.64-.5-5.36-.5-8 0C6 2 5 2 5 2c-.3 1.15-.3 2.35 0 3.5A5.403 5.403 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.39.49-.68 1.05-.85 1.65-.17.6-.22 1.23-.15 1.85v4',
        },
    ],
    ['path', { d: 'M9 18c-4.51 2-5-2-7-2' }],
]);

/** Icons resolvable by name through `LucideDynamicIcon`. */
export const APP_ICONS: LucideIconData[] = [
    lucideLegacyIcon('layout-dashboard', [
        ['rect', { width: '7', height: '9', x: '3', y: '3', rx: '1' }],
        ['rect', { width: '7', height: '5', x: '14', y: '3', rx: '1' }],
        ['rect', { width: '7', height: '9', x: '14', y: '12', rx: '1' }],
        ['rect', { width: '7', height: '5', x: '3', y: '16', rx: '1' }],
    ]),
    lucideLegacyIcon('server', [
        [
            'rect',
            { width: '20', height: '8', x: '2', y: '2', rx: '2', ry: '2' },
        ],
        [
            'rect',
            { width: '20', height: '8', x: '2', y: '14', rx: '2', ry: '2' },
        ],
        ['line', { x1: '6', x2: '6.01', y1: '6', y2: '6' }],
        ['line', { x1: '6', x2: '6.01', y1: '18', y2: '18' }],
    ]),
    lucideLegacyIcon('users', [
        ['path', { d: 'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2' }],
        ['path', { d: 'M16 3.128a4 4 0 0 1 0 7.744' }],
        ['path', { d: 'M22 21v-2a4 4 0 0 0-3-3.87' }],
        ['circle', { cx: '9', cy: '7', r: '4' }],
    ]),
    lucideLegacyIcon('database', [
        ['ellipse', { cx: '12', cy: '5', rx: '9', ry: '3' }],
        ['path', { d: 'M3 5v14a9 3 0 0 0 18 0V5' }],
        ['path', { d: 'M3 12a9 3 0 0 0 18 0' }],
    ]),
    lucideLegacyIcon('hard-drive', [
        ['path', { d: 'M10 16h.01' }],
        [
            'path',
            {
                d: 'M2.212 11.577a2 2 0 0 0-.212.896V18a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-5.527a2 2 0 0 0-.212-.896L18.55 5.11A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z',
            },
        ],
        ['path', { d: 'M21.946 12.013H2.054' }],
        ['path', { d: 'M6 16h.01' }],
    ]),
    lucideLegacyIcon('download', [
        ['path', { d: 'M12 15V3' }],
        ['path', { d: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4' }],
        ['path', { d: 'm7 10 5 5 5-5' }],
    ]),
    lucideLegacyIcon('folder-open', [
        [
            'path',
            {
                d: 'm6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2',
            },
        ],
    ]),
    lucideLegacyIcon('folder-plus', [
        ['path', { d: 'M12 10v6' }],
        ['path', { d: 'M9 13h6' }],
        [
            'path',
            {
                d: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z',
            },
        ],
    ]),
    lucideLegacyIcon('package', [
        [
            'path',
            {
                d: 'M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z',
            },
        ],
        ['path', { d: 'M12 22V12' }],
        ['polyline', { points: '3.29 7 12 12 20.71 7' }],
        ['path', { d: 'm7.5 4.27 9 5.15' }],
    ]),
    lucideLegacyIcon(
        'cloud-download',
        [
            ['path', { d: 'M12 21v-8' }],
            [
                'path',
                {
                    d: 'M5 16.748A7 7 0 1 1 15.71 9h1.79a4.5 4.5 0 0 1 1.5 8.742',
                },
            ],
            ['path', { d: 'm9 18 3 3 3-3' }],
        ],
        ['download-cloud'],
    ),
    lucideLegacyIcon('box', [
        [
            'path',
            {
                d: 'M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z',
            },
        ],
        ['path', { d: 'm3.3 7 8.7 5 8.7-5' }],
        ['path', { d: 'M12 22V12' }],
    ]),
    lucideLegacyIcon('keyboard', [
        ['path', { d: 'M10 8h.01' }],
        ['path', { d: 'M12 12h.01' }],
        ['path', { d: 'M14 8h.01' }],
        ['path', { d: 'M16 12h.01' }],
        ['path', { d: 'M18 8h.01' }],
        ['path', { d: 'M6 8h.01' }],
        ['path', { d: 'M7 16h10' }],
        ['path', { d: 'M8 12h.01' }],
        ['rect', { width: '20', height: '16', x: '2', y: '4', rx: '2' }],
    ]),
    lucideLegacyIcon('settings', [
        [
            'path',
            {
                d: 'M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915',
            },
        ],
        ['circle', { cx: '12', cy: '12', r: '3' }],
    ]),
    lucideLegacyIcon('info', [
        ['circle', { cx: '12', cy: '12', r: '10' }],
        ['path', { d: 'M12 16v-4' }],
        ['path', { d: 'M12 8h.01' }],
    ]),
    lucideLegacyIcon('search', [
        ['path', { d: 'm21 21-4.34-4.34' }],
        ['circle', { cx: '11', cy: '11', r: '8' }],
    ]),
    lucideLegacyIcon('refresh-cw', [
        ['path', { d: 'M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8' }],
        ['path', { d: 'M21 3v5h-5' }],
        ['path', { d: 'M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16' }],
        ['path', { d: 'M8 16H3v5' }],
    ]),
    lucideLegacyIcon('activity', [
        [
            'path',
            {
                d: 'M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2',
            },
        ],
    ]),
    lucideLegacyIcon('star', [
        [
            'path',
            {
                d: 'M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z',
            },
        ],
    ]),
    lucideLegacyIcon('external-link', [
        ['path', { d: 'M15 3h6v6' }],
        ['path', { d: 'M10 14 21 3' }],
        [
            'path',
            { d: 'M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6' },
        ],
    ]),
    lucideLegacyIcon(
        'triangle-exclamation-point',
        [
            [
                'path',
                {
                    d: 'm21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3',
                },
            ],
            ['path', { d: 'M12 9v4' }],
            ['path', { d: 'M12 17h.01' }],
        ],
        ['alert-triangle', 'triangle-alert'],
    ),
    lucideLegacyIcon('panel-right', [
        ['rect', { width: '18', height: '18', x: '3', y: '3', rx: '2' }],
        ['path', { d: 'M15 3v18' }],
    ]),
    lucideLegacyIcon('x', [
        ['path', { d: 'M18 6 6 18' }],
        ['path', { d: 'm6 6 12 12' }],
    ]),
    lucideLegacyIcon('circle-dot', [
        ['circle', { cx: '12', cy: '12', r: '1' }],
        ['circle', { cx: '12', cy: '12', r: '10' }],
    ]),
    lucideLegacyIcon('chevron-left', [['path', { d: 'm15 18-6-6 6-6' }]]),
    lucideLegacyIcon('chevron-right', [['path', { d: 'm9 18 6-6-6-6' }]]),
    lucideLegacyIcon('chevron-up', [['path', { d: 'm18 15-6-6-6 6' }]]),
    lucideLegacyIcon('chevron-down', [['path', { d: 'm6 9 6 6 6-6' }]]),
    lucideLegacyIcon('inbox', [
        ['polyline', { points: '22 12 16 12 14 15 10 15 8 12 2 12' }],
        [
            'path',
            {
                d: 'M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11',
            },
        ],
    ]),
    lucideLegacyIcon(
        'circle-check-big',
        [
            ['path', { d: 'M21.801 10A10 10 0 1 1 17 3.335' }],
            ['path', { d: 'm9 11 3 3L22 4' }],
        ],
        ['check-circle'],
    ),
    lucideLegacyIcon(
        'circle-x',
        [
            ['circle', { cx: '12', cy: '12', r: '10' }],
            ['path', { d: 'm15 9-6 6' }],
            ['path', { d: 'm9 9 6 6' }],
        ],
        ['x-circle'],
    ),
    lucideLegacyIcon('settings-2', [
        ['path', { d: 'M14 17H5' }],
        ['path', { d: 'M19 7h-9' }],
        ['circle', { cx: '17', cy: '17', r: '3' }],
        ['circle', { cx: '7', cy: '7', r: '3' }],
    ]),
    lucideLegacyIcon('upload', [
        ['path', { d: 'M12 3v12' }],
        ['path', { d: 'm17 8-5-5-5 5' }],
        ['path', { d: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4' }],
    ]),
    lucideLegacyIcon('file-text', [
        [
            'path',
            {
                d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z',
            },
        ],
        ['path', { d: 'M14 2v5a1 1 0 0 0 1 1h5' }],
        ['path', { d: 'M10 9H8' }],
        ['path', { d: 'M16 13H8' }],
        ['path', { d: 'M16 17H8' }],
    ]),
    lucideLegacyIcon('folder', [
        [
            'path',
            {
                d: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z',
            },
        ],
    ]),
    lucideLegacyIcon('file', [
        [
            'path',
            {
                d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z',
            },
        ],
        ['path', { d: 'M14 2v5a1 1 0 0 0 1 1h5' }],
    ]),
    lucideLegacyIcon('file-code', [
        [
            'path',
            {
                d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z',
            },
        ],
        ['path', { d: 'M14 2v5a1 1 0 0 0 1 1h5' }],
        ['path', { d: 'M10 12.5 8 15l2 2.5' }],
        ['path', { d: 'm14 12.5 2 2.5-2 2.5' }],
    ]),
    lucideLegacyIcon(
        'circle-exclamation-point',
        [
            ['circle', { cx: '12', cy: '12', r: '10' }],
            ['line', { x1: '12', x2: '12', y1: '8', y2: '12' }],
            ['line', { x1: '12', x2: '12.01', y1: '16', y2: '16' }],
        ],
        ['alert-circle', 'circle-alert'],
    ),
    lucideLegacyIcon('book-open', [
        ['path', { d: 'M12 5v16' }],
        [
            'path',
            {
                d: 'M20.001 19A2 2 0 0 0 22 17V5a2 2 0 0 0-1.999-2L16 3.002A5 5 0 0 0 12 5a5 5 0 0 0-4-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 1.999 2H8a5 5 0 0 1 4 2 5 5 0 0 1 4-2z',
            },
        ],
    ]),
    lucideLegacyIcon('scroll-text', [
        ['path', { d: 'M15 12h-5' }],
        ['path', { d: 'M15 8h-5' }],
        ['path', { d: 'M19 17V5a2 2 0 0 0-2-2H4' }],
        [
            'path',
            {
                d: 'M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3',
            },
        ],
    ]),
    lucideLegacyIcon('arrow-left', [
        ['path', { d: 'm12 19-7-7 7-7' }],
        ['path', { d: 'M19 12H5' }],
    ]),
    lucideLegacyIcon('arrow-right', [
        ['path', { d: 'M5 12h14' }],
        ['path', { d: 'm12 5 7 7-7 7' }],
    ]),
    lucideLegacyIcon('shield-check', [
        [
            'path',
            {
                d: 'M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z',
            },
        ],
        ['path', { d: 'm9 12 2 2 4-4' }],
    ]),
    lucideLegacyIcon('refresh-ccw', [
        ['path', { d: 'M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8' }],
        ['path', { d: 'M3 3v5h5' }],
        ['path', { d: 'M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16' }],
        ['path', { d: 'M16 16h5v5' }],
    ]),
    lucideLegacyIcon('rotate-ccw', [
        ['path', { d: 'M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8' }],
        ['path', { d: 'M3 3v5h5' }],
    ]),
    lucideLegacyIcon(
        'layers',
        [
            [
                'path',
                {
                    d: 'M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z',
                },
            ],
            [
                'path',
                {
                    d: 'M2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12',
                },
            ],
            [
                'path',
                {
                    d: 'M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17',
                },
            ],
        ],
        ['layers-3'],
    ),
    lucideLegacyIcon(
        'square-pen',
        [
            [
                'path',
                {
                    d: 'M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7',
                },
            ],
            [
                'path',
                {
                    d: 'M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z',
                },
            ],
        ],
        ['pen-box', 'edit', 'pen-square'],
    ),
    lucideLegacyIcon('plus', [
        ['path', { d: 'M5 12h14' }],
        ['path', { d: 'M12 5v14' }],
    ]),
    lucideLegacyIcon('check', [['path', { d: 'M20 6 9 17l-5-5' }]]),
    lucideLegacyIcon('play', [
        [
            'path',
            {
                d: 'M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z',
            },
        ],
    ]),
    lucideLegacyIcon(
        'trash',
        [
            ['path', { d: 'M10 11v6' }],
            ['path', { d: 'M14 11v6' }],
            ['path', { d: 'M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6' }],
            ['path', { d: 'M3 6h18' }],
            ['path', { d: 'M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2' }],
        ],
        ['trash-2'],
    ),
    lucideLegacyIcon('clipboard', [
        ['rect', { width: '8', height: '4', x: '8', y: '2', rx: '1', ry: '1' }],
        [
            'path',
            {
                d: 'M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2',
            },
        ],
    ]),
    lucideLegacyIcon('share-2', [
        ['circle', { cx: '18', cy: '5', r: '3' }],
        ['circle', { cx: '6', cy: '12', r: '3' }],
        ['circle', { cx: '18', cy: '19', r: '3' }],
        ['line', { x1: '8.59', x2: '15.42', y1: '13.51', y2: '17.49' }],
        ['line', { x1: '15.41', x2: '8.59', y1: '6.51', y2: '10.49' }],
    ]),
    lucideLegacyIcon(
        'pen',
        [
            [
                'path',
                {
                    d: 'M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z',
                },
            ],
        ],
        ['edit-2'],
    ),
    lucideLegacyIcon('arrow-up', [
        ['path', { d: 'm5 12 7-7 7 7' }],
        ['path', { d: 'M12 19V5' }],
    ]),
    lucideLegacyIcon('arrow-down', [
        ['path', { d: 'M12 5v14' }],
        ['path', { d: 'm19 12-7 7-7-7' }],
    ]),
    lucideLegacyIcon('image-off', [
        ['line', { x1: '2', x2: '22', y1: '2', y2: '22' }],
        ['path', { d: 'M10.41 10.41a2 2 0 1 1-2.83-2.83' }],
        ['line', { x1: '13.5', x2: '6', y1: '13.5', y2: '21' }],
        ['line', { x1: '18', x2: '21', y1: '12', y2: '15' }],
        [
            'path',
            {
                d: 'M3.59 3.59A2 2 0 0 0 3 5v14a2 2 0 0 0 2 2h14c.55 0 1.052-.22 1.41-.59',
            },
        ],
        ['path', { d: 'M21 15V5a2 2 0 0 0-2-2H9' }],
    ]),
    lucideLegacyIcon('zap', [
        [
            'path',
            {
                d: 'M15.914 4a1.5 1.5 0 0 0-2.474-1.561l-9 9A1.5 1.5 0 0 0 5.5 14h4.002a.5.5 0 0 1 .471.666L8.086 20a1.5 1.5 0 0 0 2.475 1.56l9-9A1.5 1.5 0 0 0 18.5 10h-3.997a.5.5 0 0 1-.472-.667z',
            },
        ],
    ]),
    lucideLegacyIcon('crosshair', [
        ['circle', { cx: '12', cy: '12', r: '10' }],
        ['line', { x1: '22', x2: '18', y1: '12', y2: '12' }],
        ['line', { x1: '6', x2: '2', y1: '12', y2: '12' }],
        ['line', { x1: '12', x2: '12', y1: '6', y2: '2' }],
        ['line', { x1: '12', x2: '12', y1: '22', y2: '18' }],
    ]),
    lucideLegacyIcon('shield', [
        [
            'path',
            {
                d: 'M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z',
            },
        ],
    ]),
    lucideLegacyIcon('heart', [
        [
            'path',
            {
                d: 'M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5',
            },
        ],
    ]),
    lucideLegacyIcon('coffee', [
        ['path', { d: 'M10 2v2' }],
        ['path', { d: 'M14 2v2' }],
        [
            'path',
            {
                d: 'M16 8a1 1 0 0 1 1 1v8a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1h14a4 4 0 1 1 0 8h-1',
            },
        ],
        ['path', { d: 'M6 2v2' }],
    ]),
    lucideLegacyIcon(
        'sparkles',
        [
            [
                'path',
                {
                    d: 'M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z',
                },
            ],
            ['path', { d: 'M20 2v4' }],
            ['path', { d: 'M22 4h-4' }],
            ['circle', { cx: '4', cy: '20', r: '2' }],
        ],
        ['stars'],
    ),
    lucideLegacyIcon('wrench', [
        [
            'path',
            {
                d: 'M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z',
            },
        ],
    ]),
    lucideLegacyIcon('radio', [
        ['path', { d: 'M16.247 7.761a6 6 0 0 1 0 8.478' }],
        ['path', { d: 'M19.075 4.933a10 10 0 0 1 0 14.134' }],
        ['path', { d: 'M4.925 19.067a10 10 0 0 1 0-14.134' }],
        ['path', { d: 'M7.753 16.239a6 6 0 0 1 0-8.478' }],
        ['circle', { cx: '12', cy: '12', r: '2' }],
    ]),
    lucideLegacyIcon('toggle-left', [
        ['circle', { cx: '9', cy: '12', r: '3' }],
        ['rect', { width: '20', height: '14', x: '2', y: '5', rx: '7' }],
    ]),
    lucideLegacyIcon('toggle-right', [
        ['circle', { cx: '15', cy: '12', r: '3' }],
        ['rect', { width: '20', height: '14', x: '2', y: '5', rx: '7' }],
    ]),
    lucideLegacyIcon('copy', [
        [
            'rect',
            { width: '14', height: '14', x: '8', y: '8', rx: '2', ry: '2' },
        ],
        [
            'path',
            { d: 'M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2' },
        ],
    ]),
    lucideLegacyIcon('layout-list', [
        ['rect', { width: '7', height: '7', x: '3', y: '3', rx: '1' }],
        ['rect', { width: '7', height: '7', x: '3', y: '14', rx: '1' }],
        ['path', { d: 'M14 4h7' }],
        ['path', { d: 'M14 9h7' }],
        ['path', { d: 'M14 15h7' }],
        ['path', { d: 'M14 20h7' }],
    ]),
    lucideLegacyIcon('layout-grid', [
        ['rect', { width: '7', height: '7', x: '3', y: '3', rx: '1' }],
        ['rect', { width: '7', height: '7', x: '14', y: '3', rx: '1' }],
        ['rect', { width: '7', height: '7', x: '14', y: '14', rx: '1' }],
        ['rect', { width: '7', height: '7', x: '3', y: '14', rx: '1' }],
    ]),
    lucideLegacyIcon('archive', [
        ['rect', { width: '20', height: '5', x: '2', y: '3', rx: '1' }],
        ['path', { d: 'M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8' }],
        ['path', { d: 'M10 12h4' }],
    ]),
    lucideLegacyIcon(
        'loader-circle',
        [['path', { d: 'M21 12a9 9 0 1 1-6.219-8.56' }]],
        ['loader-2'],
    ),
    lucideLegacyIcon('puzzle', [
        [
            'path',
            {
                d: 'M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z',
            },
        ],
    ]),
    lucideLegacyIcon('cpu', [
        ['path', { d: 'M12 20v2' }],
        ['path', { d: 'M12 2v2' }],
        ['path', { d: 'M17 20v2' }],
        ['path', { d: 'M17 2v2' }],
        ['path', { d: 'M2 12h2' }],
        ['path', { d: 'M2 17h2' }],
        ['path', { d: 'M2 7h2' }],
        ['path', { d: 'M20 12h2' }],
        ['path', { d: 'M20 17h2' }],
        ['path', { d: 'M20 7h2' }],
        ['path', { d: 'M7 20v2' }],
        ['path', { d: 'M7 2v2' }],
        ['rect', { x: '4', y: '4', width: '16', height: '16', rx: '2' }],
        ['rect', { x: '8', y: '8', width: '8', height: '8', rx: '1' }],
    ]),
    lucideLegacyIcon('sun', [
        ['circle', { cx: '12', cy: '12', r: '4' }],
        ['path', { d: 'M12 2v2' }],
        ['path', { d: 'M12 20v2' }],
        ['path', { d: 'm4.93 4.93 1.41 1.41' }],
        ['path', { d: 'm17.66 17.66 1.41 1.41' }],
        ['path', { d: 'M2 12h2' }],
        ['path', { d: 'M20 12h2' }],
        ['path', { d: 'm6.34 17.66-1.41 1.41' }],
        ['path', { d: 'm19.07 4.93-1.41 1.41' }],
    ]),
    lucideLegacyIcon('moon', [
        [
            'path',
            {
                d: 'M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6 6 0 0 0 8.268 8.268c.344-.215.825-.004.803.401',
            },
        ],
    ]),
    lucideLegacyIcon('monitor', [
        ['rect', { width: '20', height: '14', x: '2', y: '3', rx: '2' }],
        ['line', { x1: '8', x2: '16', y1: '21', y2: '21' }],
        ['line', { x1: '12', x2: '12', y1: '17', y2: '21' }],
    ]),
    lucideLegacyIcon('lock', [
        [
            'rect',
            { width: '18', height: '11', x: '3', y: '11', rx: '2', ry: '2' },
        ],
        ['path', { d: 'M7 11V7a5 5 0 0 1 10 0v4' }],
    ]),
    lucideLegacyIcon(
        'panel-left',
        [
            ['rect', { width: '18', height: '18', x: '3', y: '3', rx: '2' }],
            ['path', { d: 'M9 3v18' }],
        ],
        ['sidebar'],
    ),
    lucideLegacyIcon('eye', [
        [
            'path',
            {
                d: 'M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0',
            },
        ],
        ['circle', { cx: '12', cy: '12', r: '3' }],
    ]),
    lucideLegacyIcon('eye-off', [
        [
            'path',
            {
                d: 'M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.8 10.8 0 0 1-1.444 2.49',
            },
        ],
        ['path', { d: 'M14.084 14.158a3 3 0 0 1-4.242-4.242' }],
        [
            'path',
            {
                d: 'M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143',
            },
        ],
        ['path', { d: 'm2 2 20 20' }],
    ]),
    lucideLegacyIcon('map', [
        [
            'path',
            {
                d: 'M14.106 5.553a2 2 0 0 0 1.788 0l3.659-1.83A1 1 0 0 1 21 4.619v12.764a1 1 0 0 1-.553.894l-4.553 2.277a2 2 0 0 1-1.788 0l-4.212-2.106a2 2 0 0 0-1.788 0l-3.659 1.83A1 1 0 0 1 3 19.381V6.618a1 1 0 0 1 .553-.894l4.553-2.277a2 2 0 0 1 1.788 0z',
            },
        ],
        ['path', { d: 'M15 5.764v15' }],
        ['path', { d: 'M9 3.236v15' }],
    ]),
    lucideLegacyIcon('maximize-2', [
        ['path', { d: 'M15 3h6v6' }],
        ['path', { d: 'm21 3-7 7' }],
        ['path', { d: 'm3 21 7-7' }],
        ['path', { d: 'M9 21H3v-6' }],
    ]),
    lucideLegacyIcon('zoom-in', [
        ['circle', { cx: '11', cy: '11', r: '8' }],
        ['line', { x1: '21', x2: '16.65', y1: '21', y2: '16.65' }],
        ['line', { x1: '11', x2: '11', y1: '8', y2: '14' }],
        ['line', { x1: '8', x2: '14', y1: '11', y2: '11' }],
    ]),
    lucideLegacyIcon('zoom-out', [
        ['circle', { cx: '11', cy: '11', r: '8' }],
        ['line', { x1: '21', x2: '16.65', y1: '21', y2: '16.65' }],
        ['line', { x1: '8', x2: '14', y1: '11', y2: '11' }],
    ]),
    lucideLegacyIcon('terminal', [
        ['path', { d: 'M12 19h8' }],
        ['path', { d: 'm4 17 6-6-6-6' }],
    ]),
    GITHUB_ICON,
];
