<script lang="ts">
	import { ArrowDown, CircleAlert, CircleCheck, LoaderCircle, Settings2, Subtitles } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { baseName, type FilesApi } from '../api';
	import type { Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import NamingPanel from './NamingPanel.svelte';

	/**
	 * Renaming videos by metadata (release-style name; the title from the library, for files outside
	 * it from the file name): a preview of suggestions that can be edited, and renaming including files next to
	 * the video (subtitles, audio).
	 */
	let {
		t,
		api,
		rootId,
		paths,
		open = $bindable(false),
		ondone
	}: {
		t: Translate;
		api: FilesApi;
		rootId: string;
		/** Videos (of one folder or of search results). */
		paths: string[];
		open?: boolean;
		/** After renaming: how many passed and the first error. */
		ondone: (renamed: number, failed: { path: string; error: string }[]) => Promise<void>;
	} = $props();

	interface Row {
		path: string;
		current: string;
		name: string;
		title: string;
		library: boolean;
		sidecars: number;
		state: 'loading' | 'ready' | 'error';
		error: string;
	}

	let rows = $state<Row[]>([]);
	let busy = $state(false);
	/** Panel with the name template. */
	let template = $state(false);
	/** Cancels the loading in progress (a new load after the template is saved). */
	let cancel = () => {};
	let loading = $derived(rows.some((r) => r.state === 'loading'));
	/** What will actually change (the suggestion differs from the current name and is valid). */
	let changes = $derived(rows.filter((r) => r.state === 'ready' && r.name.trim() && r.name.trim() !== r.current && valid(r.name)));

	function valid(name: string) {
		const n = name.trim();
		return n !== '' && n !== '.' && n !== '..' && !/[\\/]/.test(n);
	}

	/**
	 * Suggestions gradually (file analysis takes a while), so progress is visible. Without state tracking:
	 * otherwise a row change would start loading again (and with it file analysis again).
	 */
	function load(_node: HTMLElement) {
		untrack(fetchPlans);
		return () => cancel();
	}

	function fetchPlans() {
		cancel();
		let cancelled = false;
		cancel = () => (cancelled = true);
		rows = paths.map((path) => ({ path, current: baseName(path), name: '', title: '', library: true, sidecars: 0, state: 'loading', error: '' }));
		const list = rows;
		void (async () => {
			for (const row of list) {
				if (cancelled) return;
				try {
					const plan = await api.releaseName(rootId, row.path);
					row.name = plan.name;
					row.title = plan.title;
					row.library = plan.library;
					row.sidecars = plan.sidecars.length;
					row.state = 'ready';
				} catch (e) {
					row.error = e instanceof Error ? e.message : String(e);
					row.state = 'error';
				}
			}
		})();
	}

	/** Saved template: suggestions again. */
	function templateSaved() {
		template = false;
		fetchPlans();
	}

	async function submit() {
		if (busy || changes.length === 0) return;
		busy = true;
		let renamed = 0;
		const failed: { path: string; error: string }[] = [];
		try {
			for (const row of changes) {
				try {
					const result = await api.releaseRename(rootId, row.path, row.name.trim());
					renamed += 1;
					failed.push(...result.failed);
				} catch (e) {
					failed.push({ path: row.path, error: e instanceof Error ? e.message : String(e) });
				}
			}
			open = false;
			await ondone(renamed, failed);
		} finally {
			busy = false;
		}
	}
</script>

<Modal title={t('releaseRename')} bind:open closeLabel={t('cancel')} size="xl">
	<div class="flex flex-col gap-3" {@attach load}>
		<div class="flex items-start gap-3">
			<p class="flex-1 text-sm text-muted">{t('releaseHint')}</p>
			<Button size="sm" variant={template ? 'primary' : 'ghost'} onclick={() => (template = !template)}><Settings2 size={14} />{t('namingTitle')}</Button>
		</div>
		{#if template}<NamingPanel {t} {api} onsaved={templateSaved} />{/if}
		<ul class="flex flex-col gap-2">
			{#each rows as row (row.path)}
				<li class="flex flex-col gap-1.5 rounded-xl border border-line bg-surface p-3">
					<div class="flex min-w-0 items-center gap-2 text-xs text-faint">
						{#if row.state === 'loading'}<LoaderCircle size={14} class="shrink-0 animate-spin text-accent" />
						{:else if row.state === 'error'}<CircleAlert size={14} class="shrink-0 text-danger" />
						{:else if row.name.trim() === row.current}<CircleCheck size={14} class="shrink-0 text-success" />
						{:else}<ArrowDown size={14} class="shrink-0 text-accent" />{/if}
						<span class="truncate" title={row.current}>{row.current}</span>
						{#if row.title}
							<span class="ml-auto shrink-0 text-muted">{row.title}</span>
							{#if !row.library}<span class="shrink-0 rounded-md bg-info/15 px-1.5 py-0.5 text-info" title={t('releaseFromNameHint')}>{t('releaseFromName')}</span>{/if}
						{/if}
					</div>
					{#if row.state === 'loading'}
						<p class="text-sm text-faint">{t('releaseAnalysing')}</p>
					{:else if row.state === 'error'}
						<p class="text-sm text-danger">{row.error}</p>
					{:else}
						<input
							bind:value={row.name}
							aria-label={t('newName')}
							autocomplete="off"
							spellcheck="false"
							class={[
								'w-full rounded-lg border bg-bg px-3 py-2 font-mono text-sm text-text outline-none focus:border-accent',
								valid(row.name) ? 'border-line' : 'border-danger'
							]}
						/>
						<div class="flex items-center gap-3 text-xs text-faint">
							{#if row.name.trim() === row.current}<span class="text-success">{t('releaseSame')}</span>{/if}
							{#if row.sidecars > 0}
								<span class="inline-flex items-center gap-1"><Subtitles size={12} />{t('releaseSidecars', { count: String(row.sidecars) })}</span>
							{/if}
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" disabled={busy || loading || changes.length === 0} onclick={submit}>
			{#if busy}<LoaderCircle size={14} class="animate-spin" />{/if}
			{t('releaseApply', { count: String(changes.length) })}
		</Button>
	{/snippet}
</Modal>
