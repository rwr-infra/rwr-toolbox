/** Models mirroring `src-tauri/src/saves.rs`. */

export interface ProfileStatsView {
    kills: number;
    deaths: number;
    timePlayedSecs: number;
    playerKills: number;
    teamkills: number;
    longestKillStreak: number;
    targetsDestroyed: number;
    vehiclesDestroyed: number;
    soldiersHealed: number;
    timesGotHealed: number;
    distanceMoved: number;
    shotsFired: number;
    throwablesThrown: number;
    rankProgression: number;
}

export interface KillComboView {
    combo: number;
    count: number;
}

export interface MonitorView {
    name: string;
    level: number | null;
    value: string | null;
}

export interface SummaryProfileView {
    gameVersion: string | null;
    stats: ProfileStatsView;
    killCombos: KillComboView[];
    monitors: MonitorView[];
    completedJournalCount: number;
}

export interface SaveHeaderView {
    version: string | null;
    localUsername: string | null;
    datetime: string | null;
    factionId: number | null;
    factionName: string | null;
    rank: number | null;
    occupiedBases: number | null;
    totalPlayingTimeSecs: number | null;
    maxSoldiers: number | null;
    localSoldierName: string | null;
    mapPath: string | null;
    mapName: string | null;
}

export interface EquippedItemView {
    slot: number;
    key: string;
    amount: number;
}

export interface SavePersonView {
    name: string | null;
    alive: boolean | null;
    faction: number | null;
    authority: number | null;
    maxAuthorityReached: number | null;
    jobPoints: number | null;
    soldierGroupName: string | null;
    items: EquippedItemView[];
    stashHardCapacity: number | null;
    backpackHardCapacity: number | null;
}

export interface SaveMetagameView {
    enemyAiAccuracy: number | null;
    fellowAiAccuracy: number | null;
    enemyCapacity: number | null;
    fellowCapacity: number | null;
    initialRp: number | null;
    initialXp: number | null;
    maxRp: number | null;
    rpFactor: number | null;
    xpFactor: number | null;
    playerDamageModifier: number | null;
    factionChoice: number | null;
    continueAsNewCampaign: boolean | null;
    presetId: string | null;
    stageCount: number;
}

export type SaveSlotType = 'campaign' | 'battle' | 'default' | 'custom';

export interface SaveSlotView {
    folderName: string;
    saveType: SaveSlotType;
    modifiedMs: number;
    totalSizeBytes: number;
    hasSplatMap: boolean;
    header: SaveHeaderView | null;
    person: SavePersonView | null;
    profileStats: ProfileStatsView | null;
    profileUsername: string | null;
    metagame: SaveMetagameView | null;
}

export interface LocalSavesView {
    rootPath: string;
    exists: boolean;
    summary: SummaryProfileView | null;
    saves: SaveSlotView[];
}
