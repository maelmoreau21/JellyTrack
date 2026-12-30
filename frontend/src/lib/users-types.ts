export interface UserSummary {
 id: string; serverId: string; jellyfinUserId: string; username: string;
 totalHours: number; sessionsCount: number; transcodeCount: number;
 directPlayCount: number; transcodeRatio: number; favoriteClient: string; lastActive: string | null;
}
export interface PruneResult { totalPruned?: number; prunedUsers?: string[]; skippedServers?: string[] }
export interface UsersContext {
 API: {
  getJSON(url: string): Promise<{ items?: Partial<UserSummary>[]; users?: Partial<UserSummary>[]; total?: number }>;
  postJSON(url: string, body: Record<string, unknown>): Promise<PruneResult & { result?: PruneResult }>;
  delete(url: string): Promise<unknown>;
 };
 State: { user: { isAdmin?: boolean } | null; locale: string; pageController: AbortController };
 I18n: { t(key: string, params?: Record<string, string | number>): string; tn(key: string, count: number | undefined, params?: Record<string, string | number>): string };
 Utils: { formatHours(hours: number): string };
 Router: { navigate(url: string): unknown };
}
