<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { Check, CircleAlert, LoaderCircle, Play, Trash2, TriangleAlert, Wand, X } from '@lucide/svelte';
	import type { Action } from '../api';
	import type { Translate } from '../texts';

	/** Change proposed by the assistant: runs only after the user confirms it. */
	let {
		action,
		t,
		disabled,
		onresolve
	}: { action: Action; t: Translate; disabled: boolean; onresolve: (confirm: boolean) => void } = $props();

	let total = $derived(action.requests?.length || 1);
	let succeeded = $derived(action.results?.filter((r) => r.ok).length ?? 0);
</script>

<div class="flex flex-col gap-2 rounded-xl border border-accent/40 bg-accent/5 p-3">
	<div class="flex items-start gap-2">
		<Wand size={16} class="mt-0.5 shrink-0 text-accent" />
		<div class="min-w-0 flex-1">
			<p class="font-semibold">{action.label}</p>
			{#if action.reason}<p class="text-sm text-muted">{action.reason}</p>{/if}
			{#if action.requests?.length}
				<details class="mt-1" open={action.status === 'pending' || action.status === 'partial'}>
					<summary class="cursor-pointer text-xs text-faint">{t('actionRequests', { count: action.requests.length })}</summary>
					<ul class="mt-1 flex max-h-60 flex-col gap-1 overflow-y-auto">
						{#each action.requests as request, i (i)}
							{@const result = action.results?.[i]}
							<li class="rounded-md bg-surface-2 px-2 py-1 font-mono text-xs">
								<span class={request.method === 'DELETE' ? 'text-danger' : 'text-accent'}>{request.method}</span>
								<span class="break-all">{request.path}</span>
								{#if result?.ok}<Check size={12} class="inline text-success" />{/if}
								{#if result?.error}<p class="break-words text-danger">{result.error}</p>{/if}
								{#if request.body !== undefined && request.body !== null}
									<pre class="mt-0.5 whitespace-pre-wrap break-all text-faint">{JSON.stringify(request.body, null, 2)}</pre>
								{/if}
							</li>
						{/each}
					</ul>
				</details>
			{:else}
				<p class="mt-0.5 font-mono text-xs text-faint">{action.op} · {action.target}</p>
			{/if}
		</div>
	</div>
	{#if action.deletes && (action.status === 'pending' || action.status === 'running')}
		<p class="flex items-center gap-1.5 text-sm text-danger"><Trash2 size={14} class="shrink-0" />{t('actionDeletes', { count: action.deletes })}</p>
	{/if}
	{#if action.status === 'pending'}
		<div class="flex gap-2">
			<Button variant="primary" size="sm" {disabled} onclick={() => onresolve(true)}><Play size={14} />{t('confirm')}</Button>
			<Button variant="ghost" size="sm" {disabled} onclick={() => onresolve(false)}><X size={14} />{t('dismiss')}</Button>
		</div>
	{:else if action.status === 'done'}
		<p class="flex items-center gap-1.5 text-sm text-success"><Check size={14} />{t('actionDone')}</p>
	{:else if action.status === 'running'}
		<p class="flex items-center gap-1.5 text-sm text-muted">
			<LoaderCircle size={14} class="animate-spin" />{t('actionRunning', { done: action.results?.length ?? 0, count: total })}
		</p>
	{:else if action.status === 'partial'}
		<p class="flex items-center gap-1.5 text-sm text-warning">
			<TriangleAlert size={14} />{t('actionPartial', { done: succeeded, count: total })}
		</p>
	{:else if action.status === 'failed'}
		<p class="flex items-center gap-1.5 text-sm text-danger">
			<CircleAlert size={14} />{t('actionFailed', { error: action.result ?? '' })}
		</p>
	{:else}
		<p class="text-sm text-faint">{t('actionDismissed')}</p>
	{/if}
</div>
