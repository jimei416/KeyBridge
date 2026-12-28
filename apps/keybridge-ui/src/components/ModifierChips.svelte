<script lang="ts">
  import { formatModifierForPlatform } from "../lib/hid";
  import { ALL_MODIFIERS } from "../lib/types";

  interface Props {
    selected: string[];
    platform?: string;
    onchange: (next: string[]) => void;
  }

  let { selected, platform = "macos", onchange }: Props = $props();

  function toggle(mod: string) {
    if (selected.includes(mod)) {
      onchange(selected.filter((item) => item !== mod));
    } else {
      onchange([...selected, mod]);
    }
  }
</script>

<div class="chip-group">
  {#each ALL_MODIFIERS as mod}
    <button
      type="button"
      class={["chip", { "chip-active": selected.includes(mod) }]}
      onclick={() => toggle(mod)}
    >
      {formatModifierForPlatform(mod, platform)}
    </button>
  {/each}
</div>

<style>
  .chip-group {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .chip {
    padding: 4px 10px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: var(--bg-input);
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 600;
    transition: all 0.12s ease;
  }

  .chip:hover {
    border-color: var(--accent);
    color: var(--text-primary);
  }

  .chip-active {
    background: var(--accent-bg);
    border-color: var(--accent);
    color: var(--accent);
  }
</style>
