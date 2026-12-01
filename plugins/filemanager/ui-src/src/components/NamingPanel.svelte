<script lang="ts">
	import { LoaderCircle, Save } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Field from '@kinovna/plugin-ui/Field.svelte';
	import type { FilesApi, Naming, NamingSettings } from '../api';
	import type { TextKey, Translate } from '../texts';

	/** Name templates for renaming by metadata: presets, a custom template and a preview. */
	let { t, api, onsaved }: { t: Translate; api: FilesApi; onsaved: () => void } = $props();

	const DELAY_MS = 300;

	let settings = $state.raw<NamingSettings | null>(null);
	let naming = $state<Naming>({ movie: '', episode: '', separator: 'dot', ascii: true });
	let preview = $state.raw<string[]>([]);
	let failed = $state('');
	let saving = $state(false);
	/** Where a token from the help is inserted (the last field that had the cursor). */
	let focused = $state<'movie' | 'episode'>('movie');
	let timer: ReturnType<typeof setTimeout> | undefined;

	/** The preset the template matches (otherwise custom). */
	let preset = $derived(
		settings?.presets.find(
			(p) => p.naming.movie === naming.movie && p.naming.episode === naming.episode && p.naming.separator === naming.separator && p.naming.ascii === naming.ascii
		)?.id ?? 'custom'
	);

	function errorText(e: unknown) {
		return e instanceof Error ? e.message : String(e);
	}

	/** Preview from the server after a change (with a short delay). */
	function schedule() {
		clearTimeout(timer);
		timer = setTimeout(async () => {
			try {
				preview = await api.namingPreview({ ...naming });
				failed = '';
			} catch (e) {
				failed = errorText(e);
			}
		}, DELAY_MS);
	}

	function choose(id: string) {
		const found = settings?.presets.find((p) => p.id === id);
		if (!found) return;
		naming = { ...found.naming };
		schedule();
	}

	function insert(token: string) {
		naming[focused] = naming[focused] + token;
		schedule();
	}

	/** Saved templates and preview right on open. */
	function start(_node: HTMLElement) {
		untrack(async () => {
			try {
				settings = await api.naming();
				naming = { ...settings.naming };
				schedule();
			} catch (e) {
				failed = errorText(e);
			}
		});
		return () => clearTimeout(timer);
	}

	async function save() {
		saving = true;
		try {
			settings = await api.saveNaming({ ...naming });
			naming = { ...settings.naming };
			onsaved();
		} catch (e) {
			failed = errorText(e);
		} finally {
			saving = false;
		}
	}
</script>

<section {@attach start} class="flex flex-col gap-3 rounded-xl border border-line bg-surface p-3">
	<div>
		<h3 class="text-sm font-semibold text-text">{t('namingTitle')}</h3>
		<p class="text-xs text-muted">{t('namingHint')}</p>
	</div>
	{#if settings}
		<div class="grid gap-3 md:grid-cols-3">
			<Field label={t('namingPreset')}>
				<select class="field" value={preset} onchange={(e) => choose(e.currentTarget.value)}>
					{#each settings.presets as p (p.id)}<option value={p.id}>{t(`preset${p.id}` as TextKey)}</option>{/each}
					{#if preset === 'custom'}<option value="custom">{t('presetcustom')}</option>{/if}
				</select>
			</Field>
			<Field label={t('namingSeparator')}>
				<select class="field" bind:value={naming.separator} onchange={schedule}>
					<option value="dot">{t('separatordot')}</option>
					<option value="space">{t('separatorspace')}</option>
				</select>
			</Field>
			<label class="flex items-center gap-2 self-end pb-2 text-sm">
				<input type="checkbox" class="accent-accent" bind:checked={naming.ascii} onchange={schedule} />
				{t('namingAscii')}
			</label>
		</div>
		<Field label={t('namingMovie')}>
			<input class="field font-mono" spellcheck="false" bind:value={naming.movie} oninput={schedule} onfocus={() => (focused = 'movie')} />
		</Field>
		<Field label={t('namingEpisode')} hint={t('namingEpisodeHint')}>
			<input class="field font-mono" spellcheck="false" bind:value={naming.episode} oninput={schedule} onfocus={() => (focused = 'episode')} />
		</Field>
		<div class="flex flex-wrap items-center gap-1 text-xs text-muted">
			{t('namingTokens')}:
			{#each settings.tokens as token (token)}
				<button
					type="button"
					class="rounded bg-surface-2 px-1 font-mono hover:bg-surface-3 hover:text-text"
					onclick={() => insert(token)}>{token}</button
				>
			{/each}
		</div>
		<div class="flex flex-col gap-1 rounded-lg border border-line bg-bg px-3 py-2 text-xs">
			<span class="font-medium text-muted">{t('namingPreview')}</span>
			{#if failed}
				<span class="text-danger">{failed}</span>
			{:else}
				{#each preview as line, i (i)}<code class="break-all">{line}</code>{/each}
			{/if}
		</div>
		<div class="flex justify-end">
			<Button size="sm" variant="primary" disabled={saving} onclick={save}>
				{#if saving}<LoaderCircle size={14} class="animate-spin" />{:else}<Save size={14} />{/if}
				{t('namingSave')}
			</Button>
		</div>
	{:else if failed}
		<p class="text-sm text-danger">{failed}</p>
	{:else}
		<LoaderCircle size={16} class="animate-spin text-accent" />
	{/if}
</section>
