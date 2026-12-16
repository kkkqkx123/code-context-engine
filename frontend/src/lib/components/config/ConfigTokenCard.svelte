<script lang="ts">
	/**
	 * Remote access token card for the config page: browser-local admission
	 * credential for remote hosts. Owns the token draft; save and clear
	 * actions are reported to the page, which performs the store update and
	 * the server reachability check.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import { authStore } from '$lib/stores/auth.svelte';

	interface Props {
		tokenDraft?: string;
		tokenSaving?: boolean;
		tokenMessage?: string | null;
		onSave: () => void;
		onClear: () => void;
	}

	let {
		tokenDraft = $bindable(''),
		tokenSaving = false,
		tokenMessage = null,
		onSave,
		onClear,
	}: Props = $props();
</script>

<Card title={t('config.tokenTitle')} subtitle={t('config.tokenSubtitle')}>
	<p class="reload-description">
		Stored only in this browser. Leave empty for local loopback use; paste a
		project-scoped token when the backend requires admission.
	</p>
	<div class="form-grid">
		<label class="form-field">
			<span class="form-label">{t('config.admissionToken')}</span>
			<Input
				type="password"
				bind:value={tokenDraft}
				placeholder={t('config.tokenPlaceholder')}
				autocomplete="off"
			/>
		</label>
	</div>
	<div class="reload-actions">
		<Button onclick={onSave} disabled={tokenSaving}>
			{#if tokenSaving}{t('config.saving')}{:else}{t('config.saveToken')}{/if}
		</Button>
		<Button
			variant="secondary"
			onclick={onClear}
			disabled={tokenSaving || (!tokenDraft && !authStore.token)}
		>
			{t('config.clear')}
		</Button>
		{#if authStore.token}
			<Badge label={t('config.tokenSet')} variant="active" />
		{:else}
			<Badge label={t('config.localMode')} variant="inactive" />
		{/if}
	</div>
	{#if tokenMessage}
		<p class="reload-description">{tokenMessage}</p>
	{/if}
</Card>

<style>
</style>
