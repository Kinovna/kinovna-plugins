<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { MessageSquare, Plus, RefreshCw, Search, Users } from '@lucide/svelte';
	import { KINDS, SEVERITIES, isDone, type Kind, type Platform, type Status, type Summary } from '../api';
	import { usePage } from '../context';
	import { KIND_LOOK } from '../kinds';
	import { field } from '../styles';
	import type { TextKey } from '../texts';
	import BugDialog from './BugDialog.svelte';
	import BugForm from './BugForm.svelte';
	import KindBadge from './KindBadge.svelte';
	import Chip from '@kinovna/plugin-ui/Chip.svelte';
	import SeverityIcon from './SeverityIcon.svelte';
	import StatusBadge from './StatusBadge.svelte';

	const page = usePage();
	const { t, config } = page;

	/** The status filter and the "who" filter combine (e.g. unresolved + someone else's) */
	type Filter = 'active' | 'fixed' | 'wont_fix' | 'all';
	type Who = 'all' | 'mine' | 'others' | 'assigned';

	let bugs = $state<Summary[] | null>(null);
	let users = $state<Record<string, string>>({});
	let filter = $state<Filter>('active');
	let who = $state<Who>('all');
	/** Selected platform: the list only with it and the status by it. */
	let platform = $state<Platform | null>(null);
	/** Selected entry kind (`null` = all). */
	let kind = $state<Kind | null>(null);
	type Sort = 'updated' | 'votes' | 'severity';
	let sort = $state<Sort>('updated');
	const SORTS: Sort[] = ['updated', 'votes', 'severity'];
	/** List sorting (equal values keep the order by last change from the server). */
	const ORDER: Record<Sort, (a: Summary, b: Summary) => number> = {
		updated: () => 0,
		votes: (a, b) => b.affected.length - a.affected.length,
		severity: (a, b) => SEVERITIES.indexOf(a.severity) - SEVERITIES.indexOf(b.severity)
	};
	let query = $state('');
	// a link from a notification (`?id=`) opens the bug right away
	let openId = $state<number | null>(Number(new URLSearchParams(location.search).get('id')) || null);
	let creating = $state(false);
	let loading = $state(false);

	/** Bug status: on the selected platform, otherwise overall. */
	const statusOf = (b: Summary): Status => (platform && b.platforms.find((p) => p.platform === platform)?.status) || b.status;

	interface Option<T> {
		id: T;
		label: TextKey;
		hint?: TextKey;
		test: (b: Summary) => boolean;
		manager?: boolean;
	}

	const FILTERS: Option<Filter>[] = [
		{ id: 'active', label: 'filterActive', test: (b) => !isDone(statusOf(b)) },
		{ id: 'fixed', label: 'filterFixed', test: (b) => statusOf(b) === 'fixed' },
		{ id: 'wont_fix', label: 'filterWontFix', test: (b) => statusOf(b) === 'wont_fix' },
		{ id: 'all', label: 'filterAll', test: () => true }
	];
	const WHO: Option<Who>[] = [
		{ id: 'all', label: 'whoAll', test: () => true },
		{ id: 'mine', label: 'filterMine', hint: 'filterMineHint', test: (b) => b.created_by === config.user_id || b.affected.includes(config.user_id) },
		{ id: 'others', label: 'filterOthers', hint: 'filterOthersHint', test: (b) => b.created_by !== config.user_id },
		{ id: 'assigned', label: 'filterAssigned', test: (b) => b.assignee === config.user_id, manager: true }
	];
	let whoOptions = $derived(WHO.filter((f) => !f.manager || config.manager));
	function testOf<T>(options: Option<T>[], id: T): (b: Summary) => boolean {
		return options.find((o) => o.id === id)?.test ?? (() => true);
	}

	/** Bugs of the selected platform matching the search (before the status filter, for the counts). */
	let matching = $derived.by(() => {
		const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
		return (bugs ?? []).filter((b) => {
			if (platform && !b.platforms.some((p) => p.platform === platform)) return false;
			if (kind && b.kind !== kind) return false;
			const haystack = `#${b.id} ${b.title} ${b.description}`.toLowerCase();
			return words.every((w) => haystack.includes(w));
		});
	});
	/** Counts on the badges: each filter with the current selection of the other. */
	let byWho = $derived(matching.filter(testOf(WHO, who)));
	let byStatus = $derived(matching.filter(testOf(FILTERS, filter)));
	let shown = $derived(byWho.filter(testOf(FILTERS, filter)).sort(ORDER[sort]));

	async function load() {
		loading = true;
		try {
			const data = await page.api.list();
			bugs = data.bugs;
			users = data.users;
		} catch (e) {
			page.fail(e);
			bugs ??= [];
		} finally {
			loading = false;
		}
	}

	void load();

	// new bugs and messages appear in the list on their own
	$effect(() => {
		const timer = setInterval(() => {
			if (!document.hidden && openId === null && !creating && !loading) void load();
		}, 60_000);
		return () => clearInterval(timer);
	});
</script>

{#snippet count_(count: number | undefined)}
	{#if count}<span class="ml-0.5 opacity-70">{count}</span>{/if}
{/snippet}

<div class="flex w-full flex-col gap-5 p-6">
	<header class="flex flex-wrap items-end justify-between gap-3">
		<div>
			<h1 class="text-2xl font-bold">{t('title')}</h1>
			<p class="text-sm text-muted">{t('subtitle')}</p>
		</div>
		<div class="flex gap-2">
			<Button variant="ghost" aria-label={t('refresh')} disabled={loading} onclick={load}>
				<RefreshCw size={16} class={loading ? 'animate-spin' : ''} />
			</Button>
			<Button variant="primary" onclick={() => (creating = true)}><Plus size={16} />{t('newBug')}</Button>
		</div>
	</header>

	<div class="flex flex-col gap-3">
		<label class="relative">
			<Search size={16} class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-faint" />
			<input type="search" bind:value={query} placeholder={t('search')} aria-label={t('search')} class={[field, 'pl-9']} />
		</label>
		<nav class="flex flex-wrap gap-1.5" aria-label={t('fieldKind')}>
			<Chip active={kind === null} onclick={() => (kind = null)}>{t('allKinds')}</Chip>
			{#each KINDS as k (k)}
				{@const Icon = KIND_LOOK[k].icon}
				<Chip active={kind === k} onclick={() => (kind = k)}><Icon size={14} />{t(`kinds_${k}`)}</Chip>
			{/each}
		</nav>
		<nav class="flex flex-wrap gap-1.5" aria-label={t('fieldPlatforms')}>
			<Chip active={platform === null} onclick={() => (platform = null)}>{t('allPlatforms')}</Chip>
			{#each config.platforms as p (p.id)}
				{@const count = bugs?.filter((b) => (!kind || b.kind === kind) && b.platforms.some((s) => s.platform === p.id && !isDone(s.status))).length}
				<Chip active={platform === p.id} onclick={() => (platform = p.id)}>{p.name}{@render count_(count)}</Chip>
			{/each}
		</nav>
		<nav class="flex flex-wrap items-center gap-1.5">
			{#each FILTERS as f (f.id)}
				<Chip active={filter === f.id} onclick={() => (filter = f.id)}>{t(f.label)}{@render count_(byWho.filter(f.test).length)}</Chip>
			{/each}
			<span class="mx-1 h-5 w-px bg-line" aria-hidden="true"></span>
			{#each whoOptions as f (f.id)}
				<Chip outline active={who === f.id} title={f.hint ? t(f.hint) : undefined} onclick={() => (who = f.id)}>
					{t(f.label)}{@render count_(byStatus.filter(f.test).length)}
				</Chip>
			{/each}
			<select bind:value={sort} aria-label={t('sort')} class={[field, 'ml-auto w-auto py-1.5']}>
				{#each SORTS as s (s)}<option value={s}>{t(`sort_${s}`)}</option>{/each}
			</select>
		</nav>
	</div>

	{#if bugs === null}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else if shown.length === 0}
		<p class="rounded-xl border border-dashed border-line p-8 text-center text-sm text-muted">{t('empty')}</p>
	{:else}
		<ul class="flex flex-col gap-2">
			{#each shown as b (b.id)}
				<li>
					<button
						class="flex w-full items-center gap-3 rounded-xl border border-line bg-surface p-3 text-left transition-colors hover:border-accent/50 hover:bg-surface-2"
						onclick={() => (openId = b.id)}
					>
						<SeverityIcon severity={b.severity} />
						<div class="min-w-0 flex-1">
							<div class="flex items-center gap-2">
								<p class="truncate font-semibold"><span class="text-faint">#{b.id}</span> {b.title}</p>
								<KindBadge kind={b.kind} />
								<StatusBadge status={statusOf(b)} kind={b.kind} />
							</div>
							<div class="mt-1 flex flex-wrap gap-1">
								{#each b.platforms as p (p.platform)}
									<StatusBadge status={p.status} kind={b.kind} label={page.platform(p.platform)} hint={p.version ? page.doneIn(p.version, b.kind) : undefined} />
								{/each}
							</div>
							{#if b.description}<p class="mt-1 truncate text-sm text-text/90">{b.description}</p>{/if}
							<p class="mt-0.5 truncate text-xs text-faint">
								{t('reportedBy', { name: page.name(users, b.created_by) })} · {page.date(b.updated_at)}
								{#if b.assignee}&nbsp;· {t('handledBy', { name: page.name(users, b.assignee) })}{/if}
							</p>
						</div>
						<div class="flex shrink-0 items-center gap-3 text-xs text-muted">
							{#if b.affected.length}<span class="inline-flex items-center gap-1" title={t('affectedHint', { count: b.affected.length })}><Users size={14} />{t('affected', { count: b.affected.length })}</span>{/if}
							{#if b.unread}<span class="rounded-full bg-accent px-2 py-0.5 font-semibold text-accent-ink">{t('unread', { count: b.unread })}</span>{/if}
							{#if b.comments}<span class="inline-flex items-center gap-1" title={t('commentsHint', { count: b.comments })}><MessageSquare size={14} />{b.comments}</span>{/if}
						</div>
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</div>

{#if openId !== null}
	{#key openId}
		<BugDialog
			id={openId}
			onclose={() => {
				openId = null;
				// opening marks the messages as read
				void load();
			}}
			onchanged={load}
		/>
	{/key}
{/if}

{#if creating}
	<BugForm
		{platform}
		kind={kind ?? 'bug'}
		{users}
		onclose={() => (creating = false)}
		onsubmit={async (fields, text, images) => {
			const { id } = await page.api.create(fields, text, images);
			page.kinovna.toast(t('created', { id }), 'success');
			creating = false;
			void load();
			openId = id;
		}}
	/>
{/if}
