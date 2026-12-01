<script lang="ts">
	import { connect } from '@kinovna/plugin-ui';
	import NotesPage from './components/NotesPage.svelte';
	import Page from './components/Page.svelte';

	// The UI runs only inside Kinovna: data and sign-in go through the bridge
	const kinovna = connect();
</script>

{#await kinovna then k}
	{#if k.context.page === 'notes'}
		<NotesPage kinovna={k} />
	{:else}
		<Page kinovna={k} />
	{/if}
{/await}
