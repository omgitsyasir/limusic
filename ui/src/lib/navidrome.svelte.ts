// Navidrome override: the UI's state and its Tauri commands (`src-tauri/src/navidrome.rs`).
//
// Like everything else in the UI, this never talks to the server itself: searches, links and the
// connection test are Rust commands, and the stream URLs (which carry the auth token) never leave
// Rust. The password goes in once and only "is one stored" comes back.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import * as api from '$lib/api';
import { playback } from '$lib/player.svelte';
import {
	parseDuration,
	setting,
	type NavidromeCandidate,
	type NavidromeLink,
	type NavidromeSong,
	type NavidromeTrack
} from '$lib/navidrome';

// --- commands ------------------------------------------------------------------------------------

export const status = () =>
	invoke<{ hasPassword: boolean; configured: boolean }>('navidrome_status');
/** `password`: `undefined` keeps the stored one, `''` clears it. */
export const saveCredentials = (url: string, username: string, password?: string) =>
	invoke<void>('navidrome_save_credentials', { url, username, password: password ?? null });
export const testConnection = (url: string, username: string, password?: string) =>
	invoke<{ type?: string; serverVersion?: string; version?: string }>('navidrome_test_connection', {
		url,
		username,
		password: password || null
	});
export const searchCandidates = (track: NavidromeTrack, query?: string) =>
	invoke<NavidromeCandidate[]>('navidrome_search_candidates', { track, query: query || null });
export const setLink = (videoId: string, song: NavidromeSong) =>
	invoke<void>('navidrome_set_link', { videoId, song });
export const clearLink = (videoId: string) => invoke<void>('navidrome_clear_link', { videoId });
export const getLink = (videoId: string) =>
	invoke<NavidromeLink | null>('navidrome_get_link', { videoId });
export const listLinks = () => invoke<NavidromeLink[]>('navidrome_list_links');

// --- state ---------------------------------------------------------------------------------------

export interface PickerRequest {
	videoId: string;
	track: NavidromeTrack;
	/** Sent with the backend's "several matches" prompt; the picker searches when absent. */
	candidates?: NavidromeCandidate[];
	/** Opened by the backend rather than from a menu. */
	prompted?: boolean;
}

export const navi = $state({
	/** URL, username and password are all stored. */
	configured: false,
	showBadge: true,
	picker: null as PickerRequest | null,
	/** Bumped whenever a link changes, so lists showing links refresh. */
	linksEpoch: 0
});

/** Prompts for tracks that are not playing yet (a prefetch found the matches): opened when the
 *  track starts, so the picker never asks about a song the user isn't hearing. */
const pending = new Map<string, PickerRequest>();

let started = false;

/** Once per window: read the settings and listen for the backend's prompts. */
export function initNavidrome() {
	if (started) return;
	started = true;
	refreshNavidrome();
	listen<{
		videoId: string;
		title: string;
		artist: string;
		duration?: number | null;
		candidates: NavidromeCandidate[];
	}>('navidrome-candidates', (e) => {
		const p = e.payload;
		const req: PickerRequest = {
			videoId: p.videoId,
			track: { title: p.title, artist: p.artist, duration: p.duration },
			candidates: p.candidates.map((c) => ({ ...c, matched: true })),
			prompted: true
		};
		if (playback.now?.videoId === p.videoId) openPicker(req);
		else pending.set(p.videoId, req);
	});
}

/** Called on every track change (the badge component's effect). */
export function onTrackChange(videoId: string | undefined) {
	if (!videoId) return;
	const req = pending.get(videoId);
	if (req) {
		pending.delete(videoId);
		openPicker(req);
	}
}

export async function refreshNavidrome() {
	try {
		const [s, st] = await Promise.all([api.getSettings(), status()]);
		navi.showBadge = setting(s, 'navidrome_show_badge') !== 'false';
		navi.configured = st.configured;
	} catch {
		// Settings unreadable: leave everything off, which is the upstream behaviour.
	}
}

export function openPicker(req: PickerRequest) {
	// A prompt never replaces a picker the user opened themselves.
	if (req.prompted && navi.picker && !navi.picker.prompted) return;
	navi.picker = req;
}

/** The picker's request for a queue/search row. */
export function pickerFor(song: api.SongItem): PickerRequest {
	return {
		videoId: song.video_id,
		track: { title: song.title, artist: song.artists, duration: parseDuration(song.duration) }
	};
}
