<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { Bell, BellOff, Hand, Pencil, Trash2, Undo2, Users } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { isDone, type Detail } from '../api';
	import { usePage } from '../context';
	import BugForm from './BugForm.svelte';
	import KindBadge from './KindBadge.svelte';
	import PlatformStates from './PlatformStates.svelte';
	import SeverityIcon from './SeverityIcon.svelte';
	import StatusBadge from './StatusBadge.svelte';
	import Thread from './Thread.svelte';

	/** Bug detail: data, status per platform, actions by role and the comment thread. */
	let { id, onclose, onchanged }: { id: number; onclose: () => void; onchanged: () => void } = $props();

	const page = usePage();
	const { t, config } = page;

	let bug = $state<Detail | null>(null);
	let busy = $state(false);
	let editing = $state(false);

	// the component is always for one bug (the parent recreates it when `id` changes)
	untrack(() => page.api.get(id))
		.then((b) => (bug = b))
		.catch((e) => {
			page.fail(e);
			onclose();
		});

	/** New messages from others are loaded continuously (a conversation without reloading the page). */
	const POLL_MS = 15_000;

	$effect(() => {
		const timer = setInterval(async () => {
			if (busy || editing || document.hidden || !bug) return;
			try {
				const fresh = await page.api.get(bug.id);
				// own action may have finished in the meantime; an older response does not overwrite it
				if (busy || !bug) return;
				const grew = fresh.comments.length !== bug.comments.length;
				bug = fresh;
				if (grew) onchanged();
			} catch {
				// connection dropout: retried in the next round
			}
		}, POLL_MS);
		return () => clearInterval(timer);
	});

	let mine = $derived(bug?.created_by === config.user_id);
	let affected = $derived(bug?.affected.includes(config.user_id) ?? false);
	let done = $derived(bug ? isDone(bug.status) : false);
	/** Nobody is working on it (the author may edit and withdraw it). */
	let untouched = $derived(bug ? bug.assignee === null && bug.platforms.every((p) => p.status === 'open') : false);
	let name = (userId: string | null) => (bug ? page.name(bug.users, userId) : '');

	/** Action that returns the current bug; the list is then refreshed. */
	async function run(action: (bugId: number) => Promise<Detail>) {
		if (!bug) return false;
		busy = true;
		try {
			bug = await action(bug.id);
			onchanged();
			return true;
		} catch (e) {
			page.fail(e);
			return false;
		} finally {
			busy = false;
		}
	}

	async function remove() {
		if (!bug) return;
		const withdraw = !config.manager;
		const ok = await page.kinovna.confirm({
			title: t(withdraw ? 'withdrawTitle' : 'deleteTitle', { id: bug.id }),
			message: t('deleteMessage'),
			confirm: t(withdraw ? 'withdraw' : 'delete'),
			danger: true
		});
		if (!ok) return;
		busy = true;
		try {
			await page.api.remove(bug.id);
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
		if (ok) await run((b) => page.api.deleteComment(b, commentId));
	}
</script>

<Modal title={bug ? `#${bug.id} ${bug.title}` : t('loading')} open closeLabel={t('close')} size="xl" onrequestclose={onclose}>
	{#if !bug}
		<p class="text-sm text-muted">{t('loading')}</p>
	{:else}
		<div class="flex flex-col gap-5">
			<div class="flex gap-4">
				<SeverityIcon severity={bug.severity} class="size-14" />
				<div class="flex min-w-0 flex-1 flex-col gap-1.5">
					<div class="flex flex-wrap items-center gap-2">
						<span class="font-semibold">{t(`severity_${bug.severity}`)}</span>
						<KindBadge kind={bug.kind} />
						<StatusBadge status={bug.status} kind={bug.kind} />
					</div>
					<p class="text-sm text-muted">
						{t('reportedBy', { name: name(bug.created_by) })} · {page.date(bug.created_at)}
						{#if bug.found_in}<br />{t('foundIn', { version: bug.found_in })}{/if}
						{#if bug.assignee}<br />{t('handledBy', { name: name(bug.assignee) })}{/if}
						{#if bug.affected.length}<br /><Users size={13} class="inline" /> {t('affectedHint', { count: bug.affected.length })}: {bug.affected.map(name).join(', ')}{/if}
					</p>
				</div>
			</div>

			<div class="flex flex-wrap gap-2">
				{#if !mine && !done}
					<Button variant={affected ? 'secondary' : 'ghost'} disabled={busy} onclick={() => run((b) => page.api.affect(b, !affected))}>
						<Users size={16} />{bug.kind === 'bug' ? t(affected ? 'notAffected' : 'affectedToo') : t(affected ? 'notWanted' : 'wantToo')}
					</Button>
				{/if}
				{#if config.manager}
					{#if !done && bug.assignee !== config.user_id}
						<Button disabled={busy} onclick={() => run(page.api.take)}><Hand size={16} />{t('take')}</Button>
					{/if}
					{#if bug.assignee}
						<Button variant="ghost" disabled={busy} onclick={() => run(page.api.release)}><Undo2 size={16} />{t('release')}</Button>
					{/if}
				{/if}
				<Button
					variant={bug.following ? 'secondary' : 'ghost'}
					disabled={busy}
					title={t(bug.following ? 'unwatchHint' : 'watchHint')}
					onclick={() => run((b) => page.api.watch(b, !bug!.following))}
				>
					{#if bug.following}<Bell size={16} />{:else}<BellOff size={16} />{/if}{t(bug.following ? 'unwatch' : 'watch')}
				</Button>
				{#if config.manager || (mine && untouched)}
					<Button variant="ghost" disabled={busy} onclick={() => (editing = true)}><Pencil size={16} />{t('edit')}</Button>
					<Button variant="ghost" disabled={busy} onclick={remove}><Trash2 size={16} />{t(config.manager ? 'delete' : 'withdraw')}</Button>
				{/if}
			</div>

			<PlatformStates platforms={bug.platforms} kind={bug.kind} {busy} onchange={(change) => run((b) => page.api.status(b, change))} />

			<Thread
				comments={bug.comments}
				kind={bug.kind}
				users={bug.users}
				{busy}
				oncomment={(text, replyTo, images) => run((b) => page.api.comment(b, text, replyTo, images))}
				onedit={(commentId, text) => run((b) => page.api.editComment(b, commentId, text))}
				ondelete={removeComment}
			/>
		</div>
	{/if}
</Modal>

{#if editing && bug}
	<BugForm
		{bug}
		onclose={() => (editing = false)}
		onsubmit={async (fields) => {
			bug = await page.api.edit(bug!.id, fields);
			editing = false;
			onchanged();
		}}
	/>
{/if}
