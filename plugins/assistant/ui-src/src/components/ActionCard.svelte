<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { Check, CircleAlert, Play, Wand, X } from '@lucide/svelte';
	import type { Action } from '../api';
	import type { Translate } from '../texts';

	/** Change proposed by the assistant: runs only after the user confirms it. */
	let {
		action,
		t,
		disabled,
		onresolve
	}: { action: Action; t: Translate; disabled: boolean; onresolve: (confirm: boolean) => void } = $props();
</script>

<div class="flex flex-col gap-2 rounded-xl border border-accent/40 bg-accent/5 p-3">
	<div class="flex items-start gap-2">
		<Wand size={16} class="mt-0.5 shrink-0 text-accent" />
		<div class="min-w-0 flex-1">
			<p class="font-semibold">{action.label}</p>
			{#if action.reason}<p class="text-sm text-muted">{action.reason}</p>{/if}
			<p class="mt-0.5 font-mono text-xs text-faint">{action.op} · {action.target}</p>
		</div>
	</div>
	{#if action.status === 'pending'}
		<div class="flex gap-2">
			<Button variant="primary" size="sm" {disabled} onclick={() => onresolve(true)}><Play size={14} />{t('confirm')}</Button>
			<Button variant="ghost" size="sm" {disabled} onclick={() => onresolve(false)}><X size={14} />{t('dismiss')}</Button>
		</div>
	{:else if action.status === 'done'}
		<p class="flex items-center gap-1.5 text-sm text-success"><Check size={14} />{t('actionDone')}</p>
	{:else if action.status === 'failed'}
		<p class="flex items-center gap-1.5 text-sm text-danger">
			<CircleAlert size={14} />{t('actionFailed', { error: action.result ?? '' })}
		</p>
	{:else}
		<p class="text-sm text-faint">{t('actionDismissed')}</p>
	{/if}
</div>
