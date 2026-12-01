<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { Pencil } from '@lucide/svelte';
	import { STATUSES, isDone, type Kind, type Platform, type PlatformState, type StatusChange } from '../api';
	import { usePage } from '../context';
	import { field, label } from '../styles';
	import Chip from '@kinovna/plugin-ui/Chip.svelte';
	import StatusBadge from './StatusBadge.svelte';

	/** Bug status on each platform; a developer changes it on one or on all unresolved. */
	let {
		platforms,
		kind,
		busy,
		onchange
	}: {
		platforms: PlatformState[];
		kind: Kind;
		busy: boolean;
		/** Status change; `true` = succeeded (the editor closes). */
		onchange: (change: StatusChange) => Promise<boolean>;
	} = $props();

	const page = usePage();
	const { t, config } = page;

	/** Change in progress (`null` = editor closed). */
	let editing = $state<StatusChange | null>(null);
	let anyOpen = $derived(platforms.some((p) => !isDone(p.status)));
	let reasonMissing = $derived(editing?.status === 'wont_fix' && !editing.text.trim());

	function edit(platform: Platform | null) {
		const current = platforms.find((p) => p.platform === platform);
		editing = { platform, status: current?.status === 'open' ? 'in_progress' : 'fixed', version: current?.version ?? '', text: '' };
	}

	async function save() {
		if (editing && (await onchange($state.snapshot(editing)))) editing = null;
	}
</script>

<section class="flex flex-col gap-2">
	<div class="flex items-center justify-between gap-2">
		<h3 class="text-sm font-semibold">{t('platforms')}</h3>
		{#if config.manager && anyOpen && platforms.length > 1}
			<Button size="sm" variant="ghost" disabled={busy} onclick={() => edit(null)}>{t('changeAll')}</Button>
		{/if}
	</div>
	<ul class="flex flex-col divide-y divide-line overflow-hidden rounded-xl border border-line">
		{#each platforms as p (p.platform)}
			<li class="flex items-center gap-3 bg-surface px-3 py-2">
				<span class="w-28 shrink-0 text-sm font-semibold">{page.platform(p.platform)}</span>
				<StatusBadge status={p.status} {kind} />
				<span class="min-w-0 flex-1 truncate text-xs text-muted">
					{#if p.version}{page.doneIn(p.version, kind)} · {/if}{page.date(p.updated_at)}
				</span>
				{#if config.manager}
					<button
						class="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-50"
						disabled={busy}
						aria-label={`${t('changeStatus')}: ${page.platform(p.platform)}`}
						title={t('changeStatus')}
						onclick={() => edit(p.platform)}
					>
						<Pencil size={14} />
					</button>
				{/if}
			</li>
		{/each}
	</ul>

	{#if editing}
		<form
			class="flex flex-col gap-3 rounded-xl border border-line bg-surface-2/50 p-3"
			onsubmit={(e) => {
				e.preventDefault();
				void save();
			}}
		>
			<label class="flex flex-col gap-1.5">
				<span class={label}>{t('statusTarget')}</span>
				<select bind:value={editing.platform} class={field}>
					{#if anyOpen}<option value={null}>{t('statusAllOpen')}</option>{/if}
					{#each platforms as p (p.platform)}<option value={p.platform}>{page.platform(p.platform)}</option>{/each}
				</select>
			</label>
			<div class="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t('changeStatus')}>
				{#each STATUSES as s (s)}
					<Chip outline role="radio" active={editing.status === s} aria-checked={editing.status === s} onclick={() => editing && (editing.status = s)}>
						{page.status(s, kind)}
					</Chip>
				{/each}
			</div>
			{#if editing.status === 'fixed'}
				<label class="flex flex-col gap-1.5">
					<span class={label}>{t('statusVersion')}</span>
					<input bind:value={editing.version} maxlength={40} placeholder={t('fieldFoundInHint')} class={field} />
				</label>
			{/if}
			<label class="flex flex-col gap-1.5">
				<span class={label}>{t(editing.status === 'wont_fix' ? 'statusReason' : 'statusNote')}</span>
				<textarea bind:value={editing.text} maxlength={4000} rows={2} class={[field, 'resize-y']}></textarea>
			</label>
			<div class="flex justify-end gap-2">
				<Button size="sm" variant="ghost" onclick={() => (editing = null)}>{t('cancel')}</Button>
				<Button size="sm" variant={editing.status === 'wont_fix' ? 'danger' : 'primary'} type="submit" disabled={busy || reasonMissing}>
					{t('confirmStatus')}
				</Button>
			</div>
		</form>
	{/if}
</section>

