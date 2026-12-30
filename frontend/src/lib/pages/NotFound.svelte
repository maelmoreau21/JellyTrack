<script lang="ts">
  import type { App } from '../runtime/app';

  let { app }: { app: App } = $props();
  const t = (key: string) => String(app.I18n.t('notFound.' + key));
</script>

<div class="not-found">
  <h1 class="page-title">{t('title')}</h1>
  <p>{t('text')}</p>
  <a class="btn btn-primary" href="/" data-link>{t('back')}</a>
</div>
