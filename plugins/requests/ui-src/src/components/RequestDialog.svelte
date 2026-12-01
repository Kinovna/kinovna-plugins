<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { Check, ExternalLink, Hand, RotateCcw, Send, ThumbsUp, Trash2, Undo2, X } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import type { Comment, Detail } from '../api';
	import { usePage } from '../context';
	import Poster from './Poster.svelte';
	import StatusBadge from './StatusBadge.svelte';
	import TitleMeta from './TitleMeta.svelte';

	/** Request detail: title, actions by role and the comment thread with status changes. */
	let {
		id,
		onclose,
		onchanged
	}: { id: number; onclose: () => void; onchanged: () => void } = $props();

	const page = usePage();
	const { t, config } = page;

	let request = $state<Detail | null>(null);
	let busy = $state(false);
	let comment = $state('');
	/** Closing: `done` / `reject` with text. */
	let closing = $state<'done' | 'reject' | null>(null);
	let closeText = $state('');

	// the component is always for one request (the parent recreates it when `id` changes)
	untrack(() => page.api.get(id))
		.then((r) => (request = r))
		.catch((e) => {
			page.fail(e);
			onclose();
		});

	let mine = $derived(request?.created_by === config.user_id);
	let voted = $derived(request?.voters.includes(config.user_id) ?? false);
	let closed = $derived(request?.status === 'done' || request?.status === 'rejected');
	let name = (userId: string | null) => (request ? page.name(request.users, userId) : '');

	/** Action that returns the current request; the list is then refreshed. */
	async function run(action: () => Promise<Detail>) {
		busy = true;
		try {
			request = await action();
			onchanged();
			return true;
		} catch (e) {
			page.fail(e);
			return false;
		} finally {
			busy = false;
		}
	}

	async function sendComment() {
		if (!request || !comment.trim()) return;
		const requestId = request.id;
		if (await run(() => page.api.comment(requestId, comment))) comment = '';
	}

	async function finish() {
		if (!request || !closing) return;
		const requestId = request.id;
		if (await run(() => page.api.close(requestId, closing === 'done', closeText))) {
			closing = null;
			closeText = '';
		}
	}

	async function remove() {
		if (!request) return;
		const ok = await page.kinovna.confirm({
			title: t(mine && !config.manager ? 'withdrawTitle' : 'deleteTitle', { title: request.title }),
			message: t('deleteMessage'),
			confirm: t(mine && !config.manager ? 'withdraw' : 'delete'),
			danger: true
		});
		if (!ok) return;
		busy = true;
		try {
			await page.api.remove(request.id);
			onchanged();
			onclose();
		} catch (e) {
			page.fail(e);
		} finally {
			busy = false;
		}
	}

	async function removeComment(commentId: number) {
		if (!request) return;
		const ok = await page.kinovna.confirm({
			title: t('deleteCommentTitle'),
			message: t('deleteCommentMessage'),
			confirm: t('delete'),
			danger: true
		});
		const requestId = request.id;
		if (ok) await run(() => page.api.deleteComment(requestId, commentId));
	}
</script>

{#snippet deleteButton(c: Comment)}
	{#if (c.event === null || c.event === 'created') && (c.user_id === config.user_id || config.manager)}
		<button class="text-faint opacity-0 group-hover:opacity-100 focus:opacity-100 hover:text-danger" aria-label={t('deleteComment')} onclick={() => removeComment(c.id)}>
			<Trash2 size={14} />
		</button>
	{/if}
{/snippet}

<Modal title={request?.title ?? t('loading')} open closeLabel={t('close')} size="xl" onrequestclose={onclose}>
	{#if !request}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else}
		<div class="flex flex-col gap-5">
			<div class="flex gap-4">
				<Poster path={request.poster} alt={request.title} class="w-28" />
				<div class="flex min-w-0 flex-1 flex-col gap-2">
					<div class="flex flex-wrap items-center gap-2">
						<StatusBadge status={request.status} />
						{#if request.in_library}
							<span class="inline-flex items-center gap-1 text-xs font-semibold text-success"><Check size={14} />{t('inLibrary')}</span>
						{/if}
					</div>
					<TitleMeta title={request} />
					<p class="text-sm text-muted">
						{t('requestedBy', { name: name(request.created_by) })} · {page.date(request.created_at)}
						{#if request.assignee}<br />{t('handledBy', { name: name(request.assignee) })}{/if}
						{#if request.voters.length}<br />{t('votesHint', { count: request.voters.length })}: {request.voters.map(name).join(', ')}{/if}
					</p>
					{#if request.overview}<p class="line-clamp-4 text-sm text-text/90">{request.overview}</p>{/if}
				</div>
			</div>

			<div class="flex flex-wrap gap-2">
				{#if request.in_library}
					<Button variant="primary" onclick={() => page.kinovna.navigate(`/items/${request!.in_library}`)}>
						<ExternalLink size={16} />{t('openInLibrary')}
					</Button>
				{/if}
				{#if !mine && !closed}
					<Button variant={voted ? 'secondary' : 'ghost'} disabled={busy} onclick={() => run(() => page.api.vote(request!.id, !voted))}>
						<ThumbsUp size={16} />{t(voted ? 'dontWant' : 'wantToo')}
					</Button>
				{/if}
				{#if config.manager}
					{#if !closed && request.assignee !== config.user_id}
						<Button disabled={busy} onclick={() => run(() => page.api.take(request!.id))}><Hand size={16} />{t('take')}</Button>
					{/if}
					{#if request.status === 'in_progress'}
						<Button variant="ghost" disabled={busy} onclick={() => run(() => page.api.release(request!.id))}><Undo2 size={16} />{t('release')}</Button>
					{/if}
					{#if !closed}
						<Button disabled={busy} onclick={() => (closing = 'done')}><Check size={16} />{t('markDone')}</Button>
						<Button variant="danger" disabled={busy} onclick={() => (closing = 'reject')}><X size={16} />{t('reject')}</Button>
					{:else}
						<Button disabled={busy} onclick={() => run(() => page.api.reopen(request!.id))}><RotateCcw size={16} />{t('reopen')}</Button>
					{/if}
				{/if}
				{#if config.manager || (mine && request.status === 'open')}
					<Button variant="ghost" disabled={busy} onclick={remove}><Trash2 size={16} />{t(config.manager ? 'delete' : 'withdraw')}</Button>
				{/if}
			</div>

			{#if closing}
				<div class="flex flex-col gap-2 rounded-xl border border-line bg-surface-2/50 p-3">
					<label class="text-xs font-medium text-muted" for="close-text">{t(closing === 'done' ? 'doneNote' : 'rejectReason')}</label>
					<textarea
						id="close-text"
						bind:value={closeText}
						maxlength={2000}
						rows={2}
						class="w-full resize-y rounded-lg border border-line bg-surface p-2.5 text-sm text-text focus:border-accent focus:outline-none"
					></textarea>
					<div class="flex justify-end gap-2">
						<Button size="sm" variant="ghost" onclick={() => (closing = null)}>{t('cancel')}</Button>
						<Button
							size="sm"
							variant={closing === 'done' ? 'primary' : 'danger'}
							disabled={busy || (closing === 'reject' && !closeText.trim())}
							onclick={finish}
						>
							{t(closing === 'done' ? 'confirmDone' : 'confirmReject')}
						</Button>
					</div>
				</div>
			{/if}

			<section class="flex flex-col gap-3">
				<h3 class="text-sm font-semibold">{t('comments')}</h3>
				<ol class="flex flex-col gap-2">
					{#each request.comments as c (c.id)}
						{#if c.event}
							<li class="flex flex-col gap-1">
								<p class="text-xs text-muted">{t(`event_${c.event}`, { name: name(c.user_id) })} · {page.date(c.at)}</p>
								{#if c.text}
									<div class="group flex items-start gap-2 rounded-xl bg-surface-2 px-3 py-2">
										<p class="min-w-0 flex-1 text-sm whitespace-pre-wrap">{c.text}</p>
										{@render deleteButton(c)}
									</div>
								{/if}
							</li>
						{:else}
							<li class="group flex items-start gap-2 rounded-xl bg-surface-2 px-3 py-2">
								<div class="min-w-0 flex-1">
									<p class="text-xs text-muted"><span class="font-semibold text-text">{name(c.user_id)}</span> · {page.date(c.at)}</p>
									<p class="mt-0.5 text-sm whitespace-pre-wrap">{c.text}</p>
								</div>
								{@render deleteButton(c)}
							</li>
						{/if}
					{/each}
				</ol>
				<div class="flex items-end gap-2">
					<textarea
						bind:value={comment}
						maxlength={2000}
						rows={2}
						placeholder={t('commentPlaceholder')}
						aria-label={t('comment')}
						onkeydown={(e) => {
							if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) void sendComment();
						}}
						class="min-w-0 flex-1 resize-y rounded-lg border border-line bg-surface-2 p-2.5 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
					></textarea>
					<Button variant="primary" disabled={busy || !comment.trim()} onclick={sendComment}><Send size={16} />{t('comment')}</Button>
				</div>
			</section>
		</div>
	{/if}
</Modal>
