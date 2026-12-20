import { ask } from '@tauri-apps/plugin-dialog';
import { TranslocoService } from '@jsverse/transloco';

/**
 * Native warning dialog for a load order that puts a plugin before its
 * dependency (spec §5.2). The caller holds the busy flag around the dialog.
 */
export function promptOrderConflict(
    translocoService: TranslocoService,
    pairs: { dependent: string; dependency: string }[],
): Promise<boolean> {
    return ask(
        translocoService.translate('rext.order.conflictConfirm', {
            pairs: pairs
                .map((pair) =>
                    translocoService.translate('rext.order.pair', pair),
                )
                .join(', '),
        }),
        {
            title: translocoService.translate('rext.order.conflictTitle'),
            kind: 'warning',
            okLabel: translocoService.translate('rext.order.conflictOk'),
            cancelLabel: translocoService.translate('common.cancel'),
        },
    );
}

/**
 * Native warning dialog for disabling a plugin that enabled dependents rely on.
 * The caller holds the busy flag around the dialog.
 */
export function promptCascadeDisable(
    translocoService: TranslocoService,
    name: string,
    dependents: string[],
): Promise<boolean> {
    return ask(
        translocoService.translate('rext.plugins.cascadeConfirm', {
            name,
            dependents: dependents.join(', '),
        }),
        {
            title: translocoService.translate('rext.plugins.cascadeTitle'),
            kind: 'warning',
            okLabel: translocoService.translate('rext.plugins.cascadeOk'),
            cancelLabel: translocoService.translate('common.cancel'),
        },
    );
}
