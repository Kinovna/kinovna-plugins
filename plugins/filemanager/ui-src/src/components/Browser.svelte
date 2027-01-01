<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import {
		ArrowUp,
		Clapperboard,
		Clock,
		Copy,
		Download,
		Eye,
		File,
		FileImage,
		FileText,
		FileVideo,
		Folder,
		FolderInput,
		FolderPlus,
		FolderUp,
		HardDrive,
		ListPlus,
		LoaderCircle,
		Lock,
		PackageOpen,
		Pencil,
		RefreshCw,
		Search,
		SlidersHorizontal,
		Trash2,
		Upload,
		WandSparkles,
		X
	} from '@lucide/svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import {
		LIBRARY_ADD,
		LIBRARY_DELETE,
		MEDIA_EDIT,
		WRITE,
		baseName,
		filesApi,
		isArchive,
		joinPath,
		mediaEditHref,
		normalizePath,
		parentOf,
		rootOfPath,
		type FileEntry,
		type FileTarget,
		type ManyResult,
		type Operation,
		type SearchResult,
		type StorageRoot,
		type UploadItem
	} from '../api';
	import { VIDEO, formatSize as size, previewKind } from '../preview';
	import { translator } from '../texts';
	import { fromDrop, fromInput, hasFiles } from '../upload';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import ExtractDialog from './ExtractDialog.svelte';
	import MoveDialog from './MoveDialog.svelte';
	import NameDialog from './NameDialog.svelte';
	import PathBar from './PathBar.svelte';
	import ReleaseDialog from './ReleaseDialog.svelte';
	import Preview from './Preview.svelte';
	import UploadFoldersDialog from './UploadFoldersDialog.svelte';

	let { kinovna }: { kinovna: Kinovna } = $props();

	let api = $derived(filesApi(kinovna));
	let t = $derived(translator(kinovna.context.lang));
	let canWrite = $derived(kinovna.can(WRITE));
	/** Adding titles is a Kinovna permission (the add wizard), not the plugin's. */
	let canAdd = $derived(kinovna.can(LIBRARY_ADD));
	let canRemoveLibrary = $derived(kinovna.can(LIBRARY_DELETE));
	/** Video tracks are edited by the Media editor plugin (if installed and the user may use it). */
	let canEditTracks = $derived(kinovna.can(MEDIA_EDIT));

	let roots = $state.raw<StorageRoot[]>([]);
	let rootId = $state('');
	let path = $state('');
	let entries = $state.raw<FileEntry[]>([]);
	let loading = $state(true);
	let operations = $state.raw<Operation[]>([]);

	/** Search text: filters the current folder right away, Enter searches subfolders too. */
	let filter = $state('');
	let searching = $state(false);
	/** Subfolder search results (`null` = browsing a folder). */
	let results = $state.raw<(SearchResult & { query: string }) | null>(null);

	let root = $derived(roots.find((r) => r.id === rootId));
	let editable = $derived(canWrite && Boolean(root?.writable));
	let running = $derived(operations.filter((o) => o.state === 'running'));
	let queued = $derived(operations.filter((o) => o.state === 'queued').length);
	let shown = $derived.by(() => {
		if (results) return results.entries;
		const needle = filter.trim().toLowerCase();
		return needle ? entries.filter((e) => e.name.toLowerCase().includes(needle)) : entries;
	});

	/** Selected items (paths) for bulk operations. */
	const selected = new SvelteSet<string>();
	/** Last click into the selection: Shift+click selects the range from it. */
	let anchor = -1;
	let allSelected = $derived(shown.length > 0 && shown.every((e) => selected.has(e.path)));

	// dialogy
	let newFolderOpen = $state(false);
	let renaming = $state<FileEntry | null>(null);
	let renameOpen = $state(false);
	/** What is being moved or copied (one item from a row or the selection). */
	let moving = $state.raw<string[]>([]);
	let transfer = $state<'move' | 'copy'>('move');
	let moveOpen = $state(false);
	/** Renaming by metadata (library files). */
	let releasing = $state.raw<string[]>([]);
	let releaseOpen = $state(false);
	/** Selected videos (renaming by metadata: from the library, otherwise by file name). */
	/** Archives being extracted (one from a row or the selected ones). */
	let extracting = $state.raw<string[]>([]);
	let extractOpen = $state(false);
	let selectedArchives = $derived(shown.filter((e) => !e.dir && isArchive(e.name) && selected.has(e.path)).map((e) => e.path));
	let selectedVideos = $derived(shown.filter((e) => !e.dir && VIDEO.test(e.name) && selected.has(e.path)).map((e) => e.path));

	let dateFormat = $derived(new Intl.DateTimeFormat(kinovna.context.lang, { dateStyle: 'medium', timeStyle: 'short' }));
	const formatSize = (bytes: number | null) => size(bytes, kinovna.context.lang);

	/** File preview (text, image, media). */
	let previewing = $state<FileEntry | null>(null);
	let previewOpen = $state(false);

	function preview(entry: FileEntry) {
		previewing = entry;
		previewOpen = true;
	}

	function fail(e: unknown) {
		kinovna.toast(e instanceof Error ? e.message : String(e), 'error');
	}

	/** Request order: a response to an older request (slow large folder) is discarded after a newer one. */
	let request = 0;

	async function open(nextRoot: string, nextPath: string) {
		const mine = ++request;
		loading = true;
		searching = false;
		try {
			const list = await api.list(nextRoot, nextPath);
			if (mine !== request) return;
			entries = list;
			rootId = nextRoot;
			path = nextPath;
			filter = '';
			results = null;
			clearSelection();
		} catch (e) {
			if (mine === request) fail(e);
		} finally {
			if (mine === request) loading = false;
		}
	}

	/** Enter in search: subfolders too (from the current folder). */
	async function searchDeep(event: SubmitEvent) {
		event.preventDefault();
		const query = filter.trim();
		if (query.length < 2) return;
		const mine = ++request;
		loading = true;
		searching = true;
		try {
			const found = await api.search(rootId, path, query);
			if (mine !== request) return;
			results = { ...found, query };
		} catch (e) {
			if (mine === request) fail(e);
		} finally {
			if (mine === request) {
				loading = false;
				searching = false;
			}
		}
	}

	function clearSearch() {
		results = null;
		filter = '';
		clearSelection();
	}

	function clearSelection() {
		selected.clear();
		anchor = -1;
	}

	/** Click on the checkbox; with Shift it sets the whole range from the last click. */
	function toggle(index: number, event: MouseEvent) {
		const on = !selected.has(shown[index].path);
		const [from, to] = event.shiftKey && anchor >= 0 ? [Math.min(anchor, index), Math.max(anchor, index)] : [index, index];
		for (const e of shown.slice(from, to + 1)) {
			if (on) selected.add(e.path);
			else selected.delete(e.path);
		}
		anchor = index;
	}

	function toggleAll() {
		if (allSelected) clearSelection();
		else for (const e of shown) selected.add(e.path);
	}

	/** Summary of a bulk operation: what passed, what runs in the background and the first error. */
	async function report(result: ManyResult, doneKey: 'deletedMany' | 'movedMany', runningKey: 'movingMany' | 'copyingMany' | 'extractingMany' = 'movingMany') {
		if (result.done.length > 0) kinovna.toast(t(doneKey, { count: String(result.done.length) }), 'success');
		if (result.operations.length > 0) {
			kinovna.toast(t(runningKey, { count: String(result.operations.length) }));
			operations = await api.operations();
		}
		if (result.failed.length > 0) {
			const first = result.failed[0];
			kinovna.toast(t('manyFailed', { count: String(result.failed.length), error: `${baseName(first.path)}: ${first.error}` }), 'error');
		}
		clearSelection();
		await refresh();
	}

	async function removeSelected() {
		const paths = [...selected];
		const ok = await kinovna.confirm({
			title: t('deleteMany', { count: String(paths.length) }),
			message: t('deleteManyMessage'),
			confirm: t('delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await report(await api.removeMany(rootId, paths), 'deletedMany');
		} catch (e) {
			fail(e);
		}
	}

	function openExtract(paths: string[]) {
		extracting = paths;
		extractOpen = true;
	}

	async function extract(intoFolder: boolean, password: string) {
		try {
			await report(await api.extractMany(rootId, extracting, intoFolder, password), 'movedMany', 'extractingMany');
		} catch (e) {
			fail(e);
			throw e;
		}
	}

	function openMove(paths: string[], mode: 'move' | 'copy' = 'move') {
		moving = paths;
		transfer = mode;
		moveOpen = true;
	}

	async function download(entry: FileEntry) {
		try {
			kinovna.download((await api.downloadLink(rootId, entry.path)).url);
		} catch (e) {
			fail(e);
		}
	}

	// upload: Kinovna sends the data (it continues after leaving the page), the plugin only opens it
	let fileInput = $state<HTMLInputElement | null>(null);
	let foldersOpen = $state(false);
	let dragging = $state(false);

	async function upload(items: UploadItem[]) {
		if (items.length === 0 || !editable) return;
		try {
			await api.upload(rootId, path, items);
			kinovna.toast(t('uploadQueued', { count: String(items.length) }));
		} catch (e) {
			fail(e);
		}
	}

	function picked(event: Event & { currentTarget: HTMLInputElement }) {
		void upload(fromInput(event.currentTarget.files));
		event.currentTarget.value = '';
	}

	function ondragover(event: DragEvent) {
		if (!editable || !hasFiles(event)) return;
		event.preventDefault();
		dragging = true;
	}

	function ondragleave(event: DragEvent & { currentTarget: HTMLElement }) {
		if (!event.currentTarget.contains(event.relatedTarget as Node | null)) dragging = false;
	}

	async function ondrop(event: DragEvent) {
		if (!editable || !hasFiles(event)) return;
		event.preventDefault();
		dragging = false;
		await upload(await fromDrop(event.dataTransfer));
	}

	/** Finished uploads in the open storage: refreshes the listing (once per batch). */
	let refreshTimer: ReturnType<typeof setTimeout> | undefined;
	function watchUploads(_node: HTMLElement) {
		const stop = kinovna.onUpload((event) => {
			if (event.state === 'failed') kinovna.toast(t('uploadFailed', { name: event.name, error: event.error ?? '' }), 'error');
			if (event.state !== 'done' || event.params.root_id !== rootId) return;
			clearTimeout(refreshTimer);
			refreshTimer = setTimeout(() => {
				if (!loading && !results) void refresh();
			}, 700);
		});
		return () => {
			stop();
			clearTimeout(refreshTimer);
		};
	}

	const refresh = () => open(rootId, path);

	/** Highlighted file (opened from Kinovna or entered as a full path). */
	let highlighted = $state<string | null>(null);

	/** File or folder in storage: a folder is opened, for a file its folder is opened and the file highlighted. */
	async function reveal(root: string, path: string) {
		let dir = path;
		highlighted = null;
		if (path) {
			try {
				const entry = await api.stat(root, path);
				if (!entry.dir) {
					dir = parentOf(path);
					highlighted = path;
				}
			} catch (e) {
				fail(e);
				return;
			}
		}
		await open(root, dir);
	}

	/** Entered path: full from the server (recognizes the storage), otherwise in the current storage. */
	async function goTo(raw: string) {
		const found = rootOfPath(raw, roots);
		if (found) await reveal(found.root.id, found.path);
		else await reveal(rootId, normalizePath(raw));
	}

	/** The highlighted row is scrolled into view. */
	function scrollIntoView(row: HTMLElement) {
		row.scrollIntoView({ block: 'center' });
	}

	/** Storages and the first of them after connecting; Kinovna may pass `?root=…&path=…` (a file). */
	function init(_node: HTMLElement) {
		void (async () => {
			try {
				roots = await api.roots();
				const params = new URLSearchParams(window.location.search);
				const linked = roots.find((r) => r.id === params.get('root'));
				if (linked) await reveal(linked.id, normalizePath(params.get('path') ?? ''));
				else if (roots[0]) await open(roots[0].id, '');
				else loading = false;
				operations = await api.operations();
			} catch (e) {
				loading = false;
				fail(e);
			}
		})();
	}

	const OPERATION_TEXTS = {
		move: ['moved', 'moveFailed'],
		copy: ['copied', 'copyFailed'],
		extract: ['extracted', 'extractFailed']
	} as const;

	const active = (state: Operation['state'] | undefined) => state === 'queued' || state === 'running';

	/** State of background operations: while any is running or waiting, it polls every second. */
	function watchOperations(_node: HTMLElement) {
		const timer = setInterval(async () => {
			const before = new Map(operations.map((o) => [o.id, o.state]));
			try {
				operations = await api.operations();
			} catch {
				return;
			}
			let changed = false;
			for (const op of operations) {
				if (!active(before.get(op.id)) || active(op.state)) continue;
				changed = true;
				const name = baseName(op.from.path);
				const [doneKey, failedKey] = OPERATION_TEXTS[op.kind];
				if (op.state === 'done') kinovna.toast(t(doneKey, { name }), 'success');
				else kinovna.toast(t(failedKey, { name, error: op.error ?? '' }), 'error');
			}
			if (changed) await refresh();
		}, 1000);
		return () => clearInterval(timer);
	}

	async function createFolder(name: string) {
		try {
			await api.mkdir(rootId, joinPath(path, name));
			kinovna.toast(t('created', { name }), 'success');
			await refresh();
		} catch (e) {
			fail(e);
			throw e;
		}
	}

	async function rename(name: string) {
		if (!renaming) return;
		try {
			await api.move({ root_id: rootId, path: renaming.path }, { root_id: rootId, path: joinPath(parentOf(renaming.path), name) });
			kinovna.toast(t('renamed', { name }), 'success');
			await refresh();
		} catch (e) {
			fail(e);
			throw e;
		}
	}

	async function move(folder: FileTarget) {
		try {
			if (transfer === 'copy') await report(await api.copyMany(rootId, moving, folder, t('copySuffix')), 'movedMany', 'copyingMany');
			else await report(await api.moveMany(rootId, moving, folder), 'movedMany');
		} catch (e) {
			fail(e);
			throw e;
		}
	}

	function openRelease(paths: string[]) {
		if (paths.length === 0) {
			kinovna.toast(t('releaseNone'), 'error');
			return;
		}
		releasing = paths;
		releaseOpen = true;
	}

	async function releaseDone(renamed: number, failed: { path: string; error: string }[]) {
		if (renamed > 0) kinovna.toast(t('releaseRenamed', { count: String(renamed) }), 'success');
		if (failed.length > 0) {
			const first = failed[0];
			kinovna.toast(t('manyFailed', { count: String(failed.length), error: `${baseName(first.path)}: ${first.error}` }), 'error');
		}
		clearSelection();
		await refresh();
	}

	/** Add wizard in Kinovna: search prefilled from the name, then file (folder) analysis. */
	function addToLibrary(entry: FileEntry) {
		const query = new URLSearchParams({ root: rootId, path: entry.path });
		kinovna.navigate(`/admin/add?${query}`);
	}

	async function remove(entry: FileEntry) {
		const ok = await kinovna.confirm({
			title: t('deleteTitle', { name: entry.name }),
			message: entry.library
				? t('deleteLibraryFile', { title: entry.library.title })
				: entry.dir
					? t('deleteFolder')
					: t('deleteFile'),
			confirm: t('delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await api.remove(rootId, entry.path, entry.dir);
			kinovna.toast(t('deleted', { name: entry.name }), 'success');
			await refresh();
		} catch (e) {
			fail(e);
		}
	}
</script>

<div class="flex h-full" {@attach init} {@attach watchUploads}>
	<aside class="flex w-56 shrink-0 flex-col gap-1 border-r border-line p-3">
		<p class="px-2 pb-1 text-xs font-semibold tracking-wider text-faint uppercase">{t('roots')}</p>
		{#each roots as r (r.id)}
			<button
				class={[
					'flex items-center gap-2 rounded-lg px-2 py-2 text-left text-sm transition-colors',
					r.id === rootId ? 'bg-accent/12 text-accent' : 'text-muted hover:bg-surface-2 hover:text-text'
				]}
				onclick={() => open(r.id, '')}
			>
				<HardDrive size={16} class="shrink-0" />
				<span class="min-w-0 flex-1 truncate">{r.name}</span>
				{#if !r.writable}<Lock size={12} class="shrink-0 text-faint" aria-label={t('readOnly')} />{/if}
			</button>
		{:else}
			{#if !loading}<p class="px-2 text-sm text-faint">{t('noRoots')}</p>{/if}
		{/each}
	</aside>

	<section class="flex min-w-0 flex-1 flex-col">
		<header class="flex flex-wrap items-center gap-2 border-b border-line px-4 py-3">
			<Button variant="ghost" size="sm" disabled={!path} onclick={() => open(rootId, parentOf(path))} aria-label={t('up')}>
				<ArrowUp size={16} />
			</Button>
			<PathBar {t} rootName={root?.name ?? ''} {path} onopen={goTo} />
			<form class="relative" onsubmit={searchDeep}>
				<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint" />
				<input
					type="search"
					bind:value={filter}
					placeholder={t('searchPlaceholder')}
					aria-label={t('search')}
					title={t('searchHint')}
					class="w-56 rounded-lg border border-line bg-bg py-1.5 pr-2 pl-8 text-sm text-text outline-none focus:border-accent"
				/>
			</form>
			{#if editable}
				<Button size="sm" onclick={() => (newFolderOpen = true)}><FolderPlus size={16} />{t('newFolder')}</Button>
				<Button size="sm" onclick={() => fileInput?.click()}><Upload size={16} />{t('uploadFiles')}</Button>
				<Button size="sm" variant="ghost" onclick={() => (foldersOpen = true)}><FolderUp size={16} />{t('uploadFolder')}</Button>
				<input bind:this={fileInput} type="file" multiple hidden onchange={picked} />
			{/if}
			<Button variant="ghost" size="sm" onclick={refresh} aria-label={t('refresh')}>
				<RefreshCw size={16} class={[loading && 'animate-spin']} />
			</Button>
		</header>

		{#if root && !root.writable && canWrite}
			<p class="flex items-center gap-2 border-b border-line bg-surface px-4 py-2 text-xs text-muted">
				<Lock size={14} />{t('readOnlyHint')}
			</p>
		{/if}

		{#if running.length > 0 || queued > 0}
			<div class="border-b border-line bg-surface px-4 py-2 text-xs text-muted" {@attach watchOperations}>
				<span class="font-semibold text-text">{t('operations')}:</span>
				{#each running as op (op.id)}<span class="ml-2 inline-flex items-center gap-1">{#if op.kind === 'copy'}<Copy size={12} class="text-accent" />{:else if op.kind === 'extract'}<PackageOpen size={12} class="text-accent" />{:else}<RefreshCw size={12} class="animate-spin" />{/if}{baseName(op.from.path)}{#if op.progress !== null}<span class="tabular-nums text-faint">{Math.round(op.progress * 100)} %</span>{/if}</span>{/each}
				{#if queued > 0}<span class="ml-2 inline-flex items-center gap-1 text-faint"><Clock size={12} />{t('queued', { count: String(queued) })}</span>{/if}
			</div>
		{/if}

		{#if selected.size > 0}
			<div class="flex flex-wrap items-center gap-2 border-b border-line bg-accent/8 px-4 py-2 text-sm">
				<span class="font-medium text-text">{t('selected', { count: String(selected.size) })}</span>
				<Button size="sm" onclick={() => openMove([...selected])}><FolderInput size={14} />{t('move')}</Button>
				<Button size="sm" onclick={() => openMove([...selected], 'copy')}><Copy size={14} />{t('copy')}</Button>
				{#if selectedArchives.length > 0}
					<Button size="sm" onclick={() => openExtract(selectedArchives)}><PackageOpen size={14} />{t('extract')} ({selectedArchives.length})</Button>
				{/if}
				{#if selectedVideos.length > 0}
					<Button size="sm" onclick={() => openRelease(selectedVideos)}><WandSparkles size={14} />{t('releaseRename')} ({selectedVideos.length})</Button>
				{/if}
				<Button size="sm" variant="danger" onclick={removeSelected}><Trash2 size={14} />{t('delete')}</Button>
				<Button size="sm" variant="ghost" class="ml-auto" onclick={clearSelection}><X size={14} />{t('clearSelection')}</Button>
			</div>
		{/if}

		{#if results}
			<div class="flex items-center gap-3 border-b border-line bg-surface px-4 py-2 text-xs text-muted">
				<Search size={14} class="text-accent" />
				<span>{t(results.truncated ? 'searchFoundLimited' : 'searchFound', { count: String(results.entries.length), query: results.query })}</span>
				<button class="ml-auto text-accent hover:underline" onclick={clearSearch}>{t('searchClose')}</button>
			</div>
		{/if}

		<div class="relative min-h-0 flex-1 overflow-y-auto" aria-busy={loading} role="region" {ondragover} {ondragleave} {ondrop}>
			{#if dragging}
				<div class="pointer-events-none absolute inset-2 z-20 flex items-center justify-center rounded-2xl border-2 border-dashed border-accent bg-accent/10">
					<p class="flex items-center gap-2 rounded-full bg-surface px-4 py-2 text-sm font-medium text-accent shadow-xl"><Upload size={16} />{t('dropHere')}</p>
				</div>
			{/if}
			{#if loading}
				<!-- loading a large folder: show that work is in progress, and old items cannot be opened by mistake -->
				<div class="absolute inset-0 z-10 flex items-start justify-center bg-bg/60 pt-24 backdrop-blur-[1px]">
					<div class="flex items-center gap-2 rounded-full border border-line bg-surface px-4 py-2 text-sm text-muted shadow-xl">
						<LoaderCircle size={16} class="animate-spin text-accent" />{searching ? t('searching') : t('loading')}
					</div>
				</div>
			{/if}
			<table class="w-full text-sm">
				<thead class="sticky top-0 bg-bg text-left text-xs text-faint">
					<tr>
						{#if editable}
							<th class="w-10 py-2 pl-4">
								<input type="checkbox" class="accent-accent" checked={allSelected} disabled={shown.length === 0} aria-label={t('selectAll')} onclick={toggleAll} />
							</th>
						{/if}
						<th class="w-full px-4 py-2 font-medium">{t('name')}</th>
						<th class="w-28 px-4 py-2 text-right font-medium">{t('size')}</th>
						<th class="w-44 px-4 py-2 font-medium">{t('modified')}</th>
						<th class="px-4 py-2"></th>
					</tr>
				</thead>
				<tbody>
					{#each shown as entry, index (entry.path)}
						<tr
							class={[
								'group border-t border-line/60',
								entry.path === highlighted && 'bg-accent/15 outline outline-1 -outline-offset-1 outline-accent',
								selected.has(entry.path) ? 'bg-accent/8' : 'hover:bg-surface'
							]}
							{@attach (row) => {
								if (entry.path === highlighted) scrollIntoView(row);
							}}
						>
							{#if editable}
								<td class="py-2 pl-4">
									<input type="checkbox" class="accent-accent" checked={selected.has(entry.path)} aria-label={t('select')} onclick={(e) => toggle(index, e)} />
								</td>
							{/if}
							<td class="w-full max-w-0 px-4 py-2">
								<div class="flex min-w-0 items-center gap-2">
									{#if entry.dir}
										<button class="flex min-w-0 items-center gap-2 text-left hover:text-accent" disabled={loading} onclick={() => open(rootId, entry.path)}>
											<Folder size={18} class="shrink-0 text-accent" /><span class="truncate">{entry.name}</span>
										</button>
									{:else}
										{@const kind = previewKind(entry.name)}
										<button class="flex min-w-0 items-center gap-2 text-left hover:text-accent" title={t('preview')} onclick={() => preview(entry)}>
											{#if kind === 'media'}<FileVideo size={18} class="shrink-0 text-info" />
											{:else if kind === 'image'}<FileImage size={18} class="shrink-0 text-success" />
											{:else if kind === 'text'}<FileText size={18} class="shrink-0 text-muted" />
											{:else}<File size={18} class="shrink-0 text-faint" />{/if}
											<span class="truncate">{entry.name}</span>
										</button>
									{/if}
									{#if results && parentOf(entry.path) !== path}
								<!-- hit in a subfolder: where it lives (click opens the folder) -->
										<button class="min-w-0 truncate text-xs text-faint hover:text-accent" onclick={() => open(rootId, parentOf(entry.path))}>
											{parentOf(entry.path) || '/'}
										</button>
									{/if}
									{#if entry.library}
										<button
											class="ml-1 inline-flex shrink-0 items-center gap-1 rounded-md bg-success/15 px-1.5 py-0.5 text-xs text-success hover:bg-success/25"
											title={t('openTitle')}
											onclick={() => entry.library && kinovna.navigate(`/items/${entry.library.item_id}`)}
										>
											<Clapperboard size={12} />{entry.library.title}
										</button>
									{/if}
								</div>
							</td>
							<td class="px-4 py-2 text-right whitespace-nowrap text-muted tabular-nums">{formatSize(entry.size)}</td>
							<td class="px-4 py-2 whitespace-nowrap text-muted tabular-nums">{entry.modified ? dateFormat.format(new Date(entry.modified)) : ''}</td>
							<td class="px-4 py-2">
								<div class="flex justify-end gap-0.5 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
									{#if !entry.dir}
										<Button variant="ghost" size="sm" title={t('preview')} onclick={() => preview(entry)}><Eye size={14} /></Button>
										<Button variant="ghost" size="sm" title={t('download')} onclick={() => download(entry)}><Download size={14} /></Button>
									{/if}
									{#if canEditTracks && !entry.dir && VIDEO.test(entry.name)}
										<Button variant="ghost" size="sm" title={t('editTracks')} onclick={() => kinovna.navigate(mediaEditHref(rootId, entry.path))}><SlidersHorizontal size={14} /></Button>
									{/if}
									{#if canAdd && !entry.library && (entry.dir || VIDEO.test(entry.name))}
										<Button variant="ghost" size="sm" title={t('addToLibrary')} onclick={() => addToLibrary(entry)}><ListPlus size={14} class="text-accent" /></Button>
									{/if}
									{#if canWrite}
								<!-- copying works from read-only storage too (the target must be writable) -->
										<Button variant="ghost" size="sm" title={t('copy')} onclick={() => openMove([entry.path], 'copy')}><Copy size={14} /></Button>
									{/if}
									{#if editable}
										<Button variant="ghost" size="sm" title={t('rename')} onclick={() => ((renaming = entry), (renameOpen = true))}><Pencil size={14} /></Button>
										{#if !entry.dir && isArchive(entry.name)}
											<Button variant="ghost" size="sm" title={t('extract')} onclick={() => openExtract([entry.path])}><PackageOpen size={14} class="text-accent" /></Button>
										{/if}
										{#if !entry.dir && VIDEO.test(entry.name)}
											<Button variant="ghost" size="sm" title={t('releaseRename')} onclick={() => openRelease([entry.path])}><WandSparkles size={14} class="text-accent" /></Button>
										{/if}
										<Button variant="ghost" size="sm" title={t('move')} onclick={() => openMove([entry.path])}><FolderInput size={14} /></Button>
										{#if !entry.library || canRemoveLibrary}
											<Button variant="ghost" size="sm" title={t('delete')} onclick={() => remove(entry)}><Trash2 size={14} class="text-danger" /></Button>
										{/if}
									{/if}
								</div>
							</td>
						</tr>
					{:else}
						<tr>
							<td colspan={editable ? 5 : 4} class="px-4 py-12 text-center text-faint">
								{loading ? t('loading') : filter.trim() || results ? t('noMatches') : t('empty')}
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	</section>
</div>

<NameDialog {t} title={t('newFolder')} label={t('folderName')} submitLabel={t('create')} bind:open={newFolderOpen} onsubmit={createFolder} />
<UploadFoldersDialog {t} lang={kinovna.context.lang} bind:open={foldersOpen} onsubmit={upload} />
{#if renaming}
	<NameDialog {t} title={t('rename')} label={t('newName')} submitLabel={t('save')} initial={renaming.name} bind:open={renameOpen} onsubmit={rename} />
{/if}
{#if previewing}
	{#key previewing.path}
		<Preview {kinovna} {api} {t} {rootId} entry={previewing} {editable} bind:open={previewOpen} onsaved={refresh} />
	{/key}
{/if}
{#if releasing.length > 0}
	{#key releasing}
		<ReleaseDialog {t} {api} {rootId} paths={releasing} bind:open={releaseOpen} ondone={releaseDone} />
	{/key}
{/if}
{#if extracting.length > 0}
	{#key extracting}
		<ExtractDialog {t} {api} paths={extracting} bind:open={extractOpen} onsubmit={extract} onerror={fail} />
	{/key}
{/if}
{#if moving.length > 0}
	{#key moving}
		<MoveDialog {t} {api} {roots} sources={moving.map((path) => ({ root_id: rootId, path }))} mode={transfer} bind:open={moveOpen} onsubmit={move} />
	{/key}
{/if}
