import {
    ApplicationConfig,
    isDevMode,
    provideAppInitializer,
    inject,
} from '@angular/core';
import {
    provideRouter,
    withPreloading,
    PreloadAllModules,
} from '@angular/router';
import {
    provideHttpClient,
    withInterceptorsFromDi,
    withXhr,
} from '@angular/common/http';
import { provideLucideIcons } from '@lucide/angular';
import { provideAnimationsAsync } from '@angular/platform-browser/animations/async';

import { routes } from './app.routes';
import { APP_ICONS } from './shared/icons';
import { TranslocoHttpLoader } from './transloco-loader';
import { provideTransloco } from '@jsverse/transloco';
import { SettingsService } from './core/services/settings.service';

export const appConfig: ApplicationConfig = {
    providers: [
        provideAppInitializer(async () => {
            await inject(SettingsService).initialize();
        }),
        provideRouter(routes, withPreloading(PreloadAllModules)),
        provideHttpClient(withXhr(), withInterceptorsFromDi()),
        provideAnimationsAsync(),
        provideLucideIcons(...APP_ICONS),
        provideTransloco({
            config: {
                availableLangs: ['en', 'zh'],
                defaultLang: localStorage.getItem('locale') || 'en',
                reRenderOnLangChange: true,
                prodMode: !isDevMode(),
            },
            loader: TranslocoHttpLoader,
        }),
    ],
};
