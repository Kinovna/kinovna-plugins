<script lang="ts">
	import { CircleAlert, CircleCheck, LoaderCircle, X } from '@lucide/svelte';
	import { baseName, type Job } from '../api';
	import type { Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Progress from './Progress.svelte';

	/** Edits and track extractions (installation is shown by the tools bar): running and recently finished. */
	let {
		t,
		jobs,
		canEdit,
		oncancel
	}: {
		t: Translate;
		jobs: Job[];
		canEdit: boolean;
		oncancel: (id: number) => Promise<void>;
	} = $props();

	let shown = $derived([...jobs].reverse().filter((j) => j.kind !== 'install').slice(0, 5));

	function label(job: Job) {
		const name = baseName(job.path);
		return job.kind === 'extract' ? t('jobExtract', { name }) : t('jobApply', { name });
	}
</script>

{#if shown.length > 0}
	<section class="flex flex-col gap-2 rounded-xl border border-line bg-surface p-3">
		<p class="text-xs font-semibold tracking-wider text-faint uppercase">{t('jobs')}</p>
		{#each shown as job (job.id)}
			<div class="flex flex-col gap-1.5">
				<div class="flex min-w-0 items-center gap-2 text-sm">
					{#if job.state === 'running'}<LoaderCircle size={14} class="shrink-0 animate-spin text-accent" />
					{:else if job.state === 'done'}<CircleCheck size={14} class="shrink-0 text-success" />
					{:else}<CircleAlert size={14} class="shrink-0 text-danger" />{/if}
					<span class="min-w-0 truncate text-text" title={job.path}>{label(job)}</span>
					<span class="ml-auto shrink-0 text-xs text-muted">
						{#if job.state === 'running'}{job.progress === null ? '' : `${Math.round(job.progress * 100)} %`}
						{:else if job.state === 'done'}{t('jobDone')}
						{:else if job.state === 'cancelled'}{t('jobCancelled')}
						{:else}{t('jobFailed', { error: job.error ?? '' })}{/if}
					</span>
					{#if job.state === 'running' && canEdit}
						<Button variant="ghost" size="sm" title={t('cancel')} aria-label={t('cancel')} onclick={() => oncancel(job.id)}><X size={14} /></Button>
					{/if}
				</div>
				{#if job.state === 'running'}<Progress value={job.progress} />{/if}
			</div>
		{/each}
	</section>
{/if}
