<script lang="ts">
	// TrackMenu's Navidrome items: "Link to Navidrome track…" (or "Change…" once linked) and
	// "Unlink Navidrome track". Only with a server set up, and never on a local file. `run` is the
	// menu's own handler, which closes it before the action.
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { Link01Icon, Unlink01Icon } from '@hugeicons/core-free-icons';
	import * as api from '$lib/api';
	import type { SongItem } from '$lib/api';
	import { toast } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';
	import { clearLink, getLink, navi, openPicker, pickerFor } from '$lib/navidrome.svelte';

	let { song, run }: { song: SongItem; run: (e: MouseEvent, action?: () => void) => void } =
		$props();

	const shown = $derived(navi.configured && !api.isLocalId(song.video_id));
	let linked = $state(false);
	$effect(() => {
		const id = song.video_id;
		if (!shown) return;
		void navi.linksEpoch;
		getLink(id)
			.then((l) => song.video_id === id && (linked = !!l))
			.catch(() => {});
	});

	async function unlink() {
		try {
			await clearLink(song.video_id);
			navi.linksEpoch++;
			toast.success(t('navidrome.unlinked'));
		} catch (e) {
			toast.error(String(e));
		}
	}
</script>

{#if shown}
	<button
		class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent/10"
		onclick={(e) => run(e, () => openPicker(pickerFor(song)))}
	>
		<HugeiconsIcon icon={Link01Icon} class="h-4 w-4" />
		{linked ? t('navidrome.menu_relink') : t('navidrome.menu_link')}
	</button>
	{#if linked}
		<button
			class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent/10"
			onclick={(e) => run(e, unlink)}
		>
			<HugeiconsIcon icon={Unlink01Icon} class="h-4 w-4" />
			{t('navidrome.menu_unlink')}
		</button>
	{/if}
{/if}
