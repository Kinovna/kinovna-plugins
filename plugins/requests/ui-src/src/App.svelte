<script lang="ts">
	import { connect } from '@kinovna/plugin-ui';
	import type { Config } from './api';
	import Root from './components/Root.svelte';

	// The UI runs only inside Kinovna: data and sign-in go through the bridge
	const ready = connect().then(async (kinovna) => ({ kinovna, config: await kinovna.call<Config>('config') }));
</script>

{#await ready then { kinovna, config }}
	<Root {kinovna} {config} />
{/await}
