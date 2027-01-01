<script lang="ts">
	import { Folder, FolderPlus, Upload, X } from '@lucide/svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import type { UploadItem } from '../api';
	import { formatSize } from '../preview';
	import type { Translate } from '../texts';
	import { fromDrop, fromInput, groupByTop, hasFiles } from '../upload';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';

	/**
	 * Upload of several folders at once: the system picker takes only one folder, so they are collected
	 * here (added one by one or dropped together) and sent in one go.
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
	const chosen = new SvelteMap<string, UploadItem[]>();
	let items = $derived([...chosen.values()].flat());
	let input = $state<HTMLInputElement | null>(null);
	let dragging = $state(false);
	/** A large dropped folder takes a while to read. */
	let reading = $state(false);

	function add(added: UploadItem[]) {
		for (const [name, files] of groupByTop(added)) chosen.set(name, files);
	}

	function picked(event: Event & { currentTarget: HTMLInputElement }) {
		add(fromInput(event.currentTarget.files));
		event.currentTarget.value = '';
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
			add(await fromDrop(event.dataTransfer));
		} finally {
			reading = false;
		}
	}

	async function submit() {
		const all = items;
		open = false;
		chosen.clear();
		await onsubmit(all);
	}

	const total = (files: UploadItem[]) => formatSize(files.reduce((sum, i) => sum + i.file.size, 0), lang);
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
		{#if chosen.size > 0}
			<ul class="max-h-64 overflow-y-auto rounded-lg border border-line">
				{#each chosen as [name, files] (name)}
					<li class="flex min-w-0 items-center gap-2 px-3 py-1.5 text-sm">
						<Folder size={16} class="shrink-0 text-accent" /><span class="truncate">{name}</span>
						<span class="ml-auto shrink-0 text-xs text-faint tabular-nums">{t('folderFiles', { count: String(files.length) })} · {total(files)}</span>
						<Button variant="ghost" size="sm" aria-label={t('removeFromList', { name })} onclick={() => chosen.delete(name)}><X size={14} /></Button>
					</li>
				{/each}
			</ul>
		{/if}
		<div class="self-start">
			<Button size="sm" onclick={() => input?.click()}><FolderPlus size={14} />{t('addFolder')}</Button>
		</div>
		<input bind:this={input} type="file" webkitdirectory hidden onchange={picked} />
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" disabled={items.length === 0 || reading} onclick={submit}><Upload size={14} />{t('upload')}</Button>
	{/snippet}
</Modal>
