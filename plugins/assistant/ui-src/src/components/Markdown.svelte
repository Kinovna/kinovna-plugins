<script lang="ts">
	import DOMPurify from 'dompurify';
	import { marked } from 'marked';

	/** Model answer in Markdown; links to Kinovna pages (`/admin/…`) open in Kinovna. */
	let { text, onnavigate }: { text: string; onnavigate: (href: string) => void } = $props();

	let html = $derived(DOMPurify.sanitize(marked.parse(text, { async: false, gfm: true, breaks: true })));

	function click(event: MouseEvent) {
		const link = (event.target as HTMLElement).closest('a');
		const href = link?.getAttribute('href');
		if (!href) return;
		event.preventDefault();
		if (href.startsWith('/')) onnavigate(href);
		else window.open(href, '_blank', 'noopener');
	}
</script>

<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized by DOMPurify -->
<div class="markdown" role="presentation" onclick={click}>{@html html}</div>

<style>
	.markdown :global(p) {
		margin: 0 0 0.6em;
	}
	.markdown :global(p:last-child) {
		margin-bottom: 0;
	}
	.markdown :global(ul),
	.markdown :global(ol) {
		margin: 0 0 0.6em;
		padding-left: 1.3em;
	}
	.markdown :global(ul) {
		list-style: disc;
	}
	.markdown :global(ol) {
		list-style: decimal;
	}
	.markdown :global(li) {
		margin: 0.15em 0;
	}
	.markdown :global(h1),
	.markdown :global(h2),
	.markdown :global(h3) {
		margin: 0.8em 0 0.4em;
		font-weight: 600;
		font-size: 1em;
	}
	.markdown :global(a) {
		color: var(--color-accent);
		text-decoration: underline;
		text-underline-offset: 2px;
		cursor: pointer;
	}
	.markdown :global(code) {
		border-radius: 0.3em;
		background: var(--color-surface-3);
		padding: 0.1em 0.35em;
		font-size: 0.88em;
	}
	.markdown :global(pre) {
		margin: 0 0 0.6em;
		overflow-x: auto;
		border-radius: 0.6em;
		border: 1px solid var(--color-line);
		background: var(--color-bg);
		padding: 0.7em 0.9em;
		font-size: 0.82em;
		line-height: 1.5;
	}
	.markdown :global(pre code) {
		background: none;
		padding: 0;
	}
	.markdown :global(table) {
		margin: 0 0 0.6em;
		border-collapse: collapse;
		font-size: 0.9em;
	}
	.markdown :global(th),
	.markdown :global(td) {
		border: 1px solid var(--color-line);
		padding: 0.3em 0.6em;
		text-align: left;
	}
	.markdown :global(blockquote) {
		margin: 0 0 0.6em;
		border-left: 3px solid var(--color-line);
		padding-left: 0.8em;
		color: var(--color-muted);
	}
</style>
