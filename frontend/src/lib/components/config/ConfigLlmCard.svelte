<script lang="ts">
	/**
	 * Project LLM card: masked provider/model overview with dimension
	 * diagnostics, typed chat/rerank editing, connectivity probes and
	 * reindex guidance. Page owns all requests; this card renders sections
	 * and reports actions through callbacks.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import type { AppError } from '$lib/utils/errors';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import type {
		ProjectLlmOverviewResponse,
		ProjectLlmUpdateResponse,
		LlmTestResponse,
	} from '$lib/api/config';

	interface Props {
		overview?: ProjectLlmOverviewResponse | null;
		loaded?: boolean;
		loading?: boolean;
		saving?: boolean;
		loadError?: AppError | null;
		saveError?: AppError | null;
		saveResult?: ProjectLlmUpdateResponse | null;
		defaultChat?: string;
		defaultRerank?: string;
		rerankEnabled?: boolean;
		rerankMaxCandidates?: string;
		chatTemperature?: string;
		chatMaxTokens?: string;
		chatTopP?: string;
		chatMaxInputTokens?: string;
		testing?: boolean;
		testResult?: LlmTestResponse | null;
		testError?: AppError | null;
		reindexBusy?: boolean;
		reindexMessage?: string | null;
		reindexError?: AppError | null;
		projectId?: string | number | null;
		onReload: () => void;
		onSave: () => void;
		onTest: (service: string, modelKey: string) => void;
		onClearVectors: () => void;
		onReindex: () => void;
	}

	let {
		overview = null,
		loaded = false,
		loading = false,
		saving = false,
		loadError = null,
		saveError = null,
		saveResult = null,
		defaultChat = $bindable(''),
		defaultRerank = $bindable(''),
		rerankEnabled = $bindable(true),
		rerankMaxCandidates = $bindable(''),
		chatTemperature = $bindable(''),
		chatMaxTokens = $bindable(''),
		chatTopP = $bindable(''),
		chatMaxInputTokens = $bindable(''),
		testing = false,
		testResult = null,
		testError = null,
		reindexBusy = false,
		reindexMessage = null,
		reindexError = null,
		projectId = null,
		onReload,
		onSave,
		onTest,
		onClearVectors,
		onReindex,
	}: Props = $props();
</script>

<Card title={t('config.llmTitle')} subtitle={t('config.llmSubtitle')}>
	{#if loading && !loaded}
		<p class="empty-hint">{t('config.loadingModel')}</p>
	{:else if loadError && !overview}
		<InlineError
			message={loadError.message}
			code={loadError.code}
			hint={loadError.hint}
		/>
		<div class="reload-actions">
			<Button onclick={onReload} disabled={loading} variant="secondary"
				>{t('config.retry')}</Button
			>
		</div>
	{:else if overview}
		<div class="version-row">
			<span class="form-label"
				>{t('config.projectLabel', { id: projectId })}</span
			>
			{#if overview.config_version !== undefined}
				<Badge label={`v${overview.config_version}`} variant="active" />
			{/if}
			<Badge
				label={overview.llm_enabled
					? t('config.llmEnabled')
					: t('config.llmDisabled')}
				variant={overview.llm_enabled ? 'active' : 'inactive'}
			/>
			<Badge
				label={overview.dimension.matches
					? t('config.dimOk')
					: t('config.dimMismatch')}
				variant={overview.dimension.matches ? 'success' : 'danger'}
			/>
			<span style="flex: 1"></span>
			<Button onclick={onReload} disabled={loading} variant="secondary">
				{#if loading}{t('config.refreshing')}{:else}{t('health.refresh')}{/if}
			</Button>
		</div>

		{#if overview.ephemeral_note}
			<p class="reload-description">{overview.ephemeral_note}</p>
		{/if}

		{#if !overview.dimension.matches}
			<InlineError>
				{t('config.dimDetail', {
					message: overview.dimension.message,
					def: overview.dimension.default_embedding_dimension ?? '?',
					eff: overview.dimension.effective_vector_size,
				})}
			</InlineError>
			<div class="reload-actions reload-actions--split">
				<Button
					onclick={onClearVectors}
					disabled={reindexBusy}
					variant="secondary"
				>
					{#if reindexBusy}{t('health.working')}{:else}{t(
							'config.clearVectors',
						)}{/if}
				</Button>
				<Button onclick={onReindex} disabled={reindexBusy}>
					{#if reindexBusy}{t('health.working')}{:else}{t(
							'config.reindexProject',
						)}{/if}
				</Button>
			</div>
			{#if reindexMessage}
				<div class="reload-result">
					<span class="reload-message">{reindexMessage}</span>
				</div>
			{/if}
			{#if reindexError}
				<InlineError
					message={reindexError.message}
					code={reindexError.code}
					hint={reindexError.hint}
				/>
			{/if}
		{/if}

		{#if overview.missing_api_key_providers.length > 0}
			<div class="reload-result">
				<Badge label={t('config.keysMissing')} variant="warning" />
				<span class="reload-message">
					{t('config.noApiKeys', {
						providers: overview.missing_api_key_providers.join(', '),
					})}
				</span>
			</div>
		{/if}

		{#if overview.unknown_provider_refs.length > 0}
			<InlineError>
				{t('config.unknownRefs', {
					refs: overview.unknown_provider_refs.join('; '),
				})}
			</InlineError>
		{/if}

		<h3 class="section-title">{t('config.providers')}</h3>
		<div class="table-wrap">
			<table class="table">
				<thead>
					<tr
						><th>{t('config.colId')}</th><th>{t('config.colName')}</th><th
							>{t('config.colBaseUrl')}</th
						><th>{t('config.colKeys')}</th><th>{t('config.colModels')}</th></tr
					>
				</thead>
				<tbody>
					{#each overview.providers as provider (provider.id)}
						<tr>
							<td><code>{provider.id}</code></td>
							<td>{provider.name}</td>
							<td class="font-mono">{provider.base_url}</td>
							<td>
								{#if provider.has_api_keys}
									<Badge
										label={t('config.keysSet', { count: provider.key_count })}
										variant="active"
									/>
								{:else}
									<Badge label={t('config.keysNone')} variant="inactive" />
								{/if}
								{#if provider.has_unresolved_placeholder}
									<Badge
										label={t('config.keysPlaceholder')}
										variant="warning"
									/>
								{/if}
							</td>
							<td class="font-mono">
								E:{provider.embedding_model_count} C:{provider.chat_model_count} R:{provider.rerank_model_count}
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>

		<h3 class="section-title">{t('config.embeddingModels')}</h3>
		<div class="table-wrap">
			<table class="table">
				<thead>
					<tr
						><th>{t('config.colKey')}</th><th>{t('config.colModel')}</th><th
							>{t('config.colDim')}</th
						><th>{t('config.colDefault')}</th><th>{t('config.colProbe')}</th
						></tr
					>
				</thead>
				<tbody>
					{#each overview.embedding_models as model (model.key)}
						<tr>
							<td><code>{model.key}</code></td>
							<td class="font-mono">{model.model}</td>
							<td>{model.vector_dimension}</td>
							<td>
								{#if model.is_default}<Badge
										label={t('config.isDefault')}
										variant="active"
									/>{/if}
							</td>
							<td>
								<Button
									onclick={() => onTest('embedding', model.key)}
									disabled={testing}
									variant="secondary"
									size="sm">{t('config.test')}</Button
								>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
</Card>

<Card title={t('config.chatTitle')} subtitle={t('config.chatSubtitle')}>
	{#if overview}
		<h3 class="section-title">
			Chat defaults and parameters (project-effective)
		</h3>
		<div class="form-grid">
			<label class="form-field">
				<span class="form-label">{t('config.chatModel')}</span>
				<select
					bind:value={defaultChat}
					class="text-input"
					aria-label={t('config.chatModelLabel')}
				>
					<option value="">-- unset --</option>
					{#each overview.chat_models as model (model.key)}
						<option value={model.key}>{model.key} ({model.model})</option>
					{/each}
				</select>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.rerankModel')}</span>
				<select
					bind:value={defaultRerank}
					class="text-input"
					aria-label={t('config.rerankModelLabel')}
				>
					<option value="">-- unset --</option>
					{#each overview.rerank_models as model (model.key)}
						<option value={model.key}>{model.key} ({model.model})</option>
					{/each}
				</select>
			</label>
		</div>
		<div class="form-grid">
			<label class="form-field">
				<span class="form-label">{t('config.temperature')}</span>
				<Input
					bind:value={chatTemperature}
					placeholder={t('config.tempPlaceholder')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.maxTokens')}</span>
				<Input
					bind:value={chatMaxTokens}
					placeholder={t('config.tokensPlaceholder')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.topP')}</span>
				<Input
					bind:value={chatTopP}
					placeholder={t('config.topPPlaceholder')}
				/>
			</label>
			<label class="form-field">
				<span class="form-label">{t('config.maxInput')}</span>
				<Input
					bind:value={chatMaxInputTokens}
					placeholder={t('config.inputPlaceholder')}
				/>
			</label>
		</div>
		<div class="form-grid">
			<Toggle
				checked={rerankEnabled}
				label={t('config.rerankEnabled')}
				onchange={(e) => (rerankEnabled = e.checked)}
			/>
			<label class="form-field">
				<span class="form-label">{t('config.rerankMax')}</span>
				<Input
					bind:value={rerankMaxCandidates}
					placeholder={t('config.candidatesPlaceholder')}
				/>
			</label>
		</div>

		<h3 class="section-title">{t('config.chatModels')}</h3>
		<div class="table-wrap">
			<table class="table">
				<thead>
					<tr
						><th>Key</th><th>Model</th><th>Temp</th><th>Default</th><th
							>Probe</th
						></tr
					>
				</thead>
				<tbody>
					{#each overview.chat_models as model (model.key)}
						<tr>
							<td><code>{model.key}</code></td>
							<td class="font-mono">{model.model}</td>
							<td>{model.temperature}</td>
							<td>
								{#if model.is_default}<Badge
										label={t('config.isDefault')}
										variant="active"
									/>{/if}
							</td>
							<td>
								<Button
									onclick={() => onTest('chat', model.key)}
									disabled={testing}
									variant="secondary"
									size="sm">{t('config.test')}</Button
								>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>

		{#if testing}
			<p class="empty-hint">{t('config.probing')}</p>
		{/if}
		{#if testError}
			<InlineError
				message={testError.message}
				code={testError.code}
				hint={testError.hint}
			/>
		{/if}
		{#if testResult}
			<div class="reload-result">
				<Badge
					label={testResult.success
						? t('config.probeOk')
						: t('config.probeFailed')}
					variant={testResult.success ? 'success' : 'danger'}
				/>
				<span class="reload-message">
					{t('config.probeDetail', {
						service: testResult.service,
						key: testResult.model_key,
						ms: testResult.latency_ms,
						message: testResult.message,
					})}
				</span>
			</div>
		{/if}

		<div class="reload-actions reload-actions--split">
			<span class="form-label">{t('config.editsMemory')}</span>
			<Button onclick={onSave} disabled={saving || loading}>
				{#if saving}{t('config.saving')}{:else}{t('config.saveChatRerank')}{/if}
			</Button>
		</div>
		{#if saveError}
			<InlineError
				message={saveError.message}
				code={saveError.code}
				hint={saveError.hint}
			/>
		{/if}
		{#if saveResult}
			<div class="reload-result">
				<Badge
					label={saveResult.success ? t('config.success') : t('config.failed')}
					variant={saveResult.success ? 'active' : 'inactive'}
				/>
				<Badge
					label={saveResult.hot_reload_applied
						? t('config.hotReload')
						: t('config.restartNeeded')}
					variant={saveResult.hot_reload_applied ? 'success' : 'warning'}
				/>
				<Badge label={t('config.ephemeral')} variant="info" />
				<span class="reload-message"
					>v{saveResult.config_version} — {saveResult.message}</span
				>
			</div>
		{/if}
	{:else}
		<p class="empty-hint">
			{t('config.noModelData')}
		</p>
	{/if}
</Card>

<style>
</style>
