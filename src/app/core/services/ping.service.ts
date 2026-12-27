import { Injectable, inject, signal } from '@angular/core';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { Observable, defer, from, of, firstValueFrom } from 'rxjs';
import { map, catchError, finalize } from 'rxjs/operators';
import { SettingsService } from './settings.service';

/**
 * Ping result
 */
export interface PingResult {
    /** Server address (address:port) */
    address: string;
    /** Ping time in milliseconds, or null if failed */
    ping: number | null;
    /** Error message if failed */
    error?: string;
}

/**
 * Server to ping
 */
export interface ServerToPing {
    /** Server address */
    address: string;
    /** Server port */
    port: number;
}

/**
 * Ping service using Tauri native commands
 * For web mode, returns mock data
 */
@Injectable({
    providedIn: 'root',
})
export class PingService {
    private settingsService = inject(SettingsService);

    private activePings = 0;
    private pingingState = signal<boolean>(false);
    /** Pinging state signal (readonly) */
    readonly pingingSig = this.pingingState.asReadonly();

    private beginPing(): void {
        this.activePings += 1;
        this.pingingState.set(true);
    }

    private endPing(): void {
        this.activePings = Math.max(0, this.activePings - 1);
        this.pingingState.set(this.activePings > 0);
    }

    private static readonly MAX_CONCURRENT_PINGS = 6;

    /**
     * Check if running in Tauri environment
     */
    private isTauriRuntime(): boolean {
        return typeof window !== 'undefined' && isTauri();
    }

    /**
     * Ping a single server
     * @param address Server address
     * @param port Server port
     * @returns Observable of ping result
     */
    pingServer(address: string, port: number): Observable<PingResult> {
        return defer(() => {
            this.beginPing();
            const source$ = this.isTauriRuntime()
                ? this.pingServerTauri(address, port)
                : this.pingServerMock(address, port);
            return source$.pipe(finalize(() => this.endPing()));
        });
    }

    /**
     * Ping using Tauri command
     */
    private pingServerTauri(
        address: string,
        port: number,
    ): Observable<PingResult> {
        return from(
            invoke<number | null>('ping_server', {
                address,
                port,
                timeoutMs: this.settingsService.settings().pingTimeout,
            }),
        ).pipe(
            map((ping) => ({
                address: `${address}:${port}`,
                ping:
                    typeof ping === 'number' && Number.isFinite(ping)
                        ? ping
                        : null,
            })),
            catchError((error) => {
                return of({
                    address: `${address}:${port}`,
                    ping: null,
                    error: String(error),
                });
            }),
        );
    }

    /**
     * Mock ping for web mode
     */
    private pingServerMock(
        address: string,
        port: number,
    ): Observable<PingResult> {
        return of({
            address: `${address}:${port}`,
            ping: Math.floor(Math.random() * 200) + 20,
        });
    }

    /**
     * Batch ping multiple servers
     * @param servers Array of servers to ping
     * @returns Observable of ping results array
     */
    pingServers(servers: ServerToPing[]): Observable<PingResult[]> {
        if (servers.length === 0) {
            return of([]);
        }
        return defer(() => {
            this.beginPing();
            const source$ = this.isTauriRuntime()
                ? this.pingServersTauri(servers)
                : this.pingServersMock(servers);
            return source$.pipe(finalize(() => this.endPing()));
        });
    }

    /**
     * Batch ping using Tauri with bounded concurrency to avoid spawning
     * dozens of ping processes at once.
     */
    private pingServersTauri(
        servers: ServerToPing[],
    ): Observable<PingResult[]> {
        return new Observable<PingResult[]>((subscriber) => {
            let cancelled = false;

            const run = async (): Promise<void> => {
                const results: PingResult[] = [];
                let nextIndex = 0;
                const workerCount = Math.min(
                    PingService.MAX_CONCURRENT_PINGS,
                    servers.length,
                );
                const workers = Array.from(
                    { length: workerCount },
                    async () => {
                        while (!cancelled && nextIndex < servers.length) {
                            const currentIndex = nextIndex;
                            nextIndex += 1;
                            const server = servers[currentIndex];
                            if (!server) {
                                continue;
                            }
                            const result = await firstValueFrom(
                                this.pingServerTauri(
                                    server.address,
                                    server.port,
                                ),
                            );
                            if (!cancelled) {
                                results[currentIndex] = result;
                            }
                        }
                    },
                );
                await Promise.all(workers);
                if (!cancelled) {
                    subscriber.next(results.filter(Boolean));
                    subscriber.complete();
                }
            };

            void run();

            return () => {
                cancelled = true;
            };
        });
    }

    /**
     * Batch mock ping for web mode
     */
    private pingServersMock(servers: ServerToPing[]): Observable<PingResult[]> {
        const results = servers.map((server) => ({
            address: `${server.address}:${server.port}`,
            ping: Math.floor(Math.random() * 200) + 20,
        }));

        return of(results);
    }
}
