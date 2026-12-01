<script lang="ts" module>
	/** File to compare (one copy of an episode). */
	export interface CompareFile {
		rootId: string;
		root: string;
		path: string;
		size: number | null;
		/** Series episode (`S01E02`), empty for a movie. */
		episode: string;
	}
</script>

<script lang="ts">
	import type { MediaInfo, MediaStream } from '@kinovna/plugin-ui/media';
	import { channelsLabel, formatBitrate, formatDuration, languageName } from '@kinovna/plugin-ui/media';
	import { formatSize } from '@kinovna/plugin-ui/format';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { CircleAlert, LoaderCircle, NotebookPen, Trash2 } from '@lucide/svelte';
	import { untrack, type Snippet } from 'svelte';
	import type { TextKey, Translate } from '../texts';

	/** Metadata of all copies of the title side by side in a table (per episode for a series), differences highlighted. */
	let {
		t,
		lang,
		title,
		files,
		open = $bindable(false),
		load,
		ondelete,
		onnote,
		notes
	}: {
		t: Translate;
		lang: string;
		title: string;
		files: CompareFile[];
		open?: boolean;
		load: (rootId: string, path: string) => Promise<MediaInfo>;
		/** Deleting a copy (after confirmation); `true` = deleted. Missing without permission. */
		ondelete?: (file: CompareFile) => Promise<boolean>;
		/** New note for the title (and the displayed episode). */
		onnote?: (episode: string) => void;
		/** Notes for the title above the table. */
		notes?: Snippet;
	} = $props();

	/** Deleted copies (they disappear from the table) and the one being deleted. */
	let removed = $state<string[]>([]);
	let deleting = $state<string | null>(null);

	async function remove(f: CompareFile) {
		if (!ondelete || deleting) return;
		deleting = key(f);
		try {
			if (await ondelete(f)) removed = [...removed, key(f)];
		} finally {
			deleting = null;
		}
	}

	type Loaded = { state: 'loading' } | { state: 'error'; error: string } | { state: 'ready'; info: MediaInfo };

	/** Analysis by path (loaded only for the displayed episode). */
	let infos = $state<Record<string, Loaded>>({});

	/** Episodes with more copies first (a single group for a movie). */
	let episodes = $derived.by(() => {
		const groups: Record<string, CompareFile[]> = {};
		for (const f of files.filter((f) => !removed.includes(key(f)))) groups[f.episode] = [...(groups[f.episode] ?? []), f];
		return Object.entries(groups).sort((a, b) => Number(b[1].length > 1) - Number(a[1].length > 1) || a[0].localeCompare(b[0]));
	});
	let episode = $state('');
	let shown = $derived(episodes.find(([e]) => e === episode)?.[1] ?? episodes[0]?.[1] ?? []);

	function key(f: CompareFile) {
		return `${f.rootId}/${f.path}`;
	}

	/** Analysis of displayed files that are not loaded yet. */
	function fetchShown(list: CompareFile[]) {
		for (const f of list) {
			const k = key(f);
			if (infos[k]) continue;
			infos[k] = { state: 'loading' };
			load(f.rootId, f.path).then(
				(info) => (infos[k] = { state: 'ready', info }),
				(e: unknown) => (infos[k] = { state: 'error', error: e instanceof Error ? e.message : String(e) })
			);
		}
	}

	function start(_node: HTMLElement) {
		untrack(() => {
			episode = episodes[0]?.[0] ?? '';
			fetchShown(shown);
		});
	}

	function choose(value: string) {
		episode = value;
		fetchShown(shown);
	}

	function name(path: string) {
		return path.slice(path.lastIndexOf('/') + 1);
	}

	function video(info: MediaInfo): MediaStream | undefined {
		return info.streams.find((s) => s.kind === 'video' && !['mjpeg', 'png', 'bmp', 'gif'].includes(s.codec));
	}

	function langLabel(code: string | null) {
		return languageName(code, lang) ?? t('unknownLanguage');
	}

	function flags(s: { forced: boolean; sdh: boolean; default?: boolean; commentary?: boolean }) {
		return [s.default && t('flagDefault'), s.forced && t('flagForced'), s.sdh && 'SDH', s.commentary && t('flagCommentary')].filter(Boolean).join(', ');
	}

	function track(s: MediaStream) {
		const extra = flags(s);
		const codec = [s.codec.toUpperCase(), channelsLabel(s.channels, s.channel_layout)].filter(Boolean).join(' ');
		return `${langLabel(s.language)} · ${codec}${extra ? ` (${extra})` : ''}`;
	}

	interface Row {
		label: TextKey;
		/** Value for the cell (multiple lines = list of tracks). */
		value: (f: CompareFile, info: MediaInfo) => string[];
		/** Number for "best" (higher = better), otherwise only differences are looked for. */
		score?: (f: CompareFile, info: MediaInfo) => number | null;
	}

	const ROWS: Row[] = [
		{ label: 'cmpSize', value: (f) => [formatSize(f.size, lang) || '–'], score: (f) => f.size },
		{ label: 'cmpContainer', value: (_, i) => [i.container ?? '–'] },
		{ label: 'cmpDuration', value: (_, i) => [formatDuration(i.duration_ms) || '–'], score: (_, i) => i.duration_ms },
		{ label: 'cmpBitrate', value: (_, i) => [formatBitrate(i.bitrate, lang) || '–'], score: (_, i) => i.bitrate },
		{
			label: 'cmpResolution',
			value: (_, i) => {
				const v = video(i);
				return [v?.width && v.height ? `${v.width}×${v.height}` : '–'];
			},
			score: (_, i) => {
				const v = video(i);
				return v?.width && v.height ? v.width * v.height : null;
			}
		},
		{ label: 'cmpVideoCodec', value: (_, i) => [video(i)?.codec_name ?? video(i)?.codec.toUpperCase() ?? '–'] },
		{ label: 'cmpHdr', value: (_, i) => [video(i)?.hdr.map((h) => h.toUpperCase()).join(', ') || 'SDR'], score: (_, i) => video(i)?.hdr.length ?? null },
		{ label: 'cmpBitDepth', value: (_, i) => [video(i)?.bit_depth ? `${video(i)?.bit_depth} bit` : '–'], score: (_, i) => video(i)?.bit_depth ?? null },
		{
			label: 'cmpFrameRate',
			value: (_, i) => {
				const fps = video(i)?.frame_rate;
				return [fps ? new Intl.NumberFormat(lang, { maximumFractionDigits: 3 }).format(fps) : '–'];
			}
		},
		{ label: 'cmpVideoBitrate', value: (_, i) => [formatBitrate(video(i)?.bitrate ?? null, lang) || '–'], score: (_, i) => video(i)?.bitrate ?? null },
		{
			label: 'cmpAudio',
			value: (_, i) => {
				const list = i.streams.filter((s) => s.kind === 'audio').map(track);
				return list.length ? list : [t('none')];
			},
			score: (_, i) => i.streams.filter((s) => s.kind === 'audio').length
		},
		{
			label: 'cmpSubtitles',
			value: (_, i) => {
				const list = i.streams
					.filter((s) => s.kind === 'subtitle')
					.map((s) => {
						const extra = flags(s);
						return `${langLabel(s.language)}${extra ? ` (${extra})` : ''}`;
					});
				return list.length ? list : [t('none')];
			},
			score: (_, i) => i.streams.filter((s) => s.kind === 'subtitle').length
		},
		{
			label: 'cmpExternal',
			value: (_, i) => (i.external.length ? i.external.map((e) => `${langLabel(e.language)} · ${e.codec.toUpperCase()}`) : [t('none')]),
			score: (_, i) => i.external.length
		},
		{ label: 'cmpChapters', value: (_, i) => [String(i.chapters)], score: (_, i) => i.chapters }
	];

	/** Row values for the displayed files (`null` = still loading or an error). */
	function cells(row: Row) {
		return shown.map((f) => {
			const l = infos[key(f)];
			return l?.state === 'ready' ? { lines: row.value(f, l.info), score: row.score?.(f, l.info) ?? null } : null;
		});
	}

	/** The row differs between copies; best cells (highest score) when it differs. */
	function compare(list: ReturnType<typeof cells>) {
		const ready = list.filter((c) => c !== null);
		const texts = new Set(ready.map((c) => c.lines.join('\n')));
		const differs = ready.length > 1 && texts.size > 1;
		const scores = ready.map((c) => c.score).filter((s): s is number => s !== null);
		const best = differs && scores.length > 1 && new Set(scores).size > 1 ? Math.max(...scores) : null;
		return { differs, best };
	}
</script>

<Modal title={`${t('compareTitle')}: ${title}`} size="xl" bind:open closeLabel={t('cancel')}>
	<div class="flex flex-col gap-3" {@attach start}>
		<div class="flex flex-wrap items-center gap-3">
			{#if episodes.length > 1}
				<label class="flex items-center gap-2 text-sm text-muted">
					{t('compareEpisode')}
					<select
						class="rounded-lg border border-line bg-bg px-2 py-1 text-sm text-text outline-none focus:border-accent"
						value={episode}
						onchange={(e) => choose(e.currentTarget.value)}
					>
						{#each episodes as [code, list] (code)}<option value={code}>{code} ({list.length}×)</option>{/each}
					</select>
				</label>
			{/if}
			{#if onnote}
				<Button size="sm" variant="secondary" class="ml-auto" onclick={() => onnote(shown[0]?.episode ?? '')}><NotebookPen size={14} />{t('addNote')}</Button>
			{/if}
		</div>
		{@render notes?.()}
		<p class="text-xs text-faint">{t('compareHint')}</p>
		<div class="overflow-x-auto rounded-xl border border-line">
			<table class="w-full border-collapse text-xs">
				<thead>
					<tr class="bg-surface-2 text-left">
						<th class="sticky left-0 w-40 bg-surface-2 px-3 py-2"></th>
						{#each shown as f (key(f))}
							<th class="min-w-56 px-3 py-2 align-top font-normal">
								<span class="flex items-center gap-2">
									<span class="text-sm font-semibold text-text">{f.root}</span>
									{#if ondelete}
										<button
											class="ml-auto flex items-center gap-1 rounded px-1 text-xs text-danger hover:underline disabled:opacity-50"
											disabled={deleting !== null}
											onclick={() => remove(f)}
										>
											{#if deleting === key(f)}<LoaderCircle size={12} class="animate-spin" />{:else}<Trash2 size={12} />{/if}{t('deleteFile')}
										</button>
									{/if}
								</span>
								<span class="block font-mono break-all text-faint" title={f.path}>{name(f.path)}</span>
							</th>
						{/each}
					</tr>
				</thead>
				<tbody>
					{#each ROWS as row (row.label)}
						{@const list = cells(row)}
						{@const result = compare(list)}
						<tr class="border-t border-line">
							<th class={['sticky left-0 bg-surface px-3 py-1.5 text-left align-top font-medium', result.differs ? 'text-accent' : 'text-muted']}>{t(row.label)}</th>
							{#each shown as f, i (key(f))}
								{@const cell = list[i]}
								{@const loaded = infos[key(f)]}
								<td class={['px-3 py-1.5 align-top', result.differs && 'bg-accent/5']}>
									{#if cell}
										<span class={['flex flex-col', result.best !== null && cell.score === result.best ? 'font-semibold text-success' : 'text-text']}>
											{#each cell.lines as line, j (j)}<span>{line}</span>{/each}
										</span>
									{:else if loaded?.state === 'error'}
										{#if row.label === 'cmpSize'}<span class="flex items-center gap-1 text-danger"><CircleAlert size={12} />{loaded.error}</span>{/if}
									{:else}
										<LoaderCircle size={12} class="animate-spin text-accent" />
									{/if}
								</td>
							{/each}
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	</div>
</Modal>
