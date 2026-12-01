<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { Check, ExternalLink, Hand, RotateCcw, Trash2, Undo2, Users, X } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import type { Detail } from '../api';
	import { usePage } from '../context';
	import CategoryIcon from './CategoryIcon.svelte';
	import StatusBadge from './StatusBadge.svelte';
	import Streams from './Streams.svelte';
	import Thread from './Thread.svelte';

	/** Report detail: item, actions by role and the comment thread with status changes. */
	let { id, onclose, onchanged }: { id: number; onclose: () => void; onchanged: () => void } = $props();

	const page = usePage();
	const { t, config } = page;

	let report = $state<Detail | null>(null);
	let busy = $state(false);
	/** Closing: `resolved` / `dismiss` with text. */
	let closing = $state<'resolved' | 'dismiss' | null>(null);
	let closeText = $state('');

	// the component is always for one report (the parent recreates it when `id` changes)
	untrack(() => page.api.get(id))
		.then((r) => (report = r))
		.catch((e) => {
			page.fail(e);
			onclose();
		});

	let mine = $derived(report?.created_by === config.user_id);
	let affected = $derived(report?.affected.includes(config.user_id) ?? false);
	let closed = $derived(report?.status === 'resolved' || report?.status === 'dismissed');
	let name = (userId: string | null) => (report ? page.name(report.users, userId) : '');

	/** Action that returns the current report; the list is then refreshed. */
	async function run(action: (reportId: number) => Promise<Detail>) {
		if (!report) return false;
		busy = true;
		try {
			report = await action(report.id);
			onchanged();
			return true;
		} catch (e) {
			page.fail(e);
			return false;
		} finally {
			busy = false;
		}
	}

	async function finish() {
		if (!closing) return;
		const resolved = closing === 'resolved';
		if (await run((r) => page.api.close(r, resolved, closeText))) {
			closing = null;
			closeText = '';
		}
	}

	async function remove() {
		if (!report) return;
		const withdraw = mine && !config.manager;
		const ok = await page.kinovna.confirm({
			title: t(withdraw ? 'withdrawTitle' : 'deleteTitle', { title: page.heading(report) }),
			message: t('deleteMessage'),
			confirm: t(withdraw ? 'withdraw' : 'delete'),
			danger: true
		});
		if (!ok) return;
		busy = true;
		try {
			await page.api.remove(report.id);
			onchanged();
			onclose();
		} catch (e) {
			page.fail(e);
		} finally {
			busy = false;
		}
	}

	async function removeComment(commentId: number) {
		const ok = await page.kinovna.confirm({
			title: t('deleteCommentTitle'),
			message: t('deleteCommentMessage'),
			confirm: t('delete'),
			danger: true
		});
		if (ok) await run((r) => page.api.deleteComment(r, commentId));
	}
</script>

<Modal title={report ? page.heading(report) : t('loading')} open closeLabel={t('close')} size="xl" onrequestclose={onclose}>
	{#if !report}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else}
		<div class="flex flex-col gap-5">
			<div class="flex gap-4">
				<CategoryIcon category={report.category} class="size-16" />
				<div class="flex min-w-0 flex-1 flex-col gap-1.5">
					<div class="flex flex-wrap items-center gap-2">
						<span class="font-semibold">{t(`category_${report.category}`)}</span>
						<StatusBadge status={report.status} />
						{#if !report.exists}<span class="text-xs font-semibold text-danger">{t('notInLibrary')}</span>{/if}
					</div>
					<p class="truncate text-xs text-muted">{page.subheading(report)}</p>
					<p class="text-sm text-muted">
						{t('reportedBy', { name: name(report.created_by) })} · {page.date(report.created_at)}
						{#if report.assignee}<br />{t('handledBy', { name: name(report.assignee) })}{/if}
						{#if report.affected.length}<br /><Users size={13} class="inline" /> {t('affectedHint', { count: report.affected.length })}: {report.affected.map(name).join(', ')}{/if}
					</p>
				</div>
			</div>

			<div class="flex flex-wrap gap-2">
				{#if report.exists}
					<Button variant="primary" onclick={() => page.openItem(report!)}><ExternalLink size={16} />{t('openTitle')}</Button>
				{/if}
				{#if !mine && !closed}
					<Button variant={affected ? 'secondary' : 'ghost'} disabled={busy} onclick={() => run((r) => page.api.affect(r, !affected))}>
						<Users size={16} />{t(affected ? 'notAffected' : 'affectedToo')}
					</Button>
				{/if}
				{#if config.manager}
					{#if !closed && report.assignee !== config.user_id}
						<Button disabled={busy} onclick={() => run(page.api.take)}><Hand size={16} />{t('take')}</Button>
					{/if}
					{#if report.status === 'in_progress'}
						<Button variant="ghost" disabled={busy} onclick={() => run(page.api.release)}><Undo2 size={16} />{t('release')}</Button>
					{/if}
					{#if !closed}
						<Button disabled={busy} onclick={() => (closing = 'resolved')}><Check size={16} />{t('markResolved')}</Button>
						<Button variant="danger" disabled={busy} onclick={() => (closing = 'dismiss')}><X size={16} />{t('dismiss')}</Button>
					{:else}
						<Button disabled={busy} onclick={() => run(page.api.reopen)}><RotateCcw size={16} />{t('reopen')}</Button>
					{/if}
				{/if}
				{#if config.manager || (mine && report.status === 'open')}
					<Button variant="ghost" disabled={busy} onclick={remove}><Trash2 size={16} />{t(config.manager ? 'delete' : 'withdraw')}</Button>
				{/if}
			</div>

			{#if closing}
				<div class="flex flex-col gap-2 rounded-xl border border-line bg-surface-2/50 p-3">
					<label class="text-xs font-medium text-muted" for="close-text">{t(closing === 'resolved' ? 'resolvedNote' : 'dismissReason')}</label>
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
							variant={closing === 'resolved' ? 'primary' : 'danger'}
							disabled={busy || (closing === 'dismiss' && !closeText.trim())}
							onclick={finish}
						>
							{t(closing === 'resolved' ? 'confirmResolved' : 'confirmDismiss')}
						</Button>
					</div>
				</div>
			{/if}

			<Streams streams={report.streams} users={report.users} />

			<Thread
				comments={report.comments}
				users={report.users}
				{busy}
				oncomment={(text) => run((r) => page.api.comment(r, text))}
				ondelete={removeComment}
			/>
		</div>
	{/if}
</Modal>
