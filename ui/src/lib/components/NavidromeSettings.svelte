<script module lang="ts">
	// The Settings rail's icon for this tab, exported so the dialog needs one import for the tab.
	import { ServerStack01Icon } from '@hugeicons/core-free-icons';
	export const MEDIA_SERVERS_ICON = ServerStack01Icon;
</script>

<script lang="ts">
	// The Media servers tab: the Navidrome (Subsonic) override. Server details, how tracks are
	// matched, and the tracks linked by hand. Built like the Scrobbling tab: rows in cards, switches
	// and selects saved straight through `set_setting`, typed fields debounced.
	//
	// The password is write-only from here: it goes to Rust with `navidrome_save_credentials` and
	// only "a password is stored" ever comes back, shown as the field's placeholder.
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { CheckmarkCircle02Icon, Unlink01Icon } from '@hugeicons/core-free-icons';
	import { untrack, type Snippet } from 'svelte';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Switch } from '$lib/components/ui/switch';
	import * as Select from '$lib/components/ui/select';
	import * as api from '$lib/api';
	import { toast } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';
	import {
		MATCH_MODES,
		MULTI_MATCH,
		clampTolerance,
		formatDuration,
		setting,
		songQuality,
		type MatchMode,
		type MultiMatch,
		type NavidromeLink
	} from '$lib/navidrome';
	import * as nd from '$lib/navidrome.svelte';

	let { settings }: { settings: Record<string, string> } = $props();

	const GROUP = 'mb-7 last:mb-1';
	const LABEL =
		'mb-2 px-1 text-[11px] font-semibold uppercase tracking-[0.08em] text-muted-foreground';
	const CARD = 'divide-y divide-border/60 overflow-hidden rounded-xl border bg-card';
	const HINT = 'mb-2 px-1 max-w-prose text-xs leading-relaxed text-muted-foreground';

	// --- Server ---
	let url = $state(untrack(() => settings.navidrome_url ?? ''));
	let username = $state(untrack(() => settings.navidrome_username ?? ''));
	let password = $state('');
	let hasPassword = $state(false);
	let saving = $state(false);
	let testing = $state(false);
	let testResult = $state<{ ok: boolean; text: string } | null>(null);

	nd.status()
		.then((s) => (hasPassword = s.hasPassword))
		.catch(() => {});

	const canSave = $derived(!!url.trim() && !!username.trim() && (hasPassword || !!password));

	async function saveServer() {
		if (!canSave || saving) return;
		saving = true;
		try {
			await nd.saveCredentials(url.trim(), username.trim(), password || undefined);
			settings.navidrome_url = url.trim();
			settings.navidrome_username = username.trim();
			if (password) hasPassword = true;
			password = '';
			await nd.refreshNavidrome();
			toast.success(t('navidrome.saved'));
		} catch (e) {
			toast.error(String(e));
		} finally {
			saving = false;
		}
	}

	async function test() {
		if (testing) return;
		testing = true;
		testResult = null;
		try {
			const r = await nd.testConnection(url.trim(), username.trim(), password || undefined);
			testResult = {
				ok: true,
				text: t('navidrome.test_ok', {
					server: r.type ? r.type[0].toUpperCase() + r.type.slice(1) : 'Subsonic',
					version: r.serverVersion ?? r.version ?? ''
				}).trim()
			};
		} catch (e) {
			testResult = { ok: false, text: t('navidrome.test_failed', { error: String(e) }) };
		} finally {
			testing = false;
		}
	}

	// --- Switches and selects ---
	type Key =
		| 'navidrome_enabled'
		| 'navidrome_match_mode'
		| 'navidrome_duration_tolerance_sec'
		| 'navidrome_multi_match_behavior'
		| 'navidrome_scrobble'
		| 'navidrome_show_badge';

	function put(key: Key, value: string) {
		settings[key] = value;
		api.setSetting(key, value).catch((e) => toast.error(String(e)));
		if (key === 'navidrome_show_badge') nd.navi.showBadge = value !== 'false';
	}
	const on = (key: Key) => setting(settings, key) === 'true';

	const MODE_LABELS = $derived<Record<MatchMode, string>>({
		strict: t('navidrome.mode_strict'),
		lenient: t('navidrome.mode_lenient'),
		title_only: t('navidrome.mode_title_only')
	});
	const MULTI_LABELS = $derived<Record<MultiMatch, string>>({
		auto_best: t('navidrome.multi_auto_best'),
		prompt_user: t('navidrome.multi_prompt_user')
	});
	const mode = $derived(setting(settings, 'navidrome_match_mode') as MatchMode);
	const multi = $derived(setting(settings, 'navidrome_multi_match_behavior') as MultiMatch);

	let tolerance = $state(
		untrack(() => clampTolerance(setting(settings, 'navidrome_duration_tolerance_sec')))
	);
	let toleranceTimer: ReturnType<typeof setTimeout> | undefined;
	function setTolerance(v: unknown) {
		tolerance = clampTolerance(v);
		clearTimeout(toleranceTimer);
		toleranceTimer = setTimeout(
			() => put('navidrome_duration_tolerance_sec', String(tolerance)),
			250
		);
	}

	// --- Links ---
	let links = $state<NavidromeLink[]>([]);
	$effect(() => {
		void nd.navi.linksEpoch;
		nd.listLinks()
			.then((l) => (links = l))
			.catch(() => {});
	});
	async function unlink(videoId: string) {
		try {
			await nd.clearLink(videoId);
			links = links.filter((l) => l.videoId !== videoId);
			toast.success(t('navidrome.unlinked'));
		} catch (e) {
			toast.error(String(e));
		}
	}
	const kbps = (n: number) => t('navidrome.kbps', { n });
</script>

{#snippet row_(o: { title: string; desc?: string; control?: Snippet; below?: Snippet })}
	<div data-setting-row class="px-4 py-3.5">
		<div class="flex items-center justify-between gap-4">
			<span class="min-w-0 text-sm font-medium">{o.title}</span>
			{#if o.control}
				<div class="shrink-0">{@render o.control()}</div>
			{/if}
		</div>
		{#if o.desc}
			<p class="mt-1.5 text-xs leading-relaxed text-muted-foreground">{o.desc}</p>
		{/if}
		{#if o.below}
			<div class="mt-3">{@render o.below()}</div>
		{/if}
	</div>
{/snippet}

<div class="min-w-0 flex-1 overflow-y-auto px-6 py-5">
	<section class={GROUP}>
		<h3 class={LABEL}>{t('navidrome.server_section')}</h3>
		<p class={HINT}>{t('navidrome.server_hint')}</p>
		<div data-settings-card class={CARD}>
			<form
				class="grid gap-3 px-4 py-4"
				onsubmit={(e) => {
					e.preventDefault();
					saveServer();
				}}
			>
				<label class="grid gap-1.5">
					<span class="text-sm font-medium">{t('navidrome.url')}</span>
					<Input
						bind:value={url}
						placeholder={t('navidrome.url_placeholder')}
						autocomplete="off"
						spellcheck={false}
					/>
				</label>
				<div class="grid gap-3 sm:grid-cols-2">
					<label class="grid gap-1.5">
						<span class="text-sm font-medium">{t('navidrome.username')}</span>
						<Input bind:value={username} autocomplete="off" spellcheck={false} />
					</label>
					<label class="grid gap-1.5">
						<span class="text-sm font-medium">{t('navidrome.password')}</span>
						<Input
							type="password"
							bind:value={password}
							placeholder={hasPassword ? t('navidrome.password_saved') : t('navidrome.password')}
							autocomplete="new-password"
						/>
					</label>
				</div>
				<div class="flex flex-wrap items-center gap-2">
					<Button type="submit" size="sm" disabled={!canSave || saving}>
						{t('navidrome.save')}
					</Button>
					<Button
						type="button"
						variant="secondary"
						size="sm"
						disabled={testing || !url.trim() || !username.trim() || (!password && !hasPassword)}
						onclick={test}
					>
						{testing ? t('navidrome.testing') : t('navidrome.test')}
					</Button>
					{#if testResult}
						<span
							class="flex min-w-0 items-center gap-1.5 text-xs {testResult.ok
								? 'text-primary'
								: 'text-destructive'}"
						>
							{#if testResult.ok}
								<HugeiconsIcon icon={CheckmarkCircle02Icon} size={14} />
							{/if}
							<span class="truncate">{testResult.text}</span>
						</span>
					{/if}
				</div>
			</form>
		</div>
	</section>

	<section class={GROUP}>
		<h3 class={LABEL}>{t('navidrome.matching_section')}</h3>
		<div data-settings-card class={CARD}>
			{#snippet enabledSwitch()}
				<Switch
					checked={on('navidrome_enabled')}
					onCheckedChange={(v) => put('navidrome_enabled', String(v))}
				/>
			{/snippet}
			{@render row_({ title: t('navidrome.enabled'), desc: t('navidrome.enabled_hint'), control: enabledSwitch })}

			{#snippet modeSelect()}
				<Select.Root type="single" value={mode} onValueChange={(v) => put('navidrome_match_mode', v)}>
					<Select.Trigger class="h-8 w-36" aria-label={t('navidrome.match_mode')}>
						<span class="flex-1 truncate text-left">{MODE_LABELS[mode] ?? mode}</span>
					</Select.Trigger>
					<Select.Content>
						{#each MATCH_MODES as m (m)}
							<Select.Item value={m} label={MODE_LABELS[m]}>{MODE_LABELS[m]}</Select.Item>
						{/each}
					</Select.Content>
				</Select.Root>
			{/snippet}
			{@render row_({ title: t('navidrome.match_mode'), desc: t('navidrome.match_mode_hint'), control: modeSelect })}

			{#snippet toleranceInput()}
				<div class="flex items-center gap-2">
					<Input
						type="number"
						min="0"
						max="60"
						class="h-8 w-20"
						value={tolerance}
						oninput={(e) => setTolerance((e.currentTarget as HTMLInputElement).value)}
						aria-label={t('navidrome.tolerance')}
					/>
					<span class="text-xs text-muted-foreground">{t('navidrome.tolerance_value', { n: tolerance })}</span>
				</div>
			{/snippet}
			{@render row_({ title: t('navidrome.tolerance'), desc: t('navidrome.tolerance_hint'), control: toleranceInput })}

			{#snippet multiSelect()}
				<Select.Root
					type="single"
					value={multi}
					onValueChange={(v) => put('navidrome_multi_match_behavior', v)}
				>
					<Select.Trigger class="h-8 w-40" aria-label={t('navidrome.multi')}>
						<span class="flex-1 truncate text-left">{MULTI_LABELS[multi] ?? multi}</span>
					</Select.Trigger>
					<Select.Content>
						{#each MULTI_MATCH as m (m)}
							<Select.Item value={m} label={MULTI_LABELS[m]}>{MULTI_LABELS[m]}</Select.Item>
						{/each}
					</Select.Content>
				</Select.Root>
			{/snippet}
			{@render row_({ title: t('navidrome.multi'), desc: t('navidrome.multi_hint'), control: multiSelect })}
		</div>
	</section>

	<section class={GROUP}>
		<h3 class={LABEL}>{t('navidrome.playback_section')}</h3>
		<div data-settings-card class={CARD}>
			{#snippet scrobbleSwitch()}
				<Switch
					checked={on('navidrome_scrobble')}
					onCheckedChange={(v) => put('navidrome_scrobble', String(v))}
				/>
			{/snippet}
			{@render row_({ title: t('navidrome.scrobble'), desc: t('navidrome.scrobble_hint'), control: scrobbleSwitch })}

			{#snippet badgeSwitch()}
				<Switch
					checked={on('navidrome_show_badge')}
					onCheckedChange={(v) => put('navidrome_show_badge', String(v))}
				/>
			{/snippet}
			{@render row_({ title: t('navidrome.show_badge'), desc: t('navidrome.show_badge_hint'), control: badgeSwitch })}
		</div>
	</section>

	<section class={GROUP}>
		<h3 class={LABEL}>{t('navidrome.links_section')}</h3>
		<p class={HINT}>{t('navidrome.links_hint')}</p>
		<div data-settings-card class={CARD}>
			{#each links as l (l.videoId)}
				<div class="flex items-center gap-3 px-4 py-2.5">
					<div class="min-w-0 flex-1">
						<div class="truncate text-sm font-medium">{l.song.title}</div>
						<div class="truncate text-xs text-muted-foreground">
							{[l.song.artist, l.song.album, formatDuration(l.song.duration), songQuality(l.song, kbps)]
								.filter(Boolean)
								.join(' · ')}
						</div>
					</div>
					<Button
						variant="ghost"
						size="sm"
						class="shrink-0 gap-1.5"
						onclick={() => unlink(l.videoId)}
					>
						<HugeiconsIcon icon={Unlink01Icon} size={15} />
						{t('navidrome.unlink')}
					</Button>
				</div>
			{:else}
				<p class="px-4 py-3.5 text-xs text-muted-foreground">{t('navidrome.links_empty')}</p>
			{/each}
		</div>
	</section>
</div>
