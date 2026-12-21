<script lang="ts">
  import type { PanelState } from '../gen/PanelState';
  import BracketButton from '../widgets/BracketButton.svelte';
  let { panel, setup }: { panel: PanelState; setup: () => void } = $props();
</script>

<section class="stack">
  <strong class="amber">no usable config yet</strong>
  <p class="small dim selectable">
    {panel.config?.path ?? '~/.config/lobo/config.env'}
  </p>
  <p class="small dim">needs a provider key (RunPod, Vast, or Lium).</p>
  <BracketButton label="SETUP" tone="amber" wide onclick={setup} />
</section>
