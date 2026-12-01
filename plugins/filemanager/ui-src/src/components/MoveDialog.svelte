<script lang="ts">
	import { Check, ChevronRight, Folder, FolderPlus, House, LoaderCircle, Search, X } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { joinPath, parentOf, type FileEntry, type FileTarget, type FilesApi, type StorageRoot } from '../api';
	import type { Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';

	/**
	 * Target folder selection for moving or copying one or more items (writable storages): browsing,
	 * search (typing filters the folder, Enter searches subfolders too) and a new folder right in the target.
	 */
	let {
		t,
		api,
		roots,
		sources,
		mode = 'move',
		open = $bindable(false),
		onsubmit
	}: {
		t: Translate;
		api: FilesApi;
		roots: StorageRoot[];
		/** What is being moved (items of one folder). */
		sources: FileTarget[];
		/** Move or copy (the same folder is allowed: a copy gets a name suffix). */
		mode?: 'move' | 'copy';
		open?: boolean;
		/** Target folder (items keep their name). */
		onsubmit: (folder: FileTarget) => Promise<void>;
	} = $props();

	let writable = $derived(roots.filter((r) => r.writable));
	let rootId = $state('');
	let dir = $state('');
	let folders = $state.raw<FileEntry[]>([]);
	let busy = $state(false);
	let loading = $state(false);
	let error = $state('');
	let crumbs = $derived(dir ? dir.split('/') : []);
	let source = $derived(sources[0]);
	/** A folder cannot go into itself; nor can a move go to the same place. */
	let invalid = $derived(
		sources.some(
			(s) =>
				rootId === s.root_id && ((mode === 'move' && parentOf(s.path) === dir) || dir === s.path || dir.startsWith(`${s.path}/`))
		)
	);

	/** Search: the text filters the current folder, Enter searches subfolders too. */
	let filter = $state('');
	let results = $state.raw<{ entries: FileEntry[]; truncated: boolean; query: string } | null>(null);
	let shown = $derived.by(() => {
		if (results) return results.entries;
		const needle = filter.trim().toLowerCase();
		return needle ? folders.filter((f) => f.name.toLowerCase().includes(needle)) : folders;
	});

	/** New folder in the current target (`null` = the field is not shown). */
	let newName = $state<string | null>(null);
	let newValid = $derived(newName !== null && newName.trim() !== '' && !/[\\/]/.test(newName) && newName.trim() !== '.' && newName.trim() !== '..');

	/** Request order: a slower older response is discarded after a newer one. */
	let request = 0;

	async function browse(root: string, path: string) {
		const mine = ++request;
		loading = true;
		error = '';
		try {
			const list = await api.list(root, path);
			if (mine !== request) return;
			rootId = root;
			dir = path;
			folders = list.filter((e) => e.dir);
			filter = '';
			results = null;
			newName = null;
		} catch (e) {
			if (mine === request) error = message(e);
		} finally {
			if (mine === request) loading = false;
		}
	}

	async function searchDeep(event: SubmitEvent) {
		event.preventDefault();
		const query = filter.trim();
		if (query.length < 2) return;
		const mine = ++request;
		loading = true;
		error = '';
		try {
			const found = await api.search(rootId, dir, query);
			if (mine !== request) return;
			results = { entries: found.entries.filter((e) => e.dir), truncated: found.truncated, query };
		} catch (e) {
			if (mine === request) error = message(e);
		} finally {
			if (mine === request) loading = false;
		}
	}

	async function createFolder(event: SubmitEvent) {
		event.preventDefault();
		if (!newValid || newName === null || busy) return;
		busy = true;
		error = '';
		try {
			const created = await api.mkdir(rootId, joinPath(dir, newName.trim()));
			await browse(rootId, created.path);
		} catch (e) {
			error = message(e);
		} finally {
			busy = false;
		}
	}

	function message(e: unknown) {
		return e instanceof Error ? e.message : String(e);
	}

	function focus(input: HTMLInputElement) {
		input.focus();
	}

	/** Esc in the new-folder field closes only the field, not the whole dialog. */
	function cancelNew(event: KeyboardEvent) {
		if (event.key !== 'Escape') return;
		event.preventDefault();
		event.stopPropagation();
		newName = null;
	}

	/** On open it starts in the storage and folder it is being moved from. */
	function start(_node: HTMLElement) {
		untrack(() => {
			if (!source) return;
			const startRoot = writable.some((r) => r.id === source.root_id) ? source.root_id : (writable[0]?.id ?? '');
			void browse(startRoot, startRoot === source.root_id ? parentOf(source.path) : '');
		});
	}

	async function submit() {
		busy = true;
		try {
			await onsubmit({ root_id: rootId, path: dir });
			open = false;
		} finally {
			busy = false;
		}
	}
</script>

<Modal title={t(mode === 'copy' ? 'copyTo' : 'moveTo')} bind:open closeLabel={t('cancel')}>
	<div class="flex flex-col gap-3" {@attach start}>
		<select
			class="rounded-lg border border-line bg-bg px-3 py-2 text-sm text-text outline-none focus:border-accent"
			value={rootId}
			onchange={(e) => browse(e.currentTarget.value, '')}
		>
			{#each writable as root (root.id)}<option value={root.id}>{root.name}</option>{/each}
		</select>
		<nav class="flex flex-wrap items-center gap-1 text-sm text-muted">
			<button class="rounded p-1 hover:bg-surface-2 hover:text-text" aria-label={t('roots')} onclick={() => browse(rootId, '')}><House size={14} /></button>
			{#each crumbs as crumb, i (i)}
				<ChevronRight size={12} />
				<button class="rounded px-1 hover:bg-surface-2 hover:text-text" onclick={() => browse(rootId, crumbs.slice(0, i + 1).join('/'))}>{crumb}</button>
			{/each}
		</nav>
		<div class="flex items-center gap-2">
			<form class="relative min-w-0 flex-1" onsubmit={searchDeep}>
				<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint" />
				<input
					type="search"
					bind:value={filter}
					oninput={() => (results = null)}
					placeholder={t('searchPlaceholder')}
					aria-label={t('search')}
					title={t('searchHint')}
					class="w-full rounded-lg border border-line bg-bg py-1.5 pr-2 pl-8 text-sm text-text outline-none focus:border-accent"
				/>
			</form>
			<Button size="sm" disabled={!rootId || newName !== null} onclick={() => (newName = '')}><FolderPlus size={14} />{t('newFolder')}</Button>
		</div>
		{#if newName !== null}
			<form class="flex items-center gap-2" onsubmit={createFolder}>
				<FolderPlus size={16} class="shrink-0 text-accent" />
				<input
					{@attach focus}
					bind:value={newName}
					onkeydown={cancelNew}
					placeholder={t('folderName')}
					aria-label={t('folderName')}
					autocomplete="off"
					class="min-w-0 flex-1 rounded-lg border border-line bg-bg px-3 py-1.5 text-sm text-text outline-none focus:border-accent"
				/>
				<Button size="sm" variant="primary" type="submit" disabled={!newValid || busy} aria-label={t('create')}><Check size={14} /></Button>
				<Button size="sm" variant="ghost" aria-label={t('cancel')} onclick={() => (newName = null)}><X size={14} /></Button>
			</form>
		{/if}
		{#if results}
			<p class="flex items-center gap-2 text-xs text-muted">
				<span>{t(results.truncated ? 'searchFoundLimited' : 'searchFound', { count: String(results.entries.length), query: results.query })}</span>
				<button class="ml-auto text-accent hover:underline" onclick={() => ((results = null), (filter = ''))}>{t('searchClose')}</button>
			</p>
		{/if}
		<ul class="relative max-h-64 min-h-24 overflow-y-auto rounded-lg border border-line" aria-busy={loading}>
			{#if loading}
				<li class="absolute inset-0 flex items-center justify-center bg-bg/60"><LoaderCircle size={16} class="animate-spin text-accent" /></li>
			{/if}
			{#each shown as folder (folder.path)}
				<li>
					<button class="flex w-full min-w-0 items-center gap-2 px-3 py-2 text-left text-sm hover:bg-surface-2" onclick={() => browse(rootId, folder.path)}>
						<Folder size={16} class="shrink-0 text-accent" /><span class="truncate">{folder.name}</span>
						{#if results && parentOf(folder.path) !== dir}
							<span class="ml-auto min-w-0 shrink truncate text-xs text-faint">{parentOf(folder.path)}</span>
						{/if}
					</button>
				</li>
			{:else}
				<li class="px-3 py-4 text-center text-sm text-faint">{filter.trim() || results ? t('noMatches') : t('empty')}</li>
			{/each}
		</ul>
		{#if error}<p class="text-xs text-danger">{error}</p>{/if}
		{#if invalid}<p class="text-xs text-danger">{t('sameLocation')}</p>{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" disabled={invalid || busy || !rootId} onclick={submit}>{t(mode === 'copy' ? 'copyHere' : 'moveHere')}</Button>
	{/snippet}
</Modal>
