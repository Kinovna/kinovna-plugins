<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import { untrack } from 'svelte';
	import { EDIT, baseName, mediaApi, type Job, type ToolsStatus } from '../api';
	import { translator } from '../texts';
	import Editor from './Editor.svelte';
	import FilePicker from '@kinovna/plugin-ui/FilePicker.svelte';
	import JobList from './JobList.svelte';
	import ToolsBanner from './ToolsBanner.svelte';

	/**
	 * Media editing page: tool state (MKVToolNix installation), file selection (from the URL
	 * `?root=...&path=...`, e.g. from Files, or from a picker) and the track editor. Background jobs are
	 * watched while any is running; when a job on the open file finishes, it is reloaded.
	 */
	let { kinovna }: { kinovna: Kinovna } = $props();

	let api = $derived(mediaApi(kinovna));
	let t = $derived(translator(kinovna.context.lang));
	let canEdit = $derived(kinovna.can(EDIT));

	let tools = $state<ToolsStatus | null>(null);
	let jobs = $state.raw<Job[]>([]);
	let file = $state<{ rootId: string; path: string } | null>(null);
	/** Incremented when a job on the file finishes: the editor reloads. */
	let revision = $state(0);
	let running = $derived(jobs.some((j) => j.state === 'running'));

	function fail(e: unknown) {
		kinovna.toast(e instanceof Error ? e.message : String(e), 'error');
	}

	async function loadTools() {
		try {
			tools = await api.tools();
		} catch (e) {
			fail(e);
		}
	}

	/** File from the URL (opened from Files), tools and jobs after connecting. */
	function init(_node: HTMLElement) {
		untrack(() => {
			const params = new URLSearchParams(window.location.search);
			const root = params.get('root');
			const path = params.get('path');
			if (root && path) file = { rootId: root, path };
			void loadTools();
			void refreshJobs();
		});
	}

	async function refreshJobs() {
		try {
			jobs = await api.jobs();
		} catch {
			// connection error: next time again
		}
	}

	/** While any job is running, polls every second; reports finished ones. */
	function watchJobs(_node: HTMLElement) {
		const timer = setInterval(async () => {
			const before = new Map(jobs.map((j) => [j.id, j.state]));
			await refreshJobs();
			for (const job of jobs) {
				if (before.get(job.id) !== 'running' || job.state === 'running') continue;
				finished(job);
			}
		}, 1000);
		return () => clearInterval(timer);
	}

	function finished(job: Job) {
		if (job.kind === 'install') {
			if (job.state === 'done') kinovna.toast(t('installed', { version: job.message ?? '' }), 'success');
			else if (job.state === 'failed') kinovna.toast(t('installFailed', { error: job.error ?? '' }), 'error');
			void loadTools();
			revision++;
			return;
		}
		if (job.state === 'failed') kinovna.toast(`${baseName(job.path)}: ${job.error ?? ''}`, 'error');
		else if (job.state === 'done') {
			kinovna.toast(job.kind === 'extract' ? t('extracted', { name: job.message ?? '' }) : t('applied'), 'success');
		}
		if (file && job.root_id === file.rootId && job.path === file.path) revision++;
	}

	/** New job: straight into the list (watching starts). */
	async function started() {
		await refreshJobs();
	}

	function openFile(rootId: string, path: string) {
		file = { rootId, path };
		const url = new URL(window.location.href);
		url.searchParams.set('root', rootId);
		url.searchParams.set('path', path);
		history.replaceState(null, '', url);
	}

	function closeFile() {
		file = null;
		const url = new URL(window.location.href);
		url.searchParams.delete('root');
		url.searchParams.delete('path');
		history.replaceState(null, '', url);
	}

	async function install() {
		try {
			await api.installTools();
			await refreshJobs();
		} catch (e) {
			fail(e);
		}
	}

	async function cancel(id: number) {
		try {
			await api.cancel(id);
			await refreshJobs();
		} catch (e) {
			fail(e);
		}
	}
</script>

<div class="flex h-full flex-col overflow-y-auto" {@attach init}>
	<div class="mx-auto flex w-full max-w-6xl flex-col gap-4 p-4">
		{#if tools}
			<ToolsBanner {t} {tools} {jobs} {canEdit} oninstall={install} onrefresh={loadTools} />
		{/if}
		{#if running}<div hidden {@attach watchJobs}></div>{/if}
		<JobList {t} {jobs} {canEdit} oncancel={cancel} />
		{#if file}
			{#key `${file.rootId}/${file.path}/${revision}`}
				<Editor {kinovna} {api} {t} {canEdit} rootId={file.rootId} path={file.path} onclose={closeFile} onstarted={started} />
			{/key}
		{:else}
			<FilePicker
				{kinovna}
				title={t('pickFile')}
				hint={t('pickHint')}
				labels={{
					storage: t('storage'),
					empty: t('empty')
				}}
				onopen={(rootId, entry) => openFile(rootId, entry.path)}
			/>
		{/if}
	</div>
</div>
