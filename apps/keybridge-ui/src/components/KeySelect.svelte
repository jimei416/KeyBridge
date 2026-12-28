<script lang="ts">
  import { HID_KEYS, type HidKeyInfo } from "../lib/hid";

  interface Props {
    value: number;
    onchange: (code: number) => void;
    excludeModifiers?: boolean;
    excludeCapsLock?: boolean;
    id?: string;
  }

  let {
    value,
    onchange,
    excludeModifiers = false,
    excludeCapsLock = false,
    id,
  }: Props = $props();

  const categoryLabels: Record<HidKeyInfo["category"], string> = {
    control: "控制与编辑键",
    letter: "字母键 A–Z",
    number: "数字键 0–9",
    function: "功能键 F1–F12",
    navigation: "方向与导航键",
    punctuation: "标点与符号键",
    modifier: "物理修饰键",
    numpad: "数字小键盘",
  };

  const categoryOrder: HidKeyInfo["category"][] = [
    "control",
    "letter",
    "number",
    "function",
    "navigation",
    "punctuation",
    "modifier",
    "numpad",
  ];

  const grouped = $derived.by(() => {
    const filtered = HID_KEYS.filter((k) => {
      if (excludeModifiers && k.isModifier) return false;
      if (excludeCapsLock && k.code === 57) return false;
      return true;
    });
    return categoryOrder
      .map((cat) => ({
        category: cat,
        label: categoryLabels[cat],
        keys: filtered.filter((k) => k.category === cat),
      }))
      .filter((group) => group.keys.length > 0);
  });

  const valueInList = $derived(
    grouped.some((g) => g.keys.some((k) => k.code === value)),
  );
</script>

<select
  {id}
  class="select"
  value={String(value)}
  onchange={(e) => onchange(Number((e.currentTarget as HTMLSelectElement).value))}
>
  {#if !valueInList}
    <option value={String(value)}>HID {value}</option>
  {/if}
  {#each grouped as group}
    <optgroup label={group.label}>
      {#each group.keys as item}
        <option value={String(item.code)}>
          {item.label} ({item.code})
        </option>
      {/each}
    </optgroup>
  {/each}
</select>
