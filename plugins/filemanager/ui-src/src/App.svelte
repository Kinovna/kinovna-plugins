<script lang="ts">
	import { connect } from '@kinovna/plugin-ui';
	import Browser from './components/Browser.svelte';

	// The UI runs only inside Kinovna: data and sign-in go through the bridge
	const kinovna = connect();
</script>

{#await kinovna then k}
	<Browser kinovna={k} />
{/await}
