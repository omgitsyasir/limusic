<script lang="ts">
	// The player bar's Navidrome hook: a small pill while the playing track streams from the user's
	// Navidrome server ("Navidrome · FLAC"), off with `navidrome_show_badge`. It also hosts the
	// candidate picker, because the player bar is the one component that is always mounted in the
	// main window, and starts the listener for the backend's "pick a match" prompts.
	import { fade } from 'svelte/transition';
	import { playback } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';
	import { navidromeSource, qualityLabel } from '$lib/navidrome';
	import { initNavidrome, navi, onTrackChange } from '$lib/navidrome.svelte';
	import NavidromeCandidatePicker from './NavidromeCandidatePicker.svelte';

	initNavidrome();

	$effect(() => {
		onTrackChange(playback.now?.videoId);
	});

	const source = $derived(navidromeSource(playback.now));
	const quality = $derived(source ? qualityLabel(source, (n) => t('navidrome.kbps', { n })) : '');
</script>

{#if source && navi.showBadge}
	<span
		class="inline-flex h-4 shrink-0 items-center gap-1 rounded-full bg-primary/12 px-1.5 text-[0.625rem] font-semibold leading-none tracking-wide text-primary"
		title={t('navidrome.badge_title')}
		in:fade={{ duration: 200 }}
	>
		{t('navidrome.badge')}{#if quality}<span class="opacity-60" aria-hidden="true">·</span>{quality}{/if}
	</span>
{/if}

<NavidromeCandidatePicker />
