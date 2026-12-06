<script lang="ts">
	// Pick the Navidrome song a YouTube track plays from. Opened from a track menu ("Link to
	// Navidrome track…") or by the backend when several songs match and the user asked to choose
	// (`navidrome-candidates`). The pick is stored as a link in Rust; the search runs there too.
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { Link01Icon, Search01Icon, Tick02Icon } from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Input } from '$lib/components/ui/input';
	import LimusicLoader from './LimusicLoader.svelte';
	import { toast, playback } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';
	import { formatDuration, songQuality, type NavidromeCandidate } from '$lib/navidrome';
	import { navi, searchCandidates, setLink, getLink } from '$lib/navidrome.svelte';

	const req = $derived(navi.picker);
	let open = $state(false);
	let query = $state('');
	let results = $state<NavidromeCandidate[]>([]);
	let loading = $state(false);
	let error = $state<string | null>(null);
	let linkedId = $state<string | null>(null);
	let seq = 0;

	// Every new request starts fresh: its own candidates, or a search for the track.
	$effect(() => {
		const r = req;
		if (!r) {
			open = false;
			return;
		}
		open = true;
		query = '';
		error = null;
		linkedId = null;
		getLink(r.videoId)
			.then((l) => navi.picker === r && (linkedId = l?.song.id ?? null))
			.catch(() => {});
		if (r.candidates?.length) {
			results = r.candidates;
			loading = false;
		} else {
			run();
		}
	});

	async function run(q?: string) {
		const r = navi.picker;
		if (!r) return;
		const mine = ++seq;
		loading = true;
		error = null;
		try {
			const out = await searchCandidates(r.track, q);
			if (mine === seq) results = out;
		} catch (e) {
			if (mine === seq) {
				results = [];
				error = t('navidrome.picker_error', { error: String(e) });
			}
		} finally {
			if (mine === seq) loading = false;
		}
	}

	async function pick(c: NavidromeCandidate) {
		const r = navi.picker;
		if (!r) return;
		const { matched: _, ...song } = c;
		try {
			await setLink(r.videoId, song);
			navi.linksEpoch++;
			// The track playing now keeps its current stream; the link applies from the next play.
			const playing = playback.now?.videoId === r.videoId;
			toast.success(
				t(playing ? 'navidrome.linked_next' : 'navidrome.linked', { title: song.title })
			);
			navi.picker = null;
		} catch (e) {
			toast.error(String(e));
		}
	}

	const kbps = (n: number) => t('navidrome.kbps', { n });
</script>

<Dialog.Root
	bind:open
	onOpenChange={(o) => {
		if (!o) navi.picker = null;
	}}
>
	<Dialog.Content class="flex max-h-[85dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-2xl">
		<div class="flex items-start gap-3 px-6 pt-6 pr-14 pb-4">
			<span
				class="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary"
			>
				<HugeiconsIcon icon={Link01Icon} class="h-5 w-5" />
			</span>
			<div class="min-w-0">
				<Dialog.Title class="font-heading text-base font-semibold">
					{t('navidrome.picker_title')}
				</Dialog.Title>
				<Dialog.Description class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
					{req?.prompted
						? t('navidrome.picker_prompt_hint')
						: t('navidrome.picker_subtitle', {
								title: req ? `${req.track.title} · ${req.track.artist}` : ''
							})}
				</Dialog.Description>
			</div>
		</div>

		<form
			class="relative px-6 pb-3"
			onsubmit={(e) => {
				e.preventDefault();
				run(query.trim() || undefined);
			}}
		>
			<span
				class="pointer-events-none absolute inset-y-0 left-8.5 flex items-center pb-3 text-muted-foreground"
			>
				<HugeiconsIcon icon={Search01Icon} size={15} />
			</span>
			<Input
				bind:value={query}
				placeholder={t('navidrome.picker_search')}
				aria-label={t('navidrome.picker_search')}
				autocomplete="off"
				spellcheck={false}
				class="pl-8"
			/>
		</form>

		<div class="min-h-40 flex-1 overflow-y-auto border-t px-3 py-2">
			{#if loading}
				<div class="flex h-36 items-center justify-center">
					<LimusicLoader />
				</div>
			{:else if error}
				<p class="px-3 py-6 text-center text-sm text-destructive">{error}</p>
			{:else if results.length === 0}
				<p class="px-3 py-6 text-center text-sm text-muted-foreground">
					{t('navidrome.picker_empty')}
				</p>
			{:else}
				{#each results as c (c.id)}
					<button
						class="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left hover:bg-accent/10"
						onclick={() => pick(c)}
					>
						<div class="min-w-0 flex-1">
							<div class="flex items-center gap-2">
								<span class="truncate text-sm font-medium">{c.title}</span>
								{#if c.matched}
									<span
										class="shrink-0 rounded-full bg-primary/12 px-1.5 py-0.5 text-[10px] font-semibold text-primary"
									>
										{t('navidrome.picker_match')}
									</span>
								{/if}
							</div>
							<div class="truncate text-xs text-muted-foreground">
								{[c.artist, c.album].filter(Boolean).join(' · ')}
							</div>
						</div>
						<div class="shrink-0 text-right text-xs text-muted-foreground tabular-nums">
							<div>{formatDuration(c.duration)}</div>
							<div>{songQuality(c, kbps)}</div>
						</div>
						{#if linkedId === c.id}
							<span class="flex shrink-0 items-center gap-1 text-xs font-medium text-primary">
								<HugeiconsIcon icon={Tick02Icon} size={14} />
								{t('navidrome.picker_linked')}
							</span>
						{:else}
							<span
								class="shrink-0 rounded-md bg-secondary px-2.5 py-1 text-xs font-medium text-secondary-foreground"
							>
								{t('navidrome.picker_link')}
							</span>
						{/if}
					</button>
				{/each}
			{/if}
		</div>
	</Dialog.Content>
</Dialog.Root>
