<script lang="ts">
	import { CheckCheck, CircleAlert, CircleCheck, Clock, FolderOpen, LoaderCircle, Trash2, X } from '@lucide/svelte';
	import type { StorageRoot } from '@kinovna/plugin-ui/files';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import type { Job, Leftover } from '../api';
	import type { Translate } from '../texts';

	/** Merge queue: waiting, running and finished (what stayed in place and errors). */
	let {
		t,
		jobs,
		roots,
		canMerge,
		oncancel,
		onclear,
		onopen,
		ondelete,
		listed,
		ondismiss
	}: {
		t: Translate;
		jobs: Job[];
		roots: Map<string, StorageRoot>;
		canMerge: boolean;
		oncancel: (id: number) => void;
		onclear: () => void;
		/** Opens the path in Files. */
		onopen: (rootId: string, path: string) => void;
		/** Deletes task leftovers (without `items`, all). */
		ondelete: (job: Job, items?: Leftover[]) => void;
		/** Titles that are still in the list (a finished merge can be marked as done manually). */
		listed: Set<string>;
		ondismiss: (job: Job) => void;
	} = $props();

	let finished = $derived(jobs.some((j) => j.state !== 'queued' && j.state !== 'running'));

	function status(job: Job) {
		const moved = String(job.moved);
		const deleted = String(job.deleted);
		const dedupe = job.mode === 'dedupe';
		switch (job.state) {
			case 'queued':
				return t('jobQueued');
			case 'running':
				return dedupe ? t('jobDeleting') : t('jobRunning');
			case 'done':
				return dedupe ? t('dedupeDone', { deleted }) : t('jobDone', { moved });
			case 'cancelled':
				return dedupe ? t('dedupeCancelled', { deleted }) : t('jobCancelled', { moved });
			default:
				return dedupe ? t('dedupeFailed', { deleted }) : t('jobFailed', { moved });
		}
	}
</script>

{#if jobs.length > 0}
	<section class="flex flex-col gap-2 rounded-xl border border-line bg-surface p-3">
		<div class="flex items-center gap-2">
			<p class="text-xs font-semibold tracking-wider text-faint uppercase">{t('jobs')}</p>
			{#if finished && canMerge}<Button size="sm" variant="ghost" class="ml-auto" onclick={onclear}>{t('clearJobs')}</Button>{/if}
		</div>
		<ul class="flex max-h-80 flex-col gap-2 overflow-y-auto">
			{#each jobs as job (job.id)}
				<li class="flex flex-col gap-1">
					<div class="flex min-w-0 items-center gap-2 text-sm">
						{#if job.state === 'running'}<LoaderCircle size={14} class="shrink-0 animate-spin text-accent" />
						{:else if job.state === 'queued'}<Clock size={14} class="shrink-0 text-muted" />
						{:else if job.state === 'done' && job.skipped.length === 0}<CircleCheck size={14} class="shrink-0 text-success" />
						{:else}<CircleAlert size={14} class={['shrink-0', job.state === 'done' ? 'text-accent' : 'text-danger']} />{/if}
						<span class="min-w-0 truncate text-text">{job.title}</span>
						<span class="shrink-0 text-xs text-faint">→ {roots.get(job.target)?.name ?? '?'}</span>
						<span class="ml-auto shrink-0 text-xs text-muted">{status(job)}</span>
						{#if job.state !== 'running' && job.state !== 'queued' && listed.has(job.key) && canMerge}
							<Button variant="ghost" size="sm" class="text-success" title={t('dismiss')} aria-label={t('dismiss')} onclick={() => ondismiss(job)}><CheckCheck size={14} /></Button>
						{/if}
						{#if (job.state === 'running' || job.state === 'queued') && canMerge}
							<Button variant="ghost" size="sm" title={t('cancel')} aria-label={t('cancel')} onclick={() => oncancel(job.id)}><X size={14} /></Button>
						{/if}
					</div>
					{#if job.current}<p class="ml-6 truncate font-mono text-xs text-faint" title={job.current}>{job.current}</p>{/if}
					{#if job.skipped.length > 0}
						<details class="ml-6 text-xs text-accent">
							<summary class="cursor-pointer">{t('jobSkipped', { count: job.skipped.length })}</summary>
							{#if canMerge && job.skipped.length > 1}
								<Button size="sm" variant="danger" class="mt-1" onclick={() => ondelete(job)}><Trash2 size={12} />{t('deleteAll', { count: job.skipped.length })}</Button>
							{/if}
							<ul class="mt-1 flex flex-col gap-0.5">
								{#each job.skipped as leftover (`${leftover.root_id}/${leftover.path}`)}
									<li class="flex items-center gap-1">
										<span class="min-w-0 flex-1 font-mono break-all text-faint">{roots.get(leftover.root_id)?.name ?? '?'}: {leftover.path}</span>
										<Button size="sm" variant="ghost" title={t('openInFiles')} aria-label={t('openInFiles')} onclick={() => onopen(leftover.root_id, leftover.path)}><FolderOpen size={12} /></Button>
										{#if canMerge}
											<Button size="sm" variant="ghost" class="text-danger" title={t('deleteLeftover')} aria-label={t('deleteLeftover')} onclick={() => ondelete(job, [leftover])}><Trash2 size={12} /></Button>
										{/if}
									</li>
								{/each}
							</ul>
						</details>
					{/if}
					{#if job.errors.length > 0}
						<details class="ml-6 text-xs text-danger" open>
							<summary class="cursor-pointer">{t('jobErrors', { count: job.errors.length })}</summary>
							<ul class="mt-1 flex flex-col gap-0.5 font-mono">{#each job.errors as error, i (i)}<li class="break-all">{error}</li>{/each}</ul>
						</details>
					{/if}
				</li>
			{/each}
		</ul>
	</section>
{/if}
