<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { MessageSquare, RefreshCw, Users } from '@lucide/svelte';
	import type { Summary } from '../api';
	import { usePage } from '../context';
	import type { TextKey } from '../texts';
	import CategoryIcon from './CategoryIcon.svelte';
	import ReportDialog from './ReportDialog.svelte';
	import StatusBadge from './StatusBadge.svelte';

	const page = usePage();
	const { t, config } = page;

	type Filter = 'active' | 'mine' | 'assigned' | 'resolved' | 'dismissed' | 'all';

	let reports = $state<Summary[] | null>(null);
	let users = $state<Record<string, string>>({});
	let filter = $state<Filter>('active');
	// a link from a notification (`?id=`) opens the report right away
	let openId = $state<number | null>(Number(new URLSearchParams(location.search).get('id')) || null);
	let loading = $state(false);

	const FILTERS: { id: Filter; label: TextKey; test: (r: Summary) => boolean; manager?: boolean }[] = [
		{ id: 'active', label: 'filterActive', test: (r) => r.status === 'open' || r.status === 'in_progress' },
		{ id: 'mine', label: 'filterMine', test: (r) => r.created_by === config.user_id || r.affected.includes(config.user_id) },
		{ id: 'assigned', label: 'filterAssigned', test: (r) => r.status === 'in_progress' && r.assignee === config.user_id, manager: true },
		{ id: 'resolved', label: 'filterResolved', test: (r) => r.status === 'resolved' },
		{ id: 'dismissed', label: 'filterDismissed', test: (r) => r.status === 'dismissed' },
		{ id: 'all', label: 'filterAll', test: () => true }
	];
	let filters = $derived(FILTERS.filter((f) => !f.manager || config.manager));
	let shown = $derived(reports?.filter(FILTERS.find((f) => f.id === filter)!.test) ?? []);

	async function load() {
		loading = true;
		try {
			const data = await page.api.list();
			reports = data.reports;
			users = data.users;
		} catch (e) {
			page.fail(e);
			reports ??= [];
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
		<Button variant="ghost" aria-label={t('refresh')} disabled={loading} onclick={load}>
			<RefreshCw size={16} class={loading ? 'animate-spin' : ''} />
		</Button>
	</header>

	<nav class="flex flex-wrap gap-1.5">
		{#each filters as f (f.id)}
			{@const count = reports?.filter(f.test).length ?? 0}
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

	{#if reports === null}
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
						<CategoryIcon category={r.category} />
						<div class="min-w-0 flex-1">
							<div class="flex items-center gap-2">
								<p class="truncate font-semibold">{page.heading(r)}</p>
								<StatusBadge status={r.status} />
							</div>
							<p class="truncate text-xs text-muted">{t(`category_${r.category}`)} · {page.subheading(r)}</p>
							{#if r.description}<p class="mt-0.5 truncate text-sm text-text/90">{r.description}</p>{/if}
							<p class="mt-0.5 truncate text-xs text-faint">
								{t('reportedBy', { name: page.name(users, r.created_by) })} · {page.date(r.updated_at)}
								{#if r.assignee}&nbsp;· {t('handledBy', { name: page.name(users, r.assignee) })}{/if}
							</p>
						</div>
						<div class="flex shrink-0 items-center gap-3 text-xs text-muted">
							{#if r.affected.length}<span class="inline-flex items-center gap-1" title={t('affectedHint', { count: r.affected.length })}><Users size={14} />{t('affected', { count: r.affected.length })}</span>{/if}
							{#if r.comments}<span class="inline-flex items-center gap-1" title={t('commentsHint', { count: r.comments })}><MessageSquare size={14} />{r.comments}</span>{/if}
						</div>
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</div>

{#if openId !== null}
	{#key openId}
		<ReportDialog id={openId} onclose={() => (openId = null)} onchanged={load} />
	{/key}
{/if}
