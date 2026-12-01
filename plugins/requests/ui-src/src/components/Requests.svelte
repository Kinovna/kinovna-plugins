<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { Check, MessageSquare, Plus, RefreshCw, ThumbsUp } from '@lucide/svelte';
	import type { Summary } from '../api';
	import { usePage } from '../context';
	import type { TextKey } from '../texts';
	import Poster from './Poster.svelte';
	import RequestDialog from './RequestDialog.svelte';
	import SearchDialog from './SearchDialog.svelte';
	import StatusBadge from './StatusBadge.svelte';
	import TitleMeta from './TitleMeta.svelte';

	const page = usePage();
	const { t, config } = page;

	type Filter = 'active' | 'mine' | 'assigned' | 'done' | 'rejected' | 'all';

	let requests = $state<Summary[] | null>(null);
	let users = $state<Record<string, string>>({});
	let filter = $state<Filter>('active');
	let searchOpen = $state(false);
	// a link from a notification (`?id=`) opens the request right away
	let openId = $state<number | null>(Number(new URLSearchParams(location.search).get('id')) || null);
	let loading = $state(false);

	const FILTERS: { id: Filter; label: TextKey; test: (r: Summary) => boolean; manager?: boolean }[] = [
		{ id: 'active', label: 'filterActive', test: (r) => r.status === 'open' || r.status === 'in_progress' },
		{ id: 'mine', label: 'filterMine', test: (r) => r.created_by === config.user_id || r.voters.includes(config.user_id) },
		{ id: 'assigned', label: 'filterAssigned', test: (r) => r.status === 'in_progress' && r.assignee === config.user_id, manager: true },
		{ id: 'done', label: 'filterDone', test: (r) => r.status === 'done' },
		{ id: 'rejected', label: 'filterRejected', test: (r) => r.status === 'rejected' },
		{ id: 'all', label: 'filterAll', test: () => true }
	];
	let filters = $derived(FILTERS.filter((f) => !f.manager || config.manager));
	let shown = $derived(requests?.filter(FILTERS.find((f) => f.id === filter)!.test) ?? []);

	async function load() {
		loading = true;
		try {
			const data = await page.api.list();
			requests = data.requests;
			users = data.users;
		} catch (e) {
			page.fail(e);
			requests ??= [];
		} finally {
			loading = false;
		}
	}

	void load();
</script>

<div class="mx-auto flex max-w-5xl flex-col gap-5 p-6">
	<header class="flex flex-wrap items-end justify-between gap-3">
		<div>
			<h1 class="text-2xl font-bold">{t('title')}</h1>
			<p class="text-sm text-muted">{t('subtitle')}</p>
		</div>
		<div class="flex gap-2">
			<Button variant="ghost" aria-label={t('refresh')} disabled={loading} onclick={load}>
				<RefreshCw size={16} class={loading ? 'animate-spin' : ''} />
			</Button>
			<Button variant="primary" onclick={() => (searchOpen = true)}><Plus size={16} />{t('newRequest')}</Button>
		</div>
	</header>

	<nav class="flex flex-wrap gap-1.5">
		{#each filters as f (f.id)}
			{@const count = requests?.filter(f.test).length ?? 0}
			<button
				class={[
					'rounded-full px-3 py-1.5 text-sm font-medium transition-colors',
					filter === f.id ? 'bg-accent text-accent-ink' : 'bg-surface-2 text-muted hover:bg-surface-3 hover:text-text'
				]}
				onclick={() => (filter = f.id)}
			>
				{t(f.label)}{#if count}<span class="ml-1.5 opacity-70">{count}</span>{/if}
			</button>
		{/each}
	</nav>

	{#if requests === null}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else if shown.length === 0}
		<p class="rounded-xl border border-dashed border-line p-8 text-center text-sm text-muted">{t('empty')}</p>
	{:else}
		<ul class="flex flex-col gap-2">
			{#each shown as r (r.id)}
				<li>
					<button
						class="flex w-full items-center gap-3 rounded-xl border border-line bg-surface p-3 text-left transition-colors hover:border-accent/50 hover:bg-surface-2"
						onclick={() => (openId = r.id)}
					>
						<Poster path={r.poster} alt={r.title} class="w-12" />
						<div class="min-w-0 flex-1">
							<div class="flex items-center gap-2">
								<p class="truncate font-semibold">{r.title}</p>
								<StatusBadge status={r.status} />
								{#if r.in_library}<span class="inline-flex shrink-0 items-center gap-1 text-xs font-semibold text-success"><Check size={13} />{t('inLibrary')}</span>{/if}
							</div>
							<TitleMeta title={r} />
							<p class="mt-0.5 truncate text-xs text-faint">
								{t('requestedBy', { name: page.name(users, r.created_by) })} · {page.date(r.updated_at)}
								{#if r.assignee}&nbsp;· {t('handledBy', { name: page.name(users, r.assignee) })}{/if}
							</p>
						</div>
						<div class="flex shrink-0 items-center gap-3 text-xs text-muted">
							{#if r.voters.length}<span class="inline-flex items-center gap-1" title={t('votesHint', { count: r.voters.length })}><ThumbsUp size={14} />{t('votes', { count: r.voters.length })}</span>{/if}
							{#if r.comments}<span class="inline-flex items-center gap-1" title={t('commentsHint', { count: r.comments })}><MessageSquare size={14} />{r.comments}</span>{/if}
						</div>
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</div>

<SearchDialog
	bind:open={searchOpen}
	onopenrequest={(id) => {
		searchOpen = false;
		openId = id;
	}}
	oncreated={(id) => {
		void load();
		openId = id;
	}}
/>

{#if openId !== null}
	{#key openId}
		<RequestDialog id={openId} onclose={() => (openId = null)} onchanged={load} />
	{/key}
{/if}
