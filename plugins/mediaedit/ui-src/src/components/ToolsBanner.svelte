<script lang="ts">
	import { CircleAlert, Download, RefreshCw, Wrench } from '@lucide/svelte';
	import type { Job, ToolsStatus } from '../api';
	import type { TextKey, Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Progress from './Progress.svelte';

	/** MKVToolNix state: version, or what is missing and an installation offer (with progress). */
	let {
		t,
		tools,
		jobs,
		canEdit,
		oninstall,
		onrefresh
	}: {
		t: Translate;
		tools: ToolsStatus;
		jobs: Job[];
		canEdit: boolean;
		oninstall: () => Promise<void>;
		onrefresh: () => Promise<void>;
	} = $props();

	let installing = $derived(jobs.find((j) => j.kind === 'install' && j.state === 'running'));
	const STEPS: Record<string, TextKey> = { release: 'stepRelease', download: 'stepDownload', extract: 'stepExtract', verify: 'stepVerify' };
	let step = $derived(installing?.message ? STEPS[installing.message] : undefined);
	let busy = $state(false);

	async function install() {
		busy = true;
		try {
			await oninstall();
		} finally {
			busy = false;
		}
	}
</script>

{#if installing}
	<section class="flex flex-col gap-2 rounded-xl border border-accent/40 bg-accent/8 p-4">
		<p class="flex items-center gap-2 text-sm font-medium text-text"><Download size={16} class="text-accent" />{t('toolsInstalling')}</p>
		<Progress value={installing.progress} />
		{#if step}<p class="text-xs text-muted">{t(step)}</p>{/if}
	</section>
{:else if !tools.installed}
	<section class="flex flex-col gap-3 rounded-xl border border-danger/40 bg-danger/8 p-4">
		<p class="flex items-center gap-2 text-sm font-semibold text-text"><CircleAlert size={16} class="text-danger" />{t('toolsMissing')}</p>
		{#if tools.can_install}
			<p class="text-sm text-muted">{t('toolsMissingHint', { missing: tools.missing.join(', ') })}</p>
			{#if canEdit}
				<div><Button variant="primary" disabled={busy} onclick={install}><Download size={16} />{t('toolsInstall')}</Button></div>
			{/if}
		{:else}
			<p class="text-sm text-muted">{t('toolsManual', { url: tools.download_page })}</p>
			<div><Button size="sm" onclick={onrefresh}><RefreshCw size={14} />{t('refresh')}</Button></div>
		{/if}
	</section>
{:else}
	<p class="flex items-center gap-2 text-xs text-faint">
		<Wrench size={12} />
		{t('toolsReady', { version: tools.version ?? '' })} · {t(tools.source === 'plugin' ? 'toolsPlugin' : 'toolsSystem')}
		{#if tools.source === 'plugin' && tools.can_install && canEdit}
			<button class="text-accent hover:underline disabled:opacity-50" disabled={busy} onclick={install}>{t('toolsUpdate')}</button>
		{/if}
	</p>
{/if}
