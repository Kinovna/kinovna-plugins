<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { Check } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { KINDS, SEVERITIES, type Detail, type Fields, type Kind, type Platform } from '../api';
	import { usePage } from '../context';
	import { KIND_LOOK } from '../kinds';
	import { field, label } from '../styles';
	import Chip from '@kinovna/plugin-ui/Chip.svelte';
	import Composer from './Composer.svelte';

	/**
	 * Bug form: new (with a description) or editing an existing one (`bug`). Saving is done by the parent
	 * (`onsubmit`); an error is shown and the form stays open.
	 */
	let {
		bug,
		users = {},
		platform = null,
		kind = 'bug',
		onsubmit,
		onclose
	}: {
		bug?: Detail;
		/** Users for mentions in the description. */
		users?: Record<string, string>;
		/** Preselected platform of a new bug. */
		platform?: Platform | null;
		/** Preselected kind of a new entry. */
		kind?: Kind;
		onsubmit: (fields: Fields, text: string, images: string[]) => Promise<void>;
		onclose: () => void;
	} = $props();

	const page = usePage();
	const { t, config } = page;

	// the form is created for one bug (the parent reopens it)
	let fields = $state<Fields>(
		untrack(() =>
			bug
				? { title: bug.title, kind: bug.kind, severity: bug.severity, platforms: bug.platforms.map((p) => p.platform), found_in: bug.found_in }
				: { title: '', kind, severity: 'normal', platforms: platform ? [platform] : [], found_in: null }
		)
	);
	let text = $state('');
	let images = $state<string[]>([]);
	let busy = $state(false);

	function toggle(id: Platform) {
		fields.platforms = fields.platforms.includes(id) ? fields.platforms.filter((p) => p !== id) : [...fields.platforms, id];
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			await onsubmit($state.snapshot(fields), text, $state.snapshot(images));
		} catch (error) {
			page.fail(error);
		} finally {
			busy = false;
		}
	}
</script>

<Modal title={bug ? t('formEdit', { id: bug.id }) : t('formNew')} open closeLabel={t('close')} onrequestclose={onclose}>
	<form id="bug-form" class="flex flex-col gap-4" onsubmit={submit}>
		<fieldset class="flex flex-col gap-1.5">
			<legend class={[label, 'mb-1.5']}>{t('fieldKind')}</legend>
			<div class="flex flex-wrap gap-1.5" role="radiogroup">
				{#each KINDS as k (k)}
					{@const Icon = KIND_LOOK[k].icon}
					<Chip outline role="radio" active={fields.kind === k} aria-checked={fields.kind === k} onclick={() => (fields.kind = k)}>
						<Icon size={14} />{t(`kind_${k}`)}
					</Chip>
				{/each}
			</div>
		</fieldset>

		<label class="flex flex-col gap-1.5">
			<span class={label}>{t('fieldTitle')}</span>
			<!-- svelte-ignore a11y_autofocus -->
			<input bind:value={fields.title} maxlength={200} required autofocus placeholder={t('fieldTitleHint')} class={field} />
		</label>

		<fieldset class="flex flex-col gap-1.5">
			<legend class={[label, 'mb-1.5']}>{t('fieldPlatforms')}</legend>
			<div class="flex flex-wrap gap-1.5">
				{#each config.platforms as p (p.id)}
					{@const on = fields.platforms.includes(p.id)}
					<Chip outline active={on} aria-pressed={on} onclick={() => toggle(p.id)}>
						{#if on}<Check size={14} />{/if}{p.name}
					</Chip>
				{/each}
			</div>
		</fieldset>

		<div class="grid gap-4 sm:grid-cols-2">
			<label class="flex flex-col gap-1.5">
				<span class={label}>{t('fieldSeverity')}</span>
				<select bind:value={fields.severity} class={field}>
					{#each SEVERITIES as s (s)}<option value={s}>{t(`severity_${s}`)}</option>{/each}
				</select>
			</label>
			<label class="flex flex-col gap-1.5">
				<span class={label}>{t('fieldFoundIn')}</span>
				<input
					value={fields.found_in ?? ''}
					oninput={(e) => (fields.found_in = e.currentTarget.value || null)}
					maxlength={40}
					placeholder={t('fieldFoundInHint')}
					class={field}
				/>
			</label>
		</div>

		{#if !bug}
			<div class="flex flex-col gap-1.5">
				<span class={label}>{t('fieldDescription')}</span>
				<Composer
					bind:value={text}
					bind:images
					{users}
					rows={6}
					label={t('fieldDescription')}
					placeholder={t('fieldDescriptionHint')}
					onsubmit={() => document.querySelector<HTMLFormElement>('#bug-form')?.requestSubmit()}
				/>
				<p class="text-xs text-faint">{t('composerHint')}</p>
			</div>
		{/if}
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={onclose}>{t('cancel')}</Button>
		<Button variant="primary" type="submit" form="bug-form" disabled={busy || !fields.title.trim() || !fields.platforms.length}>
			{t(bug ? 'save' : 'create')}
		</Button>
	{/snippet}
</Modal>
