import { provideHttpClient } from '@angular/common/http';
import { provideHttpClientTesting } from '@angular/common/http/testing';
import { Injectable } from '@angular/core';
import { provideRouter } from '@angular/router';
import {
    provideTransloco,
    type TranslocoLoader,
    type Translation,
} from '@jsverse/transloco';
import { provideLucideIcons } from '@lucide/angular';
import { of } from 'rxjs';
import { APP_ICONS } from '../app/shared/icons';
import en from '../assets/i18n/en.json';
import zh from '../assets/i18n/zh.json';

@Injectable()
class InlineTranslocoLoader implements TranslocoLoader {
    getTranslation(lang: string) {
        return of((lang.startsWith('zh') ? zh : en) as unknown as Translation);
    }
}

/** Shared DI providers matching app-level runtime dependencies for Vitest specs. */
export function provideAppTesting(defaultLang: 'en' | 'zh' = 'en') {
    return [
        provideRouter([]),
        provideHttpClient(),
        provideHttpClientTesting(),
        provideLucideIcons(...APP_ICONS),
        provideTransloco({
            config: {
                availableLangs: ['en', 'zh'],
                defaultLang,
                reRenderOnLangChange: true,
            },
            loader: InlineTranslocoLoader,
        }),
    ];
}
