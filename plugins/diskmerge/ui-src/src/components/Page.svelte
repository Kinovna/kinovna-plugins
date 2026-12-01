<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import { filesHref, type StorageRoot } from '@kinovna/plugin-ui/files';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { CopyX, GitMerge, LoaderCircle, ScanSearch, Search } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { mergeApi, onlyCopies, suggestedTarget, type FileRef, type Group, type Job, type Leftover, type MergeState, type Part } from '../api';
	import { translator } from '../texts';
	import GroupRow from './GroupRow.svelte';
	import JobList from './JobList.svelte';
	import MediaDialog from './MediaDialog.svelte';
	import CompareDialog, { type CompareFile } from './CompareDialog.svelte';
	import NoteEditor from './NoteEditor.svelte';
	import NoteList from './NoteList.svelte';
	import { NoteBook } from '../notes.svelte';

	/**
	 * Disk merge page: scanning the library, a list of titles on several storages with a filter,
	 * merging one by one and in bulk (background queue) and merge progress.
	 */
	let { kinovna }: { kinovna: Kinovna } = $props();

	const MERGE = 'plugin.diskmerge.merge';
	let api = $derived(mergeApi(kinovna));
	let t = $derived(translator(kinovna.context.lang));
	let canMerge = $derived(kinovna.can(MERGE));
	/** Notes for titles (added from Compare). */
	const book = untrack(() => new NoteBook(kinovna, mergeApi(kinovna), translator(kinovna.context.lang)));

	let roots = $state.raw(new Map<string, StorageRoot>());
	let data = $state.raw<MergeState | null>(null);
	/** Chosen target storage (otherwise the proposed one). */
	let targets = $state<Record<string, string>>({});
	let selected = $state<Record<string, boolean>>({});

	let kind = $state<'all' | 'series' | 'movie'>('all');
	let onlySplit = $state(false);
	let copiesOnly = $state(false);
	let showIgnored = $state(false);
	let filter = $state('');

	let ignored = $derived(new Set(data?.ignored ?? []));
	let listed = $derived(new Set((data?.groups ?? []).map((g) => g.key)));
	let busyKeys = $derived(new Set((data?.jobs ?? []).filter((j) => j.state === 'queued' || j.state === 'running').map((j) => j.key)));
	let active = $derived(!!data && (data.scan.running || data.scan.sizing || busyKeys.size > 0));
	let needle = $derived(filter.trim().toLowerCase());
	let shown = $derived(
		(data?.groups ?? []).filter(
			(g) =>
				(kind === 'all' || g.kind === kind) &&
				(!onlySplit || g.unique_elsewhere > 0) &&
				(!copiesOnly || onlyCopies(g, targetOf(g))) &&
				(showIgnored || !ignored.has(g.key)) &&
				(!needle || g.title.toLowerCase().includes(needle))
		)
	);
	let chosen = $derived(shown.filter((g) => selected[g.key] && !busyKeys.has(g.key)));
	/** Displayed titles where it is enough to delete the copies outside the target. */
	let redundant = $derived(shown.filter((g) => !busyKeys.has(g.key) && onlyCopies(g, targetOf(g))));
	let allChosen = $derived(shown.length > 0 && shown.every((g) => selected[g.key] || busyKeys.has(g.key)));

	function fail(e: unknown) {
		kinovna.toast(e instanceof Error ? e.message : String(e), 'error');
	}

	/** Free space of the storages (which of the equal copies to delete). */
	let space = $state.raw<Record<string, number | null>>({});
	/** Free space when the page was opened: used to choose the target on a tie (does not change during deletion). */
	let firstSpace = $state.raw<Record<string, number | null> | null>(null);

	async function load() {
		try {
			[data, space] = await Promise.all([api.state(), api.space()]);
			firstSpace ??= space;
		} catch (e) {
			fail(e);
		}
	}

	/** Storages and status after connecting; the library is scanned right away the first time. */
	function init(_node: HTMLElement) {
		untrack(() => {
			void (async () => {
				try {
					roots = new Map((await api.roots()).map((r) => [r.id, r]));
					await Promise.all([load(), book.load()]);
					if (data && !data.scan.running && !data.scan.finished_at && canMerge) await scan();
				} catch (e) {
					fail(e);
				}
			})();
		});
	}

	/** During scanning and merging the status refreshes every second and a half. */
	function poll(_node: HTMLElement) {
		const timer = setInterval(load, 1500);
		return () => clearInterval(timer);
	}

	async function scan() {
		try {
			await api.scan();
			await load();
		} catch (e) {
			fail(e);
		}
	}

	function targetOf(group: Group) {
		return targets[group.key] ?? suggestedTarget(group, firstSpace ?? {});
	}

	async function enqueue(groups: Group[], dedupe = false) {
		try {
			const items = groups.map((g) => ({ key: g.key, target: targetOf(g) }));
			const { queued } = await (dedupe ? api.dedupe(items) : api.merge(items));
			for (const g of groups) selected[g.key] = false;
			kinovna.toast(t('queued', { count: queued }), 'success');
			await load();
		} catch (e) {
			fail(e);
		}
	}

	async function mergeOne(group: Group) {
		const target = targetOf(group);
		const folder = group.parts.find((p) => p.root_id === target)?.folder ?? '';
		const ok = await kinovna.confirm({
			title: t('mergeTitle', { title: group.title }),
			message: t('mergeMessage', { folder, root: roots.get(target)?.name ?? '?' }),
			confirm: t('confirm')
		});
		if (ok) await enqueue([group]);
	}

	async function mergeChosen() {
		const groups = chosen;
		const ok = await kinovna.confirm({
			title: t('mergeSelectedTitle', { count: groups.length }),
			message: t('mergeSelectedMessage', { count: groups.length }),
			confirm: t('confirm')
		});
		if (ok) await enqueue(groups);
	}

	/** Bulk cleanup: for titles that also lie entirely on the target, delete copies elsewhere. */
	async function dedupeAll() {
		const groups = redundant;
		const ok = await kinovna.confirm({
			title: t('dedupeTitle', { count: groups.length }),
			message: t('dedupeMessage'),
			confirm: t('dedupeConfirm'),
			danger: true
		});
		if (ok) await enqueue(groups, true);
	}

	function toggleAll() {
		const value = !allChosen;
		for (const g of shown) if (!busyKeys.has(g.key)) selected[g.key] = value;
	}

	async function toggleIgnore(group: Group) {
		try {
			const result = await api.ignore(group.key, !ignored.has(group.key));
			if (data) data = { ...data, ignored: result.ignored };
		} catch (e) {
			fail(e);
		}
	}

	async function cancel(id: number) {
		try {
			await api.cancel(id);
			await load();
		} catch (e) {
			fail(e);
		}
	}

	/** File whose media analysis is open. */
	let media = $state.raw<{ rootId: string; path: string; size: number | null } | null>(null);
	let mediaOpen = $state(false);

	function showMedia(rootId: string, path: string, size: number | null) {
		media = { rootId, path, size };
		mediaOpen = true;
	}

	/** Title being compared (metadata of all copies in a table). */
	let comparing = $state.raw<{ group: Group; files: CompareFile[] } | null>(null);
	let compareOpen = $state(false);

	function showCompare(group: Group, files: CompareFile[]) {
		comparing = { group, files };
		compareOpen = true;
	}

	function titleOf(group: Group) {
		return group.year ? `${group.title} (${group.year})` : group.title;
	}

	function openInFiles(rootId: string, path: string) {
		kinovna.navigate(filesHref(rootId, path));
	}

	async function deleteLeftovers(job: Job, items?: Leftover[]) {
		const name = items?.length === 1 ? items[0].path.slice(items[0].path.lastIndexOf('/') + 1) : '';
		const ok = await kinovna.confirm({
			title: items?.length === 1 ? t('deleteLeftoverTitle', { name }) : t('deleteAllTitle', { count: items?.length ?? job.skipped.length }),
			message: t('deleteLeftoverMessage'),
			confirm: t('deleteLeftover'),
			danger: true
		});
		if (!ok) return;
		try {
			const result = await api.deleteLeftovers(job.id, items);
			kinovna.toast(t('deleted', { count: result.deleted }), 'success');
			for (const error of result.errors) kinovna.toast(error, 'error');
			await load();
		} catch (e) {
			fail(e);
		}
	}

	async function deleteFolder(group: Group, part: Part) {
		const ok = await kinovna.confirm({
			title: t('deleteFolderTitle', { folder: part.folder, root: roots.get(part.root_id)?.name ?? '?' }),
			message: t('deleteFolderMessage', { count: part.files.length }),
			confirm: t('deleteFolder'),
			danger: true
		});
		if (!ok) return;
		try {
			await api.deleteFolder(group.key, part.root_id, part.folder);
			kinovna.toast(t('folderDeleted'), 'success');
			await load();
		} catch (e) {
			fail(e);
		}
	}

	/** Deletes the file after confirmation; `true` = deleted. */
	async function deleteFile(group: Group, file: FileRef): Promise<boolean> {
		const name = file.path.slice(file.path.lastIndexOf('/') + 1);
		const ok = await kinovna.confirm({
			title: t('deleteFileTitle', { name, root: roots.get(file.root_id)?.name ?? '?' }),
			message: t('deleteFileMessage'),
			confirm: t('deleteFile'),
			danger: true
		});
		if (!ok) return false;
		try {
			await api.deleteFile(group.key, file.root_id, file.path);
			kinovna.toast(t('fileDeleted'), 'success');
			await load();
			return true;
		} catch (e) {
			fail(e);
			return false;
		}
	}

	async function deleteDuplicate(group: Group, file: FileRef, keep: FileRef) {
		try {
			await api.deleteDuplicate(group.key, file, keep);
			kinovna.toast(t('duplicateDeleted', { root: roots.get(file.root_id)?.name ?? '?' }), 'success');
			await load();
		} catch (e) {
			fail(e);
		}
	}

	async function dismiss(key: string, title: string) {
		const ok = await kinovna.confirm({ title: t('dismissTitle', { title }), message: t('dismissMessage'), confirm: t('dismiss') });
		if (!ok) return;
		try {
			await api.dismiss(key);
			selected[key] = false;
			await load();
		} catch (e) {
			fail(e);
		}
	}

	async function clearJobs() {
		try {
			await api.clearJobs();
			await load();
		} catch (e) {
			fail(e);
		}
	}

	function scanText(state: MergeState) {
		if (state.scan.running) return t('scanning', { count: state.scan.files });
		if (state.scan.sizing) return t('sizing');
		if (state.scan.error) return t('scanFailed', { error: state.scan.error });
		if (!state.scan.finished_at) return t('neverScanned');
		const time = new Date(state.scan.finished_at).toLocaleString(kinovna.context.lang);
		return t('scanned', { time, count: state.groups.length });
	}
</script>

<div class="flex h-full flex-col overflow-y-auto" {@attach init}>
	{#if active}<div hidden {@attach poll}></div>{/if}
	<div class="mx-auto flex w-full max-w-6xl flex-col gap-4 p-4">
		<header class="flex flex-wrap items-start gap-3">
			<div class="min-w-0 flex-1">
				<h1 class="text-xl font-semibold text-text">{t('title')}</h1>
				<p class="mt-1 max-w-3xl text-sm text-muted">{t('description')}</p>
				{#if data}
					<p class={['mt-2 flex items-center gap-2 text-xs', data.scan.error ? 'text-danger' : 'text-faint']}>
						{#if data.scan.running || data.scan.sizing}<LoaderCircle size={12} class="animate-spin text-accent" />{/if}
						{scanText(data)}
					</p>
				{/if}
			</div>
			{#if canMerge}
				<Button variant="secondary" disabled={data?.scan.running} onclick={scan}>
					<ScanSearch size={16} />{data?.scan.finished_at ? t('rescan') : t('scan')}
				</Button>
			{/if}
		</header>

		{#if data}
			<JobList {t} jobs={data.jobs} {roots} {canMerge} oncancel={cancel} onclear={clearJobs} onopen={openInFiles}
				ondelete={deleteLeftovers}
				{listed}
				ondismiss={(job) => dismiss(job.key, job.title)}
			/>
		{/if}

		{#if data && data.groups.length > 0}
			<div class="flex flex-wrap items-center gap-2">
				<div class="flex rounded-lg border border-line p-0.5 text-xs" role="radiogroup">
					{#each [['all', t('all')], ['series', t('series')], ['movie', t('movies')]] as [value, label] (value)}
						<button
							type="button"
							role="radio"
							aria-checked={kind === value}
							class={['rounded-md px-2.5 py-1.5', kind === value ? 'bg-accent/15 text-accent' : 'text-muted hover:text-text']}
							onclick={() => (kind = value as typeof kind)}
						>
							{label}
						</button>
					{/each}
				</div>
				<label class="flex items-center gap-1.5 text-sm text-muted" title={t('onlySplitHint')}>
					<input type="checkbox" class="accent-accent" bind:checked={onlySplit} />{t('onlySplit')}
				</label>
				<label class="flex items-center gap-1.5 text-sm text-muted" title={t('onlyCopiesHint')}>
					<input type="checkbox" class="accent-accent" bind:checked={copiesOnly} />{t('onlyCopies')}
				</label>
				<label class="flex items-center gap-1.5 text-sm text-muted">
					<input type="checkbox" class="accent-accent" bind:checked={showIgnored} />{t('showIgnored')}
				</label>
				<div class="relative ml-auto">
					<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint" />
					<input
						type="search"
						bind:value={filter}
						placeholder={t('filter')}
						aria-label={t('filter')}
						class="w-56 rounded-lg border border-line bg-bg py-1.5 pr-2 pl-8 text-sm text-text outline-none focus:border-accent"
					/>
				</div>
			</div>

			{#if canMerge}
				<div class="flex flex-wrap items-center gap-3 rounded-xl border border-line bg-surface px-3 py-2 text-sm">
					<label class="flex items-center gap-2 text-muted">
						<input type="checkbox" class="accent-accent" checked={allChosen} disabled={shown.length === 0} onclick={toggleAll} />
						{t('selectAll')}
					</label>
					{#if chosen.length > 0}<span class="text-text">{t('selected', { count: chosen.length })}</span>{/if}
					<Button size="sm" variant="danger" class="ml-auto" title={t('dedupeAllHint')} disabled={redundant.length === 0} onclick={dedupeAll}>
						<CopyX size={14} />{t('dedupeAll', { count: redundant.length })}
					</Button>
					<Button size="sm" variant="primary" disabled={chosen.length === 0} onclick={mergeChosen}>
						<GitMerge size={14} />{t('mergeSelected', { count: chosen.length })}
					</Button>
				</div>
			{/if}

			<ul class="flex flex-col gap-2">
				{#each shown as group (group.key)}
					<GroupRow
						{t}
						{group}
						{roots}
						bind:target={() => targetOf(group), (v) => (targets[group.key] = v)}
						bind:selected={() => selected[group.key] ?? false, (v) => (selected[group.key] = v)}
						ignored={ignored.has(group.key)}
						busy={busyKeys.has(group.key)}
						{canMerge}
						onmerge={() => mergeOne(group)}
						onignore={() => toggleIgnore(group)}
						onopen={openInFiles}
						ondismiss={() => dismiss(group.key, group.title)}
						ondeletefolder={(part) => deleteFolder(group, part)}
						lang={kinovna.context.lang}
						loadSizes={api.sizes}
						onmedia={showMedia}
						oncompare={(files) => showCompare(group, files)}
						notes={book.openByItem.get(group.key) ?? 0}
						{space}
						ondeleteduplicate={(file, keep) => deleteDuplicate(group, file, keep)}
						ondeletefile={async (file) => void (await deleteFile(group, file))}
					/>
				{:else}
					<li class="rounded-xl border border-line bg-surface px-3 py-8 text-center text-sm text-faint">{t('emptyFiltered')}</li>
				{/each}
			</ul>
		{:else if data && data.scan.finished_at && !data.scan.running}
			<p class="rounded-xl border border-line bg-surface px-3 py-8 text-center text-sm text-faint">{t('empty')}</p>
		{/if}
	</div>
</div>

{#if comparing}
	{#key comparing}
		<CompareDialog
			{t}
			lang={kinovna.context.lang}
			title={comparing.group.title}
			files={comparing.files}
			bind:open={compareOpen}
			load={api.media}
			ondelete={canMerge ? (f) => deleteFile(comparing!.group, { root_id: f.rootId, path: f.path }) : undefined}
			onnote={(episode) => book.edit({ text: '', item: comparing!.group.key, title: titleOf(comparing!.group), episode: episode || null })}
		>
			{#snippet notes()}
				{@const list = book.list.filter((n) => n.item === comparing!.group.key)}
				{#if list.length}<NoteList {t} lang={kinovna.context.lang} {book} notes={list} showTitle={false} />{/if}
			{/snippet}
		</CompareDialog>
	{/key}
{/if}

{#if media}
	{#key media}
		<MediaDialog {t} lang={kinovna.context.lang} path={media.path} size={media.size} bind:open={mediaOpen} load={() => api.media(media!.rootId, media!.path)} />
	{/key}
{/if}

<NoteEditor {t} {book} />
