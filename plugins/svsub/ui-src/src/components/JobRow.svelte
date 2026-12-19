<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import ProgressBar from '@kinovna/plugin-ui/ProgressBar.svelte';
	import { ArrowRight, ExternalLink, Info, RotateCcw, Trash2 } from '@lucide/svelte';
	import type { Job } from '../api';
	import type { Translate } from '../texts';
	import StatusBadge from './StatusBadge.svelte';

	let {
		job,
		t,
		date,
		busy,
		onretry,
		onremove,
		onopen
	}: {
		job: Job;
		t: Translate;
		date: (iso: string) => string;
		busy: boolean;
		onretry: () => void;
		onremove: () => void;
		onopen: () => void;
	} = $props();

	const name = (path: string) => path.split('/').pop() ?? path;
	let active = $derived(job.status === 'queued' || job.status === 'uploading' || job.status === 'translating');
	let tone = $derived<'accent' | 'success' | 'danger'>(job.status === 'done' ? 'success' : job.status === 'error' ? 'danger' : 'accent');
</script>

<li class="flex flex-col gap-2 rounded-xl border border-line bg-surface p-3">
	<div class="flex flex-wrap items-center gap-2">
		<p class="min-w-0 flex-1 truncate font-semibold">{job.title}</p>
		<StatusBadge status={job.status} {t} />
		<span class="rounded-full bg-surface-2 px-2 py-0.5 text-xs font-semibold uppercase text-muted">{job.provider} → {job.target_lang}</span>
	</div>

	<p class="flex min-w-0 items-center gap-1.5 text-xs text-muted">
		<span class="truncate" title={job.source_path}>{name(job.source_path)}</span>
		<ArrowRight size={12} class="shrink-0" />
		<span class="truncate" title={job.output_path}>{name(job.output_path)}</span>
	</p>

	{#if active || job.status === 'done'}
		<div class="flex items-center gap-3">
			<div class="flex-1"><ProgressBar value={job.progress} {tone} size="sm" /></div>
			<span class="shrink-0 text-xs tabular-nums text-muted">
				{#if job.cue_count}{t('lines', { done: job.translated_count ?? 0, total: job.cue_count })}{:else}{job.progress} %{/if}
			</span>
		</div>
	{/if}

	{#if job.message}
		<p class={['flex items-start gap-1.5 text-sm', job.status === 'error' ? 'text-danger' : 'text-muted']}>
			<Info size={14} class="mt-0.5 shrink-0" />{job.message}
		</p>
	{/if}
	{#if job.stored && job.status === 'done'}
		<p class="text-xs text-info">{t('storedHint')}</p>
	{/if}

	<div class="flex flex-wrap items-center justify-between gap-2">
		<p class="text-xs text-faint">
			{date(job.created_at)}{#if job.finished_at}&nbsp;→ {date(job.finished_at)}{/if}
			{#if job.user}&nbsp;· {t('owner', { name: job.user })}{/if}
		</p>
		<div class="flex gap-1.5">
			<Button variant="ghost" size="sm" onclick={onopen}><ExternalLink size={14} />{t('openTitle')}</Button>
			{#if job.status === 'error'}
				<Button variant="secondary" size="sm" disabled={busy} onclick={onretry}><RotateCcw size={14} />{t('retry')}</Button>
			{/if}
			{#if !active || job.status === 'queued'}
				<Button variant="danger" size="sm" disabled={busy} onclick={onremove}><Trash2 size={14} />{t('remove')}</Button>
			{/if}
		</div>
	</div>
</li>
