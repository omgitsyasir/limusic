// Pure helpers for the Navidrome override (navidrome.svelte.ts holds the state and the commands).
// Pure so `navidrome.check.ts` can run them under plain Node.

/** A song on the user's Navidrome server, as `navidrome.rs` sends it. Never carries a URL. */
export interface NavidromeSong {
	id: string;
	title: string;
	artist?: string | null;
	album?: string | null;
	/** Seconds. */
	duration?: number | null;
	suffix?: string | null;
	/** kbps. */
	bitRate?: number | null;
	contentType?: string | null;
}

/** A picker row: the song, and whether the configured match rules accept it. */
export interface NavidromeCandidate extends NavidromeSong {
	matched: boolean;
}

export interface NavidromeLink {
	videoId: string;
	song: NavidromeSong;
	createdAt: number;
}

/** The YouTube side of a match. */
export interface NavidromeTrack {
	title: string;
	artist: string;
	/** Seconds, when known. */
	duration?: number | null;
}

/** `now_playing_json`'s `source` key. */
export interface PlaybackSource {
	provider: 'navidrome' | 'youtube' | 'local';
	suffix?: string | null;
	bitRate?: number | null;
	lossless?: boolean;
}

export type MatchMode = 'strict' | 'lenient' | 'title_only';
export type MultiMatch = 'auto_best' | 'prompt_user';

export const MATCH_MODES: MatchMode[] = ['strict', 'lenient', 'title_only'];
export const MULTI_MATCH: MultiMatch[] = ['auto_best', 'prompt_user'];

/** The settings' defaults, the same as `Config::load` in navidrome.rs. */
export const DEFAULTS = {
	navidrome_enabled: 'false',
	navidrome_match_mode: 'lenient',
	navidrome_duration_tolerance_sec: '4',
	navidrome_multi_match_behavior: 'auto_best',
	navidrome_scrobble: 'true',
	navidrome_show_badge: 'true'
} as const;

export function setting(settings: Record<string, string>, key: keyof typeof DEFAULTS): string {
	const v = settings[key];
	return v === undefined || v === '' ? DEFAULTS[key] : v;
}

/** `"3:45"` / `"1:02:03"` to seconds; `null` when it isn't a duration. */
export function parseDuration(s: string | null | undefined): number | null {
	if (!s) return null;
	const parts = s.trim().split(':');
	if (parts.length < 2 || parts.length > 3 || parts.some((p) => !/^\d+$/.test(p))) return null;
	return parts.reduce((acc, p) => acc * 60 + Number(p), 0);
}

/** Seconds to `m:ss` / `h:mm:ss`; empty for unknown. */
export function formatDuration(secs: number | null | undefined): string {
	if (secs == null || !Number.isFinite(secs) || secs <= 0) return '';
	const s = Math.round(secs);
	const h = Math.floor(s / 3600);
	const m = Math.floor((s % 3600) / 60);
	const ss = String(s % 60).padStart(2, '0');
	return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}

/** What the badge says after "Navidrome": the codec when known, else the bitrate. `kbps` formats
 *  a bitrate in the active language. */
export function qualityLabel(
	src: Pick<PlaybackSource, 'suffix' | 'bitRate'>,
	kbps: (n: number) => string
): string {
	if (src.suffix) return src.suffix.toUpperCase();
	if (src.bitRate && src.bitRate > 0) return kbps(src.bitRate);
	return '';
}

/** A picker row's codec line: `FLAC · 1411 kbps`. */
export function songQuality(s: NavidromeSong, kbps: (n: number) => string): string {
	return [s.suffix?.toUpperCase(), s.bitRate && s.bitRate > 0 ? kbps(s.bitRate) : null]
		.filter(Boolean)
		.join(' · ');
}

/** The source off a now-playing payload, or null for a YouTube/local/remote one. */
export function navidromeSource(now: unknown): PlaybackSource | null {
	const src = (now as { source?: PlaybackSource | null } | null)?.source;
	return src && src.provider === 'navidrome' ? src : null;
}

/** Clamp the tolerance field to what the backend accepts. */
export function clampTolerance(v: unknown): number {
	const n = Math.round(Number(v));
	return Number.isFinite(n) ? Math.min(60, Math.max(0, n)) : 4;
}
