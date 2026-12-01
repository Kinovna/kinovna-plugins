<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { CircleAlert, CircleCheck, Download, LoaderCircle, PackageOpen } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { baseName, type ExtractorStatus, type filesApi } from '../api';
	import type { Translate } from '../texts';

	/** Extracting archives: into a new folder named after the archive, or next to it; password; 7-Zip. */
	let {
		t,
		api,
		paths,
		open = $bindable(false),
		onsubmit,
		onerror
	}: {
		t: Translate;
		api: ReturnType<typeof filesApi>;
		paths: string[];
		open?: boolean;
		onsubmit: (intoFolder: boolean, password: string) => Promise<void>;
		onerror: (e: unknown) => void;
	} = $props();

	let intoFolder = $state(true);
	let password = $state('');
	let busy = $state(false);
	let installing = $state(false);
	let status = $state.raw<ExtractorStatus | null>(null);

	/** Folder name as in the plugin (without archive and part extensions). */
	function folderName(path: string): string {
		const name = baseName(path);
		const stem = name
			.replace(/\.\d{3}$/, '')
			.replace(/(\.(zip|rar|7z|gz|tgz|xz|bz2|tar))+$/i, '')
			.replace(/\.part\d+$/i, '')
			.trim();
		return stem || name;
	}

	function load(_node: HTMLElement) {
		untrack(() => {
			void (async () => {
				try {
					status = await api.extractor();
				} catch (e) {
					onerror(e);
				}
			})();
		});
	}

	async function install() {
		installing = true;
		try {
			status = await api.installExtractor();
		} catch (e) {
			onerror(e);
		} finally {
			installing = false;
		}
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (busy || !status?.found) return;
		busy = true;
		try {
			await onsubmit(intoFolder, password);
			open = false;
		} catch {
			// the error was shown by the parent, the dialog stays open
		} finally {
			busy = false;
		}
	}
</script>

<Modal title={paths.length === 1 ? t('extractTitle') : t('extractTitleMany', { count: String(paths.length) })} bind:open closeLabel={t('cancel')}>
	<form id="extract-form" class="flex flex-col gap-4 text-sm" onsubmit={submit} {@attach load}>
		{#if paths.length === 1}
			<p class="flex min-w-0 items-center gap-2 font-medium text-text"><PackageOpen size={16} class="shrink-0 text-accent" /><span class="truncate">{baseName(paths[0])}</span></p>
		{/if}

		{#if !status}
			<p class="flex items-center gap-2 text-muted"><LoaderCircle size={14} class="animate-spin text-accent" />{t('extractorChecking')}</p>
		{:else if !status.found}
			<div class="flex flex-col gap-2 rounded-lg border border-accent/40 bg-accent/8 px-3 py-2">
				<p class="flex items-start gap-2 text-text"><CircleAlert size={16} class="mt-0.5 shrink-0 text-accent" />{t('extractorMissing')}</p>
				{#if status.can_install}
					<Button size="sm" class="w-fit" disabled={installing} onclick={install}>
						{#if installing}<LoaderCircle size={14} class="animate-spin" />{:else}<Download size={14} />{/if}{t('extractorInstall')}
					</Button>
				{:else}
					<p class="text-xs text-muted">{t('extractorManual', { url: status.download_page })}</p>
				{/if}
			</div>
		{:else}
			<fieldset class="flex flex-col gap-2">
				<label class="flex items-center gap-2 text-text">
					<input type="radio" class="accent-accent" bind:group={intoFolder} value={true} />
					{paths.length === 1 ? t('extractIntoFolder', { name: folderName(paths[0]) }) : t('extractIntoFolders')}
				</label>
				<label class="flex items-center gap-2 text-text">
					<input type="radio" class="accent-accent" bind:group={intoFolder} value={false} />{t('extractHere')}
				</label>
			</fieldset>
			<label class="flex flex-col gap-1.5">
				<span class="text-muted">{t('extractPassword')}</span>
				<input
					type="password"
					bind:value={password}
					autocomplete="off"
					class="rounded-lg border border-line bg-bg px-3 py-2 text-text outline-none focus:border-accent"
				/>
				<span class="text-xs text-faint">{t('extractPasswordHint')}</span>
			</label>
			<p class="flex items-center gap-1.5 text-xs text-faint"><CircleCheck size={12} class="text-success" />{t('extractorInstalled')}</p>
		{/if}
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" type="submit" form="extract-form" disabled={busy || !status?.found}>
			{#if busy}<LoaderCircle size={14} class="animate-spin" />{:else}<PackageOpen size={14} />{/if}{t('extractStart')}
		</Button>
	{/snippet}
</Modal>
