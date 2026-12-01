<script lang="ts">
	import { CheckCheck, ChevronDown, Columns3, Copy, ExternalLink, Eye, EyeOff, Film, FolderOpen, GitMerge, Info, LoaderCircle, NotebookPen, Trash2, TriangleAlert, Tv } from '@lucide/svelte';
	import { formatSize } from '@kinovna/plugin-ui/format';
	import { untrack } from 'svelte';
	import type { StorageRoot } from '@kinovna/plugin-ui/files';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { filesPerRoot, type FileRef, type Group, type Part, type PartFile } from '../api';
	import type { Translate } from '../texts';
	import type { CompareFile } from './CompareDialog.svelte';

	/** Title on several storages: selection into a batch, target storage, parts and their files. */
	let {
		t,
		group,
		roots,
		target = $bindable(),
		selected = $bindable(false),
		ignored,
		busy,
		canMerge,
		onmerge,
		onignore,
		onopen,
		ondismiss,
		ondeletefolder,
		lang,
		loadSizes,
		onmedia,
		oncompare,
		space,
		ondeleteduplicate,
		ondeletefile,
		notes = 0
	}: {
		t: Translate;
		group: Group;
		roots: Map<string, StorageRoot>;
		target: string;
		selected?: boolean;
		ignored: boolean;
		/** The title is in the queue or is being merged right now. */
		busy: boolean;
		canMerge: boolean;
		onmerge: () => void;
		onignore: () => void;
		/** Opens the path in Files. */
		onopen: (rootId: string, path: string) => void;
		/** Manual "done": remove from the list. */
		ondismiss: () => void;
		/** Delete the part's own folder with its contents. */
		ondeletefolder: (part: Part) => void;
		lang: string;
		/** File sizes in the same order (`null` = missing). */
		loadSizes: (files: { root_id: string; path: string }[]) => Promise<(number | null)[]>;
		/** Media analysis of the file. */
		onmedia: (rootId: string, path: string, size: number | null) => void;
		/** Comparison of the metadata of all copies in a table. */
		oncompare: (files: CompareFile[]) => void;
		/** Free space of the storages (bytes). */
		space: Record<string, number | null>;
		/** Delete the equally sized copy `file`, keep `keep`. */
		ondeleteduplicate: (file: FileRef, keep: FileRef) => Promise<void>;
		/** Delete one file (after confirmation). */
		ondeletefile: (file: FileRef) => Promise<void>;
		/** Unresolved notes for the title. */
		notes?: number;
	} = $props();

	/** The copy being deleted right now (`file_id`). */
	let deleting = $state<string | null>(null);

	let open = $state(false);
	let counts = $derived(filesPerRoot(group));
	let rootIds = $derived([...counts.keys()]);

	/** Sizes by `file_id` (loaded on the first expansion). */
	let sizes = $state.raw<Map<string, number | null> | null>(null);

	function fetchSizes(_node: HTMLElement) {
		untrack(() => {
			if (sizes) return;
			const files = group.parts.flatMap((part) => part.files.map((file) => ({ part, file })));
			loadSizes(files.map(({ part, file }) => ({ root_id: part.root_id, path: file.rel_path }))).then(
				(list) => (sizes = new Map(files.map(({ file }, i) => [file.file_id, list[i] ?? null]))),
				() => (sizes = new Map())
			);
		});
	}

	function partSize(part: Part): number | null {
		if (!sizes) return null;
		let total = 0;
		for (const file of part.files) total += sizes.get(file.file_id) ?? 0;
		return total;
	}

	interface Twin {
		part: Part;
		file: PartFile;
	}

	/** Copy of the same episode with the same size in another folder (most likely the same file). */
	function twins(part: Part, file: PartFile): Twin[] {
		const size = sizes?.get(file.file_id);
		if (!size) return [];
		return group.parts.flatMap((other) =>
			other.root_id === part.root_id && other.folder === part.folder
				? []
				: other.files
						.filter((f) => sizes?.get(f.file_id) === size && f.season === file.season && f.episode === file.episode)
						.map((f) => ({ part: other, file: f }))
		);
	}

	/** Storage names of the copies (without repeats). */
	function rootNames(copies: Twin[]): string[] {
		const names: string[] = [];
		for (const c of copies) {
			const name = rootName(c.part.root_id);
			if (!names.includes(name)) names.push(name);
		}
		return names;
	}

	function free(rootId: string): number {
		return space[rootId] ?? Number.POSITIVE_INFINITY;
	}

	/** Deletion order: less free space first, copies on the target last, then by id. */
	function before(a: Twin, b: Twin): boolean {
		const fa = free(a.part.root_id);
		const fb = free(b.part.root_id);
		if (fa !== fb) return fa < fb;
		const ta = a.part.root_id === target ? 1 : 0;
		const tb = b.part.root_id === target ? 1 : 0;
		if (ta !== tb) return ta < tb;
		return a.file.file_id < b.file.file_id;
	}

	/** The copy to keep if exactly `file` is to be deleted (it is on the disk with the least space); otherwise `null`. */
	function keepFor(part: Part, file: PartFile, others: Twin[]): Twin | null {
		if (others.length === 0) return null;
		const self = { part, file };
		if (!others.every((o) => before(self, o))) return null;
		return others.reduce((best, o) => (free(o.part.root_id) > free(best.part.root_id) ? o : best));
	}

	async function deleteCopy(part: Part, file: PartFile, keep: Twin) {
		deleting = file.file_id;
		try {
			await ondeleteduplicate({ root_id: part.root_id, path: file.rel_path }, { root_id: keep.part.root_id, path: keep.file.rel_path });
		} finally {
			deleting = null;
		}
	}

	async function deleteFile(part: Part, file: PartFile) {
		deleting = file.file_id;
		try {
			await ondeletefile({ root_id: part.root_id, path: file.rel_path });
		} finally {
			deleting = null;
		}
	}

	function rootName(id: string) {
		return roots.get(id)?.name ?? '?';
	}

	/** All files of the title to compare (a series episode as `S01E02`). */
	function compareFiles(): CompareFile[] {
		return group.parts.flatMap((part) =>
			part.files.map((file) => ({
				rootId: part.root_id,
				root: rootName(part.root_id),
				path: file.rel_path,
				size: sizes?.get(file.file_id) ?? file.size ?? null,
				episode:
					file.season !== null && file.episode !== null
						? t('episode', { season: String(file.season).padStart(2, '0'), episode: String(file.episode).padStart(2, '0') })
						: ''
			}))
		);
	}

	function fileLabel(file: PartFile) {
		const name = file.rel_path.slice(file.rel_path.lastIndexOf('/') + 1);
		const episode = file.season !== null && file.episode !== null ? `${t('episode', { season: String(file.season).padStart(2, '0'), episode: String(file.episode).padStart(2, '0') })} · ` : '';
		return `${episode}${name}`;
	}
</script>

<li class={['rounded-xl border border-line bg-surface', ignored && 'opacity-60']}>
	<div class="flex flex-wrap items-center gap-3 px-3 py-2.5">
		<input type="checkbox" class="accent-accent" bind:checked={selected} disabled={busy || !canMerge} aria-label={group.title} />
		{#if group.kind === 'series'}<Tv size={16} class="shrink-0 text-info" />{:else}<Film size={16} class="shrink-0 text-accent" />{/if}
		<button class="flex min-w-0 flex-1 items-center gap-2 text-left" onclick={() => (open = !open)} aria-expanded={open}>
			<span class="truncate font-medium text-text">{group.title}</span>
			{#if group.year}<span class="shrink-0 text-sm text-muted">({group.year})</span>{/if}
			{#if notes}<span class="flex shrink-0 items-center gap-1 text-xs text-info" title={t('notesCount', { count: notes })}><NotebookPen size={13} />{notes}</span>{/if}
			{#if ignored}<span class="shrink-0 rounded bg-surface-3 px-1.5 py-0.5 text-[10px] text-muted uppercase">{t('hidden')}</span>{/if}
			<ChevronDown size={14} class={['shrink-0 text-faint transition-transform', open && 'rotate-180']} />
		</button>
		<div class="flex flex-wrap items-center gap-1.5 text-xs">
			{#each rootIds as id (id)}
				<span class={['rounded-md border px-2 py-0.5', id === target ? 'border-accent/50 bg-accent/10 text-accent' : 'border-line text-muted']}>
					{rootName(id)} · {counts.get(id)}
				</span>
			{/each}
			{#if group.unique_elsewhere > 0}<span class="rounded-md bg-danger/15 px-2 py-0.5 text-danger">{t('uniqueElsewhere', { count: group.unique_elsewhere })}</span>{/if}
			{#if group.duplicates > 0}<span class="rounded-md bg-surface-3 px-2 py-0.5 text-muted">{t('duplicates', { count: group.duplicates })}</span>{/if}
		</div>
		<label class="flex items-center gap-1.5 text-xs text-muted" title={t('targetHint')}>
			{t('target')}
			<select class="rounded-lg border border-line bg-bg px-2 py-1 text-sm text-text outline-none focus:border-accent" bind:value={target} disabled={busy || !canMerge}>
				{#each rootIds as id (id)}<option value={id}>{rootName(id)}</option>{/each}
			</select>
		</label>
		{#if canMerge}
			<Button size="sm" variant="primary" disabled={busy} onclick={onmerge}><GitMerge size={14} />{t('merge')}</Button>
			<Button size="sm" variant="ghost" class="text-success" title={t('dismiss')} aria-label={t('dismiss')} disabled={busy} onclick={ondismiss}><CheckCheck size={14} /></Button>
			<Button size="sm" variant="ghost" title={ignored ? t('unhide') : t('hide')} aria-label={ignored ? t('unhide') : t('hide')} onclick={onignore}>
				{#if ignored}<Eye size={14} />{:else}<EyeOff size={14} />{/if}
			</Button>
		{/if}
	</div>
	{#if open}
		<div class="flex flex-col gap-3 border-t border-line px-3 py-3" {@attach fetchSizes}>
			<div>
				<Button size="sm" variant="secondary" onclick={() => oncompare(compareFiles())}><Columns3 size={14} />{t('compare')}</Button>
			</div>
			{#each group.parts as part (`${part.root_id}/${part.folder}`)}
				<div>
					<p class="flex flex-wrap items-center gap-2 text-sm">
						<FolderOpen size={14} class={part.root_id === target ? 'text-accent' : 'text-muted'} />
						<span class="font-semibold text-text">{rootName(part.root_id)}</span>
						<span class="font-mono text-xs break-all text-muted">{part.folder || '/'}</span>
						<span class="text-xs text-faint">{t('files', { count: part.files.length })}{#if sizes} · {formatSize(partSize(part), lang)}{/if}</span>
						{#if !part.own_folder}
							<span class="flex items-center gap-1 text-xs text-accent"><TriangleAlert size={12} />{t('sharedFolder')}</span>
						{/if}
						<button class="flex items-center gap-1 text-xs text-accent hover:underline" onclick={() => onopen(part.root_id, part.folder)}>
							<ExternalLink size={12} />{t('openInFiles')}
						</button>
						{#if part.own_folder && canMerge}
							<button class="flex items-center gap-1 text-xs text-danger hover:underline disabled:opacity-50" disabled={busy} onclick={() => ondeletefolder(part)}>
								<Trash2 size={12} />{t('deleteFolder')}
							</button>
						{/if}
					</p>
					<ul class="mt-1 ml-6 flex flex-col gap-0.5">
						{#each part.files as file (file.file_id)}
							{@const size = sizes?.get(file.file_id)}
							{@const others = twins(part, file)}
							{@const same = rootNames(others)}
							{@const keep = canMerge && !busy ? keepFor(part, file, others) : null}
							<li class="flex min-w-0 items-center gap-2">
								<button class="min-w-0 truncate text-left font-mono text-xs text-faint hover:text-accent" title={`${t('openInFiles')}: ${file.rel_path}`} onclick={() => onopen(part.root_id, file.rel_path)}>
									{fileLabel(file)}{#if file.label}<span class="ml-2 text-muted">{file.label}</span>{/if}
								</button>
								{#if sizes}
									<span class="shrink-0 text-xs text-muted tabular-nums" title={size === null || size === undefined ? t('sizeUnknown') : undefined}>{size ? formatSize(size, lang) : '–'}</span>
								{/if}
								{#if same.length > 0}
									<span class="flex shrink-0 items-center gap-1 text-xs text-success" title={t('sameSize', { roots: same.join(', ') })}><Copy size={12} />{same.join(', ')}</span>
								{/if}
								{#if keep}
									<button
										class="flex shrink-0 items-center gap-1 rounded px-1 text-xs text-danger hover:underline disabled:opacity-50"
										title={t('deleteDuplicateHint', { keep: rootName(keep.part.root_id), root: rootName(part.root_id), free: formatSize(space[part.root_id] ?? null, lang) || '?' })}
										disabled={deleting !== null}
										onclick={() => deleteCopy(part, file, keep)}
									>
										{#if deleting === file.file_id}<LoaderCircle size={12} class="animate-spin" />{:else}<Trash2 size={12} />{/if}{t('deleteDuplicate')}
									</button>
								{/if}
								<button class="shrink-0 rounded p-0.5 text-faint hover:text-accent" title={t('mediaInfo')} aria-label={t('mediaInfo')} onclick={() => onmedia(part.root_id, file.rel_path, size ?? null)}>
									<Info size={13} />
								</button>
								{#if canMerge}
									<button
										class="shrink-0 rounded p-0.5 text-faint hover:text-danger disabled:opacity-50"
										title={t('deleteFile')}
										aria-label={t('deleteFile')}
										disabled={busy || deleting !== null}
										onclick={() => deleteFile(part, file)}
									>
										{#if deleting === file.file_id && !keep}<LoaderCircle size={13} class="animate-spin" />{:else}<Trash2 size={13} />{/if}
									</button>
								{/if}
							</li>
						{/each}
					</ul>
				</div>
			{/each}
		</div>
	{/if}
</li>
