<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import { formatSize } from '@kinovna/plugin-ui/format';
	import {
		ArrowDown,
		ArrowUp,
		AudioLines,
		Captions,
		Clapperboard,
		FileOutput,
		Film,
		FolderOpen,
		Info,
		Languages,
		LoaderCircle,
		Plus,
		RotateCcw,
		Square,
		Trash2,
		Undo2
	} from '@lucide/svelte';
	import { untrack } from 'svelte';
	import type { AddTrack, MediaApi, Opened, Sidecar, Slot, Track, TrackEdit } from '../api';
	import { languages } from '../languages';
	import type { TextKey, Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';

	/**
	 * Track editor for one file: language, name, default and forced track, removal, order
	 * and adding files next to the video. Shows whether the change is quick (headers only), or
	 * writes a new file.
	 */
	let {
		kinovna,
		api,
		t,
		canEdit,
		rootId,
		path,
		onclose,
		onstarted
	}: {
		kinovna: Kinovna;
		api: MediaApi;
		t: Translate;
		canEdit: boolean;
		rootId: string;
		path: string;
		onclose: () => void;
		/** Started job (edit, track extraction). */
		onstarted: () => Promise<void>;
	} = $props();

	interface Row {
		/** File track, or an added file. */
		track: Track | null;
		sidecar: Sidecar | null;
		kind: string;
		keep: boolean;
		language: string;
		name: string;
		default: boolean;
		forced: boolean;
	}

	let opened = $state<Opened | null>(null);
	let loading = $state(true);
	let busy = $state(false);
	let rows = $state<Row[]>([]);
	let keepBackup = $state(false);

	let lang = $derived(kinovna.context.lang);
	let languageList = $derived(languages(lang, t('undetermined')));
	let identity = $derived(opened?.identity ?? null);
	let editable = $derived(Boolean(canEdit && opened?.writable && identity?.matroska && !opened?.busy));
	let available = $derived((opened?.sidecars ?? []).filter((s) => !rows.some((r) => r.sidecar?.path === s.path)));

	/** Quick change (headers), new file, or nothing. */
	let mode = $derived.by((): 'nothing' | 'header' | 'remux' => {
		if (!identity) return 'nothing';
		const removed = rows.some((r) => r.track && !r.keep);
		const added = rows.some((r) => r.sidecar);
		const order = rows.filter((r) => r.track).map((r) => r.track!.id);
		const reordered = order.some((id, i) => id !== identity!.tracks[i]?.id);
		if (removed || added || reordered) return 'remux';
		const changed = rows.some(
			(r) =>
				r.track &&
				(r.name.trim() !== r.track.name || r.language !== r.track.language || r.default !== r.track.default || r.forced !== r.track.forced)
		);
		return changed ? 'header' : 'nothing';
	});

	const KINDS: Record<string, TextKey> = { video: 'video', audio: 'audio', subtitles: 'subtitles', buttons: 'buttons' };

	function fail(e: unknown) {
		kinovna.toast(e instanceof Error ? e.message : String(e), 'error');
	}

	function fromTrack(track: Track): Row {
		return { track, sidecar: null, kind: track.kind, keep: true, language: track.language, name: track.name, default: track.default, forced: track.forced };
	}

	function reset() {
		rows = (opened?.identity?.tracks ?? []).map(fromTrack);
		keepBackup = false;
	}

	/** Loading the file (without tracking state: row changes do not trigger it again). */
	function load(_node: HTMLElement) {
		untrack(() => {
			void (async () => {
				try {
					opened = await api.open(rootId, path);
					reset();
				} catch (e) {
					fail(e);
				} finally {
					loading = false;
				}
			})();
		});
	}

	function move(index: number, delta: number) {
		const target = index + delta;
		if (target < 0 || target >= rows.length) return;
		const next = [...rows];
		[next[index], next[target]] = [next[target], next[index]];
		rows = next;
	}

	/** Only one track of a given kind can be the default. */
	function setDefault(row: Row, on: boolean) {
		if (on) for (const r of rows) if (r !== row && r.kind === row.kind) r.default = false;
		row.default = on;
	}

	function addSidecar(s: Sidecar) {
		rows.push({ track: null, sidecar: s, kind: s.kind, keep: true, language: s.language, name: '', default: false, forced: s.forced });
	}

	/** Czech, Slovak, English (ISO 639-2 B/T and BCP 47, `en-US`...). */
	const PREFERRED = new Set(['cze', 'ces', 'cs', 'slo', 'slk', 'sk', 'eng', 'en']);

	function preferred(language: string): boolean {
		return PREFERRED.has(language.trim().toLowerCase().split(/[-_]/)[0]);
	}

	/**
	 * Keeps only Czech, Slovak and English audio tracks and subtitles. The original audio (default,
	 * otherwise the first) and audio without a specified language stay, so the movie does not lose its original.
	 */
	function keepPreferred() {
		const audio = rows.filter((r) => r.track && r.kind === 'audio');
		const original = audio.find((r) => r.track!.default) ?? audio[0];
		for (const row of rows) {
			if (!row.track) continue;
			if (row.kind === 'subtitles') row.keep = preferred(row.language);
			else if (row.kind === 'audio') row.keep = row === original || row.language === 'und' || preferred(row.language);
		}
	}

	function remove(row: Row) {
		if (row.sidecar) rows = rows.filter((r) => r !== row);
		else row.keep = !row.keep;
	}

	function languageOptions(code: string) {
		return languageList.some((l) => l.code === code) ? languageList : [...languageList, { code, label: code }];
	}

	async function submit() {
		if (!opened || mode === 'nothing' || busy) return;
		busy = true;
		try {
			const tracks: TrackEdit[] = rows
				.filter((r) => r.track)
				.map((r) => ({ id: r.track!.id, keep: r.keep, name: r.name.trim(), language: r.language, default: r.default, forced: r.forced }));
			const added = rows.filter((r) => r.sidecar);
			const add: AddTrack[] = added.map((r) => ({ path: r.sidecar!.path, name: r.name.trim(), language: r.language, default: r.default, forced: r.forced }));
			const order: Slot[] = rows
				.filter((r) => r.keep)
				.map((r) => (r.track ? { track: r.track.id } : { add: added.indexOf(r) }));
			const result = await api.apply({ root_id: rootId, path: opened.path, tracks, add, order, keep_backup: mode === 'remux' && keepBackup });
			if (result.job !== null) {
				opened.busy = true;
				await onstarted();
			}
		} catch (e) {
			fail(e);
		} finally {
			busy = false;
		}
	}

	async function extract(track: Track) {
		if (!opened) return;
		try {
			await api.extract(rootId, opened.path, track.id);
			await onstarted();
		} catch (e) {
			fail(e);
		}
	}

	function extractable(track: Track) {
		return track.kind === 'subtitles' || track.kind === 'audio';
	}
</script>

<section class="flex flex-col gap-4" {@attach load}>
	<header class="flex flex-wrap items-start gap-3 rounded-xl border border-line bg-surface p-4">
		<Clapperboard size={20} class="mt-0.5 shrink-0 text-accent" />
		<div class="min-w-0 flex-1">
			<h1 class="truncate text-lg font-semibold text-text" title={path}>{opened?.name ?? path}</h1>
			<p class="truncate text-xs text-faint">{path}</p>
			{#if opened}
				<p class="mt-1 flex flex-wrap gap-x-3 text-xs text-muted">
					{#if identity}<span>{identity.container}</span>{/if}
					<span>{formatSize(opened.size, lang)}</span>
					{#if identity && identity.attachments > 0}<span>{t('attachments', { count: identity.attachments })}</span>{/if}
					{#if identity?.chapters}<span>{t('chapters')}</span>{/if}
					{#if opened.library}<span class="text-success">{t('inLibrary', { title: opened.library })}</span>{/if}
				</p>
			{/if}
		</div>
		<Button size="sm" variant="ghost" onclick={onclose}><FolderOpen size={14} />{t('otherFile')}</Button>
	</header>

	{#if loading}
		<p class="flex items-center gap-2 text-sm text-muted"><LoaderCircle size={16} class="animate-spin text-accent" />{t('loading')}</p>
	{:else if opened}
		{#if opened.error}
			<p class="rounded-xl border border-danger/40 bg-danger/8 p-3 text-sm text-danger">{opened.error}</p>
		{/if}
		{#if identity && !identity.matroska}<p class="text-sm text-muted">{t('notMkv', { container: identity.container })}</p>{/if}
		{#if !opened.writable}<p class="text-sm text-muted">{t('readOnly')}</p>{/if}
		{#if !canEdit}<p class="text-sm text-muted">{t('noPermission')}</p>{/if}
		{#if opened.busy}<p class="flex items-center gap-2 text-sm text-accent"><LoaderCircle size={14} class="animate-spin" />{t('busy')}</p>{/if}

		{#if identity && editable}
			<div class="flex flex-wrap items-center gap-2">
				<Button size="sm" title={t('keepPreferredHint')} onclick={keepPreferred}><Languages size={14} />{t('keepPreferred')}</Button>
			</div>
		{/if}
		{#if identity}
			<section class="overflow-x-auto rounded-xl border border-line bg-surface">
				<table class="w-full text-sm">
					<thead class="text-left text-xs text-faint">
						<tr class="border-b border-line">
							{#if editable}<th class="w-16 px-2 py-2"></th>{/if}
							<th class="px-3 py-2 font-medium">{t('tracks')}</th>
							<th class="w-56 px-3 py-2 font-medium">{t('language')}</th>
							<th class="px-3 py-2 font-medium">{t('name')}</th>
							<th class="w-20 px-2 py-2 text-center font-medium">{t('default')}</th>
							<th class="w-20 px-2 py-2 text-center font-medium">{t('forced')}</th>
							<th class="w-20 px-2 py-2"></th>
						</tr>
					</thead>
					<tbody>
						{#each rows as row, i (row.track ? `t${row.track.id}` : `a${row.sidecar?.path}`)}
							<tr class={['border-t border-line/60', !row.keep && 'opacity-45', row.sidecar && 'bg-accent/5']}>
								{#if editable}
									<td class="px-2 py-1.5">
										<div class="flex">
											<Button variant="ghost" size="sm" disabled={i === 0} title={t('moveUp')} aria-label={t('moveUp')} onclick={() => move(i, -1)}><ArrowUp size={14} /></Button>
											<Button variant="ghost" size="sm" disabled={i === rows.length - 1} title={t('moveDown')} aria-label={t('moveDown')} onclick={() => move(i, 1)}><ArrowDown size={14} /></Button>
										</div>
									</td>
								{/if}
								<td class="px-3 py-1.5">
									<div class="flex min-w-0 items-center gap-2">
										{#if row.kind === 'video'}<Film size={16} class="shrink-0 text-info" />
										{:else if row.kind === 'audio'}<AudioLines size={16} class="shrink-0 text-success" />
										{:else if row.kind === 'subtitles'}<Captions size={16} class="shrink-0 text-accent" />
										{:else}<Square size={16} class="shrink-0 text-faint" />{/if}
										<div class="min-w-0">
											<p class={['truncate text-text', !row.keep && 'line-through']}>
												{KINDS[row.kind] ? t(KINDS[row.kind]) : row.kind}
												{#if row.sidecar}<span class="ml-1 rounded bg-accent/15 px-1 text-xs text-accent">{t('newTrack')}</span>{/if}
											</p>
											<p class="truncate text-xs text-faint" title={row.sidecar?.name}>
												{#if row.track}#{row.track.id} · {row.track.codec}{row.track.details ? ` · ${row.track.details}` : ''}{:else}{row.sidecar?.name}{/if}
											</p>
										</div>
									</div>
								</td>
								<td class="px-3 py-1.5">
									<select
										class="w-full rounded-lg border border-line bg-bg px-2 py-1.5 text-sm text-text outline-none focus:border-accent disabled:opacity-60"
										aria-label={t('language')}
										disabled={!editable || !row.keep || row.kind === 'video'}
										bind:value={row.language}
									>
										{#each languageOptions(row.language) as l (l.code)}<option value={l.code}>{l.label}</option>{/each}
									</select>
								</td>
								<td class="px-3 py-1.5">
									<input
										class="w-full rounded-lg border border-line bg-bg px-2 py-1.5 text-sm text-text outline-none focus:border-accent disabled:opacity-60"
										aria-label={t('name')}
										placeholder={t('namePlaceholder')}
										disabled={!editable || !row.keep}
										bind:value={row.name}
									/>
								</td>
								<td class="px-2 py-1.5 text-center">
									<input
										type="checkbox"
										class="accent-accent"
										aria-label={t('default')}
										disabled={!editable || !row.keep}
										checked={row.default}
										onchange={(e) => setDefault(row, e.currentTarget.checked)}
									/>
								</td>
								<td class="px-2 py-1.5 text-center">
									{#if row.kind !== 'video'}
										<input type="checkbox" class="accent-accent" aria-label={t('forced')} disabled={!editable || !row.keep} bind:checked={row.forced} />
									{/if}
								</td>
								<td class="px-2 py-1.5">
									<div class="flex justify-end">
										{#if row.track && extractable(row.track) && canEdit && opened.writable && identity.matroska}
											<Button variant="ghost" size="sm" title={t('extract')} aria-label={t('extract')} onclick={() => row.track && extract(row.track)}><FileOutput size={14} /></Button>
										{/if}
										{#if editable}
											<Button variant="ghost" size="sm" title={row.keep ? t('remove') : t('restore')} aria-label={row.keep ? t('remove') : t('restore')} onclick={() => remove(row)}>
												{#if row.keep}<Trash2 size={14} class="text-danger" />{:else}<Undo2 size={14} />{/if}
											</Button>
										{/if}
									</div>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</section>

			{#if editable}
				<section class="flex flex-col gap-2 rounded-xl border border-line bg-surface p-4">
					<p class="text-xs font-semibold tracking-wider text-faint uppercase">{t('addTitle')}</p>
					{#each available as s (s.path)}
						<div class="flex min-w-0 items-center gap-2 text-sm">
							{#if s.kind === 'audio'}<AudioLines size={14} class="shrink-0 text-success" />{:else}<Captions size={14} class="shrink-0 text-accent" />{/if}
							<span class="min-w-0 truncate text-text" title={s.path}>{s.name}</span>
							<Button size="sm" class="ml-auto" onclick={() => addSidecar(s)}><Plus size={14} />{t('add')}</Button>
						</div>
					{:else}
						<p class="text-sm text-faint">{t('addNone')}</p>
					{/each}
				</section>

				<footer class="flex flex-col gap-3 rounded-xl border border-line bg-surface p-4">
					<p class={['flex items-start gap-2 text-sm', mode === 'remux' ? 'text-accent' : 'text-muted']}>
						<Info size={16} class="mt-0.5 shrink-0" />
						{#if mode === 'nothing'}{t('modeNothing')}{:else if mode === 'header'}{t('modeHeader')}{:else}{t('modeRemux', { size: formatSize(opened.size, lang) })}{/if}
					</p>
					{#if mode === 'remux'}
						<label class="flex items-center gap-2 text-sm text-text"><input type="checkbox" class="accent-accent" bind:checked={keepBackup} />{t('keepBackup')}</label>
					{/if}
					{#if opened.library && mode !== 'nothing'}<p class="text-xs text-faint">{t('libraryNote')}</p>{/if}
					<div class="flex flex-wrap justify-end gap-2">
						<Button variant="ghost" disabled={mode === 'nothing' || busy} onclick={reset}><RotateCcw size={14} />{t('reset')}</Button>
						<Button variant="primary" disabled={mode === 'nothing' || busy} onclick={submit}>
							{#if busy}<LoaderCircle size={14} class="animate-spin" />{/if}{t('apply')}
						</Button>
					</div>
				</footer>
			{/if}
		{/if}
	{/if}
</section>
