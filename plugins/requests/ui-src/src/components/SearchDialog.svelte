<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { Check, ExternalLink, LoaderCircle, Plus, Search, Users } from '@lucide/svelte';
	import type { Found } from '../api';
	import { usePage } from '../context';
	import Poster from './Poster.svelte';
	import TitleMeta from './TitleMeta.svelte';

	/** Searching for a title on TMDB and sending a request (or joining an existing one). */
	let {
		open = $bindable(false),
		onopenrequest,
		oncreated
	}: { open?: boolean; onopenrequest: (id: number) => void; oncreated: (id: number) => void } = $props();

	const page = usePage();
	const { t } = page;

	let query = $state('');
	let results = $state<Found[] | null>(null);
	let searching = $state(false);
	/** Selected title the note is written for. */
	let chosen = $state<Found | null>(null);
	let note = $state('');
	let sending = $state(false);

	// searches a moment after typing stops; an older response does not overwrite a newer one
	let generation = 0;
	let timer: ReturnType<typeof setTimeout> | undefined;
	function search() {
		const q = query.trim();
		const current = ++generation;
		clearTimeout(timer);
		chosen = null;
		if (q.length < 2) {
			results = null;
			searching = false;
			return;
		}
		searching = true;
		timer = setTimeout(async () => {
			try {
				const found = await page.api.search(q);
				if (current === generation) results = found;
			} catch (e) {
				if (current === generation) {
					results = [];
					page.fail(e);
				}
			} finally {
				if (current === generation) searching = false;
			}
		}, 400);
	}

	function choose(found: Found) {
		chosen = found;
		note = '';
	}

	async function send() {
		if (!chosen) return;
		sending = true;
		try {
			const { in_library: _l, request: _r, ...title } = chosen;
			const result = await page.api.create(title, note);
			page.kinovna.toast(t(result.joined ? 'joined' : 'created', { title: chosen.title }), 'success');
			open = false;
			query = '';
			results = null;
			oncreated(result.id);
		} catch (e) {
			page.fail(e);
		} finally {
			sending = false;
		}
	}
</script>

<Modal title={t('searchTitle')} bind:open closeLabel={t('close')} size="xl">
	<div class="flex flex-col gap-4">
		<label class="relative block">
			<Search size={18} class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-faint" />
			<input
				bind:value={query}
				oninput={search}
				{@attach (node) => node.focus()}
				disabled={!page.config.search}
				maxlength={200}
				placeholder={t('searchPlaceholder')}
				class="w-full rounded-xl border border-line bg-surface-2 py-3 pr-10 pl-10 text-base text-text placeholder:text-faint focus:border-accent focus:outline-none disabled:opacity-50"
			/>
			{#if searching}
				<LoaderCircle size={18} class="absolute top-1/2 right-3 -translate-y-1/2 animate-spin text-muted" />
			{/if}
		</label>

		{#if !page.config.search}
			<p class="rounded-xl border border-line bg-surface-2 p-4 text-sm text-muted">{t('searchOff')}</p>
		{:else if results === null}
			<p class="text-sm text-muted">{t('searchHint')}</p>
		{:else if results.length === 0 && !searching}
			<p class="text-sm text-muted">{t('searchEmpty')}</p>
		{:else}
			<ul class="flex flex-col gap-2">
				{#each results as found (`${found.kind}-${found.tmdb_id}`)}
					{@const selected = chosen?.kind === found.kind && chosen?.tmdb_id === found.tmdb_id}
					<li class={['rounded-xl border bg-surface-2/50 p-3', selected ? 'border-accent' : 'border-line']}>
						<div class="flex gap-3">
							<Poster path={found.poster} alt={found.title} />
							<div class="min-w-0 flex-1">
								<p class="truncate font-semibold">{found.title}</p>
								<TitleMeta title={found} />
								{#if found.overview}<p class="mt-1 line-clamp-2 text-xs text-muted">{found.overview}</p>{/if}
							</div>
							<div class="flex shrink-0 flex-col items-end justify-center gap-2">
								{#if found.in_library}
									<span class="inline-flex items-center gap-1 text-xs font-semibold text-success"><Check size={14} />{t('inLibrary')}</span>
									<Button size="sm" onclick={() => page.kinovna.navigate(`/items/${found.in_library}`)}>
										<ExternalLink size={14} />{t('open')}
									</Button>
								{:else if found.request}
									<span class="text-xs font-semibold text-accent">{t('alreadyRequested')}</span>
									<div class="flex gap-2">
										<Button size="sm" variant="ghost" onclick={() => onopenrequest(found.request!.id)}>{t('open')}</Button>
										<Button size="sm" onclick={() => choose(found)}><Users size={14} />{t('joinRequest')}</Button>
									</div>
								{:else}
									<Button size="sm" variant="primary" onclick={() => choose(found)}><Plus size={14} />{t('request')}</Button>
								{/if}
							</div>
						</div>
						{#if selected}
							<div class="mt-3 flex flex-col gap-2 border-t border-line pt-3">
								<label class="text-xs font-medium text-muted" for="note">{t('note')}</label>
								<textarea
									id="note"
									bind:value={note}
									maxlength={2000}
									rows={2}
									placeholder={t('notePlaceholder')}
									class="w-full resize-y rounded-lg border border-line bg-surface p-2.5 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
								></textarea>
								<div class="flex justify-end gap-2">
									<Button size="sm" variant="ghost" onclick={() => (chosen = null)}>{t('cancel')}</Button>
									<Button size="sm" variant="primary" disabled={sending} onclick={send}>
										{t(found.request ? 'joinRequest' : 'send')}
									</Button>
								</div>
							</div>
						{/if}
					</li>
				{/each}
			</ul>
		{/if}
	</div>
</Modal>
