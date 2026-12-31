import {
    Component,
    OnInit,
    OnDestroy,
    computed,
    inject,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective } from '@jsverse/transloco';
import { openUrl } from '@tauri-apps/plugin-opener';
import { invoke } from '@tauri-apps/api/core';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { marked } from 'marked';
import { DomSanitizer, SafeHtml } from '@angular/platform-browser';
import {
    EmptyStateComponent,
    LabelValueComponent,
    PageHeaderComponent,
    SectionTitleComponent,
} from '../../shared/components';
import { VersionCheckService } from '../../core/services/version-check.service';

const REPO_URL = 'https://github.com/rwr-infra/rwr-toolbox';

interface ChangelogEntry {
    version: string;
    date: string;
    bodyHtml: SafeHtml;
}

type CopyState = 'idle' | 'copied' | 'failed';

@Component({
    selector: 'app-about',
    imports: [
        LucideDynamicIcon,
        TranslocoDirective,
        PageHeaderComponent,
        SectionTitleComponent,
        LabelValueComponent,
        EmptyStateComponent,
    ],
    templateUrl: './about.component.html',
    changeDetection: ChangeDetectionStrategy.Eager,
    styleUrl: './about.component.css',
})
export class AboutComponent implements OnInit, OnDestroy {
    private sanitizer = inject(DomSanitizer);
    private versionCheckService = inject(VersionCheckService);

    readonly updateStatus = this.versionCheckService.updateStatus;
    readonly isChecking = this.versionCheckService.isChecking;

    readonly appVersion = signal('');
    readonly changelogEntries = signal<ChangelogEntry[]>([]);
    readonly changelogLoadFailed = signal(false);
    readonly changelogError = signal<string | null>(null);
    readonly changelogEmpty = computed(
        () =>
            !this.changelogLoadFailed() && this.changelogEntries().length === 0,
    );
    readonly updateEverChecked = computed(
        () => this.versionCheckService.settings().lastChecked !== '0',
    );
    readonly copyState = signal<CopyState>('idle');

    private copyFeedbackTimer: ReturnType<typeof setTimeout> | undefined;

    async ngOnInit(): Promise<void> {
        this.changelogLoadFailed.set(false);
        this.changelogError.set(null);

        await this.loadAppVersion();
        await this.loadChangelog();
    }

    ngOnDestroy(): void {
        clearTimeout(this.copyFeedbackTimer);
        this.copyFeedbackTimer = undefined;
    }

    /** Real external navigation through the Tauri opener plugin. */
    async onOpenRepository(): Promise<void> {
        try {
            await openUrl(REPO_URL);
        } catch (error) {
            console.error('Failed to open repository page:', error);
        }
    }

    async onCopyRepositoryUrl(): Promise<void> {
        clearTimeout(this.copyFeedbackTimer);
        try {
            await writeText(REPO_URL);
            this.copyState.set('copied');
        } catch (error) {
            console.error('Failed to copy repository URL:', error);
            this.copyState.set('failed');
        }
        // Keep the copied/failed feedback readable before re-arming the button
        // (same timed-dismiss pattern as the hotkeys import success modal).
        this.copyFeedbackTimer = setTimeout(() => {
            this.copyState.set('idle');
            this.copyFeedbackTimer = undefined;
        }, 2500);
    }

    /** Runs the real version check through the shared service. */
    async onCheckForUpdates(): Promise<void> {
        await this.versionCheckService.checkForUpdates();
    }

    async onDownloadRelease(): Promise<void> {
        const url = this.updateStatus().releaseUrl;
        if (url) {
            try {
                await invoke('open_releases_url', { url });
            } catch (error) {
                console.error('Failed to open releases page:', error);
            }
        }
    }

    private async loadAppVersion(): Promise<void> {
        this.appVersion.set(await this.versionCheckService.getCurrentVersion());
    }

    private async loadChangelog(): Promise<void> {
        try {
            const content = await invoke<string>('get_changelog');
            this.changelogEntries.set(await this.parseChangelog(content));
        } catch (error) {
            console.error('Failed to load changelog:', error);
            this.changelogError.set(String(error));
            this.changelogLoadFailed.set(true);
            this.changelogEntries.set([]);
        }
    }

    /**
     * Split the changelog markdown by version headings (`## [version] - date`)
     * and render each version body as standalone, sanitized HTML.
     */
    private async parseChangelog(markdown: string): Promise<ChangelogEntry[]> {
        const versionRegex = /^##\s*\[([^\]]+)\]\s*-\s*(.+?)\s*$/;
        const sections: { version: string; date: string; body: string[] }[] =
            [];
        let current: (typeof sections)[number] | null = null;

        for (const line of markdown.split(/\r?\n/)) {
            const match = line.match(versionRegex);
            if (match) {
                const version = match[1];
                const date = match[2];
                if (version !== undefined && date !== undefined) {
                    current = { version, date, body: [] };
                    sections.push(current);
                }
            } else if (current) {
                current.body.push(line);
            }
        }

        return Promise.all(
            sections.map(async (section) => ({
                version: section.version,
                date: section.date,
                bodyHtml: this.sanitizer.bypassSecurityTrustHtml(
                    await marked.parse(section.body.join('\n').trim()),
                ),
            })),
        );
    }
}
