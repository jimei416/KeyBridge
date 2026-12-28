<script lang="ts">
  import { resolveRecordedKey, type RecordedCombo } from "../lib/recorder";

  interface Props {
    mode?: "key" | "combo";
    platform?: string;
    preferPrimary?: boolean;
    excludeModifiers?: boolean;
    excludeCapsLock?: boolean;
    label?: string;
    onrecord: (combo: RecordedCombo) => void;
  }

  let {
    mode = "key",
    platform = "macos",
    preferPrimary = true,
    excludeModifiers = false,
    excludeCapsLock = false,
    label = mode === "combo" ? "录制组合键" : "录制按键",
    onrecord,
  }: Props = $props();

  let listening = $state(false);
  let hint = $state<string | null>(null);

  function handleKeyDown(event: KeyboardEvent) {
    if (!listening) return;
    event.preventDefault();
    event.stopPropagation();

    const result = resolveRecordedKey(
      {
        code: event.code,
        ctrlKey: event.ctrlKey,
        shiftKey: event.shiftKey,
        altKey: event.altKey,
        metaKey: event.metaKey,
      },
      {
        mode,
        platform,
        preferPrimary,
        excludeModifiers,
        excludeCapsLock,
      },
    );

    if (result.ok) {
      listening = false;
      hint = null;
      onrecord(result.combo);
    } else {
      hint = result.reason;
    }
  }

  $effect(() => {
    if (!listening) return;
    window.addEventListener("keydown", handleKeyDown, { capture: true });
    return () => {
      window.removeEventListener("keydown", handleKeyDown, { capture: true });
    };
  });

  function toggleListening() {
    listening = !listening;
    hint = null;
  }
</script>

<div class="recorder-wrap">
  <button
    type="button"
    class={["btn btn-sm", listening ? "btn-warn" : "btn-ghost"]}
    onclick={toggleListening}
  >
    {#if listening}
      按下目标键...（点击取消）
    {:else}
      {label}
    {/if}
  </button>
  {#if hint}
    <span class="recorder-hint">{hint}</span>
  {/if}
</div>

<style>
  .recorder-wrap {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .recorder-hint {
    font-size: 11.5px;
    color: var(--warn);
  }
</style>
