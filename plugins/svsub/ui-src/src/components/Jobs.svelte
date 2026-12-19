<script lang="ts">
	import { PluginCallError, type Kinovna } from '@kinovna/plugin-ui';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Chip from '@kinovna/plugin-ui/Chip.svelte';
	import RemoveDialog from '@kinovna/plugin-ui/RemoveDialog.svelte';
	import { KeyRound, RefreshCw } from '@lucide/svelte';
	import { onDestroy, untrack } from 'svelte';
	import type { Api, Config, Job } from '../api';
	import { translator, type TextKey } from '../texts';
	import JobRow from './JobRow.svelte';

	let { kinovna, client, config }: { kinovna: Kinovna; client: Api; config: Config } = $props();

	// the bridge and the language do not change while the page is open
	const lang = untrack(() => kinovna.context.lang);
	const t = translator(lang);
	const format = new Intl.DateTimeFormat(lang, { dateStyle: 'short', timeStyle: 'short' });
	const date = (iso: string) => format.format(new Date(iso));

	type Filter = 'active' | 'done' | 'error' | 'all';
	const isActive = (j: Job) => j.status === 'queued' || j.status === 'uploading' || j.status === 'translating';
	const FILTERS: { id: Filter; label: TextKey; test: (j: Job) => boolean }[] = [
		{ id: 'active', label: 'filterActive', test: isActive },
		{ id: 'done', label: 'filterDone', test: (j) => j.status === 'done' },
		{ id: 'error', label: 'filterError', test: (j) => j.status === 'error' },
		{ id: 'all', label: 'filterAll', test: () => true }
	];

	let jobs = $state<Job[] | null>(null);
	let filter = $state<Filter>('all');
	let loading = $state(false);
	let busy = $state<number | null>(null);
	let removing = $state<Job | null>(null);
	let removeOpen = $state(false);

	let shown = $derived(jobs?.filter(FILTERS.find((f) => f.id === filter)!.test) ?? []);
	let running = $derived(jobs?.some(isActive) ?? false);

	const fail = (e: unknown) => kinovna.toast(e instanceof PluginCallError || e instanceof Error ? e.message : String(e), 'error');

	async function load() {
		loading = true;
		try {
			jobs = await client.list();
		} catch (e) {
			fail(e);
			jobs ??= [];
		} finally {
			loading = false;
		}
	}

	async function retry(job: Job) {
		busy = job.id;
		try {
			await client.retry(job.id);
			kinovna.toast(t('retried'), 'success');
			await load();
		} catch (e) {
			fail(e);
		} finally {
			busy = null;
		}
	}

	async function remove(remote: boolean) {
		if (!removing) return;
		try {
			await client.remove(removing.id, remote);
			kinovna.toast(t('removed'), 'success');
			await load();
		} catch (e) {
			fail(e);
			throw e;
		}
	}

	// progress of running translations: every 5 s while something runs, otherwise every 30 s
	let timer: ReturnType<typeof setTimeout> | undefined;
	function tick() {
		timer = setTimeout(
			async () => {
				if (!loading) await load();
				tick();
			},
			running ? 5000 : 30000
		);
	}
	void load().then(tick);
	onDestroy(() => clearTimeout(timer));
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-5 p-6">
	<header class="flex flex-wrap items-end justify-between gap-3">
		<div class="max-w-3xl">
			<h1 class="text-2xl font-bold">{t('title')}</h1>
			<p class="text-sm text-muted">{t('subtitle')}</p>
		</div>
		<Button variant="ghost" aria-label={t('refresh')} disabled={loading} onclick={load}>
			<RefreshCw size={16} class={loading ? 'animate-spin' : ''} />
		</Button>
	</header>

	{#if !config.has_token}
		<p class="flex items-start gap-2 rounded-xl border border-info/40 bg-info/10 p-3 text-sm text-text">
			<KeyRound size={16} class="mt-0.5 shrink-0 text-info" />{t('noToken')}
		</p>
	{/if}

	<nav class="flex flex-wrap gap-1.5">
		{#each FILTERS as f (f.id)}
			{@const count = jobs?.filter(f.test).length ?? 0}
			<Chip active={filter === f.id} onclick={() => (filter = f.id)}>
				{t(f.label)}{#if count}<span class="opacity-70">{count}</span>{/if}
			</Chip>
		{/each}
	</nav>

	{#if jobs === null}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else if shown.length === 0}
		<p class="rounded-xl border border-dashed border-line p-8 text-center text-sm text-muted">{t('empty')}</p>
	{:else}
		<ul class="flex flex-col gap-2">
			{#each shown as job (job.id)}
				<JobRow
					{job}
					{t}
					{date}
					busy={busy === job.id}
					onretry={() => retry(job)}
					onremove={() => {
						removing = job;
						removeOpen = true;
					}}
					onopen={() => kinovna.navigate(`/items/${job.item_id}`)}
				/>
			{/each}
		</ul>
	{/if}
</div>

<RemoveDialog
	bind:open={removeOpen}
	labels={{
		title: t('removeTitle'),
		text: removing ? `${removing.title}: ${t('removeText')}` : t('removeText'),
		deleteFiles: t('removeRemote'),
		deleteFilesHint: t('removeRemoteHint'),
		cancel: t('cancel'),
		remove: t('remove')
	}}
	onremove={remove}
/>
