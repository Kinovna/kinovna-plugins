<script lang="ts">
	import { File, Folder, FolderPlus, FolderTree, Upload } from '@lucide/svelte';
	import { SvelteMap, SvelteSet } from 'svelte/reactivity';
	import type { UploadItem } from '../api';
	import { formatSize } from '../preview';
	import type { Translate } from '../texts';
	import { fromDrop, fromInput, groupByTop, hasFiles, stripTop } from '../upload';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';

	/**
	 * Upload of several folders at once. The system picker takes only one folder, so either a parent
	 * folder is picked once and its subfolders are ticked here, or folders are dropped / added one by one.
	 */
	let {
		t,
		lang,
		open = $bindable(false),
		onsubmit
	}: {
		t: Translate;
		lang: string;
		open?: boolean;
		onsubmit: (items: UploadItem[]) => Promise<void>;
	} = $props();

	/** Top-level name → its files (adding the same name again replaces it). */
	const offered = new SvelteMap<string, UploadItem[]>();
	const checked = new SvelteSet<string>();
	let items = $derived([...offered].flatMap(([name, files]) => (checked.has(name) ? files : [])));
	let allChecked = $derived(offered.size > 0 && checked.size === offered.size);
	let folderInput = $state<HTMLInputElement | null>(null);
	let parentInput = $state<HTMLInputElement | null>(null);
	let dragging = $state(false);
	/** A large dropped folder takes a while to read. */
	let reading = $state(false);

	/** Folders added as a whole are ticked; subfolders of a parent wait for the user's choice. */
	function add(added: UploadItem[], tick: boolean) {
		for (const [name, files] of groupByTop(added)) {
			offered.set(name, files);
			if (tick) checked.add(name);
			else checked.delete(name);
		}
	}

	function picked(event: Event & { currentTarget: HTMLInputElement }, parent: boolean) {
		const files = fromInput(event.currentTarget.files);
		add(parent ? stripTop(files) : files, !parent);
		event.currentTarget.value = '';
	}

	function toggle(name: string) {
		if (!checked.delete(name)) checked.add(name);
	}

	function toggleAll() {
		if (allChecked) checked.clear();
		else for (const name of offered.keys()) checked.add(name);
	}

	function ondragover(event: DragEvent) {
		if (!hasFiles(event)) return;
		event.preventDefault();
		dragging = true;
	}

	async function ondrop(event: DragEvent) {
		if (!hasFiles(event)) return;
		event.preventDefault();
		dragging = false;
		reading = true;
		try {
			add(await fromDrop(event.dataTransfer), true);
		} finally {
			reading = false;
		}
	}

	async function submit() {
		const all = items;
		open = false;
		offered.clear();
		checked.clear();
		await onsubmit(all);
	}

	const total = (files: UploadItem[]) => formatSize(files.reduce((sum, i) => sum + i.file.size, 0), lang);
	/** A loose file of a parent folder has no folder in its path. */
	const isFile = (name: string, files: UploadItem[]) => files.length === 1 && files[0].path === name;
</script>

<Modal title={t('uploadFolder')} bind:open closeLabel={t('cancel')}>
	<div
		class={['flex flex-col gap-3 rounded-xl border-2 border-dashed p-3', dragging ? 'border-accent bg-accent/10' : 'border-line']}
		role="region"
		{ondragover}
		ondragleave={(e) => {
			if (!e.currentTarget.contains(e.relatedTarget as Node | null)) dragging = false;
		}}
		{ondrop}
	>
		<p class="text-sm text-muted">{reading ? t('loading') : t('uploadFoldersHint')}</p>
		<div class="flex flex-wrap gap-2">
			<Button size="sm" onclick={() => parentInput?.click()}><FolderTree size={14} />{t('pickFromParent')}</Button>
			<Button size="sm" variant="ghost" onclick={() => folderInput?.click()}><FolderPlus size={14} />{t('addFolder')}</Button>
		</div>
		{#if offered.size > 0}
			<label class="flex items-center gap-2 px-3 text-xs text-muted">
				<input type="checkbox" class="accent-accent" checked={allChecked} onchange={toggleAll} />{t('selectAll')}
				<span class="ml-auto">{t('selected', { count: String(checked.size) })}</span>
			</label>
			<ul class="max-h-64 overflow-y-auto rounded-lg border border-line">
				{#each offered as [name, files] (name)}
					<li>
						<label class="flex min-w-0 cursor-pointer items-center gap-2 px-3 py-1.5 text-sm hover:bg-surface-2">
							<input type="checkbox" class="accent-accent" checked={checked.has(name)} onchange={() => toggle(name)} />
							{#if isFile(name, files)}
								<File size={16} class="shrink-0 text-faint" /><span class="truncate">{name}</span>
								<span class="ml-auto shrink-0 text-xs text-faint tabular-nums">{total(files)}</span>
							{:else}
								<Folder size={16} class="shrink-0 text-accent" /><span class="truncate">{name}</span>
								<span class="ml-auto shrink-0 text-xs text-faint tabular-nums">{t('folderFiles', { count: String(files.length) })} · {total(files)}</span>
							{/if}
						</label>
					</li>
				{/each}
			</ul>
		{/if}
		<input bind:this={parentInput} type="file" webkitdirectory hidden onchange={(e) => picked(e, true)} />
		<input bind:this={folderInput} type="file" webkitdirectory hidden onchange={(e) => picked(e, false)} />
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" disabled={items.length === 0 || reading} onclick={submit}><Upload size={14} />{t('upload')}</Button>
	{/snippet}
</Modal>
