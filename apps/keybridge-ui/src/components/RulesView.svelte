<script lang="ts">
  import {
    formatKey,
    summarizeAction,
    summarizeRuleInput,
  } from "../lib/hid";
  import {
    cloneDocument,
    collectDefinedLayers,
    createActionForType,
    createDefaultRule,
    getInputMode,
    switchRuleInputMode,
    type InputMode,
  } from "../lib/ruleHelpers";
  import { assessPermissions } from "../lib/permissions";
  import { prefs } from "../lib/prefs.svelte";
  import { store } from "../lib/store.svelte";
  import type { ActionDocument, ConfigDocument, RuleDocument } from "../lib/types";
  import Icon from "./Icon.svelte";
  import KeyRecorderButton from "./KeyRecorderButton.svelte";
  import KeySelect from "./KeySelect.svelte";
  import ModifierChips from "./ModifierChips.svelte";
  import VirtualKeyboard from "./VirtualKeyboard.svelte";

  const platform = $derived(store.capabilities?.platform ?? "macos");
  const permAssessment = $derived(
    assessPermissions(
      store.capabilities?.platform,
      store.permissions,
      store.status?.capture,
    ),
  );
  const missingListen = $derived(
    permAssessment.missingItems.some((item) => item.key === "listen"),
  );
  const missingAccessibility = $derived(
    permAssessment.missingItems.some(
      (item) => item.key === "accessibility" || item.key === "post",
    ),
  );
  const doc = $derived(store.draftDocument);
  const appNames = $derived(doc ? Object.keys(doc.apps).sort() : []);
  const commandNames = $derived(doc ? Object.keys(doc.commands).sort() : []);
  const layers = $derived(doc ? collectDefinedLayers(doc.rules) : []);

  type PickTarget = "from" | "to" | "tap" | "hold" | null;

  let selectedIndex = $state(0);
  let filterLayer = $state<string>("all");
  let filterApp = $state<string>("all");
  let filterKey = $state<number | null>(null);
  let searchQuery = $state("");
  let pickTarget = $state<PickTarget>(null);

  const layerScopedRules = $derived.by(() => {
    if (!doc) return [];
    return doc.rules.filter((rule) => {
      if (filterLayer === "base" && rule.layer !== null) return false;
      if (
        filterLayer !== "all" &&
        filterLayer !== "base" &&
        rule.layer !== Number(filterLayer)
      ) {
        return false;
      }
      if (filterApp === "global" && rule.app !== null) return false;
      if (
        filterApp !== "all" &&
        filterApp !== "global" &&
        rule.app !== filterApp
      ) {
        return false;
      }
      return true;
    });
  });

  const filteredRules = $derived.by(() => {
    if (!doc) return [];
    const q = searchQuery.trim().toLowerCase();
    return doc.rules
      .map((rule, index) => ({
        rule,
        index,
        number: index + 1,
        hasDiag: store.draftDiagnostic?.rule_number === index + 1,
      }))
      .filter(({ rule, number }) => {
        if (filterLayer === "base" && rule.layer !== null) return false;
        if (
          filterLayer !== "all" &&
          filterLayer !== "base" &&
          rule.layer !== Number(filterLayer)
        ) {
          return false;
        }
        if (filterApp === "global" && rule.app !== null) return false;
        if (
          filterApp !== "all" &&
          filterApp !== "global" &&
          rule.app !== filterApp
        ) {
          return false;
        }
        if (filterKey !== null) {
          const hitFrom = rule.from === filterKey;
          const hitChord = rule.chord?.includes(filterKey) ?? false;
          const hitSeq = rule.sequence?.includes(filterKey) ?? false;
          if (!hitFrom && !hitChord && !hitSeq) return false;
        }
        if (q) {
          const text = `#${number} ${rule.app ?? "全局"} ${summarizeRuleInput(rule)} ${summarizeAction(rule.action)}`.toLowerCase();
          if (!text.includes(q)) return false;
        }
        return true;
      });
  });

  const activeRule = $derived(
    doc && selectedIndex >= 0 && selectedIndex < doc.rules.length
      ? doc.rules[selectedIndex]
      : null,
  );

  const activeInputKeys = $derived.by((): number[] => {
    if (!activeRule) return [];
    if (activeRule.from !== null) return [activeRule.from];
    if (activeRule.chord) return activeRule.chord;
    if (activeRule.sequence) return activeRule.sequence;
    return [];
  });

  const activeOutputKeys = $derived.by((): number[] => {
    if (!activeRule) return [];
    const a = activeRule.action;
    if (a.type === "key" || a.type === "shortcut" || a.type === "on_release") {
      return [a.to];
    }
    if (a.type === "tap_hold") return [a.tap, a.hold];
    if (a.type === "tap_layer") return [a.tap];
    return [];
  });

  const pickPrompt = $derived.by(() => {
    switch (pickTarget) {
      case "from":
        return "请点击虚拟键盘上的按键以设置触发键 (from)";
      case "to":
        return "请点击虚拟键盘上的按键以设置目标输出键 (to)";
      case "tap":
        return "请点击虚拟键盘上的按键以设置短按输出键 (tap)";
      case "hold":
        return "请点击虚拟键盘上的按键以设置长按输出键 (hold)";
      default:
        return null;
    }
  });

  const activeInputMode = $derived<InputMode>(
    activeRule ? getInputMode(activeRule) : "from",
  );

  const allowedActionTypes = $derived.by((): ActionDocument["type"][] => {
    if (activeInputMode !== "from") {
      return ["key", "shortcut", "text", "command"];
    }
    if (activeRule && activeRule.layer !== null) {
      // 层内禁止嵌套切层
      return ["key", "shortcut", "tap_hold", "on_release", "text", "command"];
    }
    return [
      "key",
      "shortcut",
      "tap_hold",
      "tap_layer",
      "momentary",
      "toggle",
      "one_shot",
      "on_release",
      "text",
      "command",
    ];
  });

  const actionLabels: Record<ActionDocument["type"], string> = {
    key: "单键映射 (key)",
    shortcut: "组合键输出 (shortcut)",
    tap_hold: "长短按双功能 (tap_hold)",
    tap_layer: "短按输出 / 长按切层 (tap_layer)",
    momentary: "按住切层 (momentary)",
    toggle: "开关锁层 (toggle)",
    one_shot: "单次切层 (one_shot)",
    on_release: "松开触发 (on_release)",
    text: "输入文本片段 (text)",
    command: "启动授权程序 (command)",
  };

  async function mutateDoc(mutator: (draft: ConfigDocument) => void) {
    if (!doc) return;
    const next = cloneDocument(doc);
    mutator(next);
    await store.updateDocument(next);
  }

  async function mutateActiveRule(mutator: (rule: RuleDocument) => void) {
    if (!doc || !activeRule) return;
    const idx = selectedIndex;
    await mutateDoc((draft) => {
      if (draft.rules[idx]) {
        mutator(draft.rules[idx]);
      }
    });
  }

  async function addRule(initialFrom?: number) {
    if (!doc) return;
    const nextIdx = doc.rules.length;
    await mutateDoc((draft) => {
      const rule = createDefaultRule(initialFrom ?? filterKey ?? 63);
      if (filterLayer !== "all" && filterLayer !== "base") {
        rule.layer = Number(filterLayer);
      }
      if (filterApp !== "all" && filterApp !== "global") {
        rule.app = filterApp;
      }
      draft.rules.push(rule);
    });
    selectedIndex = nextIdx;
  }

  async function handleVirtualKeyClick(code: number) {
    if (pickTarget && activeRule) {
      const target = pickTarget;
      pickTarget = null;
      await mutateActiveRule((rule) => {
        if (target === "from") {
          rule.from = code;
          rule.chord = null;
          rule.sequence = null;
          rule.timeout_ms = null;
        } else if (
          target === "to" &&
          (rule.action.type === "key" ||
            rule.action.type === "shortcut" ||
            rule.action.type === "on_release")
        ) {
          rule.action.to = code;
        } else if (
          target === "tap" &&
          (rule.action.type === "tap_hold" || rule.action.type === "tap_layer")
        ) {
          rule.action.tap = code;
        } else if (target === "hold" && rule.action.type === "tap_hold") {
          rule.action.hold = code;
        }
      });
      return;
    }

    // 浏览模式：切换按键筛选，若命中规则自动选中首条
    if (filterKey === code) {
      filterKey = null;
    } else {
      filterKey = code;
      if (doc) {
        const hitIdx = doc.rules.findIndex(
          (r) =>
            r.from === code ||
            (r.chord?.includes(code) ?? false) ||
            (r.sequence?.includes(code) ?? false),
        );
        if (hitIdx >= 0) {
          selectedIndex = hitIdx;
        }
      }
    }
  }

  async function duplicateRule(index: number) {
    if (!doc || !doc.rules[index]) return;
    await mutateDoc((draft) => {
      const copy = JSON.parse(JSON.stringify(draft.rules[index])) as RuleDocument;
      draft.rules.splice(index + 1, 0, copy);
    });
    selectedIndex = index + 1;
  }

  async function deleteRule(index: number) {
    if (!doc) return;
    await mutateDoc((draft) => {
      draft.rules.splice(index, 1);
    });
    if (selectedIndex >= (store.draftDocument?.rules.length ?? 0)) {
      selectedIndex = Math.max(0, (store.draftDocument?.rules.length ?? 1) - 1);
    }
  }

  async function moveRule(index: number, delta: -1 | 1) {
    if (!doc) return;
    const target = index + delta;
    if (target < 0 || target >= doc.rules.length) return;
    await mutateDoc((draft) => {
      const [item] = draft.rules.splice(index, 1);
      draft.rules.splice(target, 0, item);
    });
    selectedIndex = target;
  }

  async function updatePatternKey(
    field: "chord" | "sequence",
    pos: number,
    code: number,
  ) {
    await mutateActiveRule((rule) => {
      const list = rule[field];
      if (list && pos < list.length) {
        list[pos] = code;
      }
    });
  }

  async function addPatternKey(field: "chord" | "sequence") {
    await mutateActiveRule((rule) => {
      const list = rule[field];
      if (!list) return;
      const limit = field === "chord" ? 5 : 16;
      if (list.length >= limit) return;
      const fallback = field === "chord" ? 15 : list[list.length - 1] ?? 63;
      list.push(fallback);
    });
  }

  async function removePatternKey(field: "chord" | "sequence", pos: number) {
    await mutateActiveRule((rule) => {
      const list = rule[field];
      if (!list || list.length <= 2) return;
      list.splice(pos, 1);
    });
  }
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>规则配置</h2>
      <p class="subtitle">
        卡片编辑通过 <code>ConfigDocument::edit_toml</code> 实时无损写回 TOML 源码，保留注释与原有排版。
      </p>
    </div>
    <div class="head-actions">
      {#if permAssessment.isWindows}
        <button
          class="btn btn-ghost"
          onclick={() => store.openPermissionGuide()}
        >
          <Icon name="shield" size={14} />
          <span>权限引导</span>
        </button>
      {/if}
      <button
        class="btn btn-ghost"
        onclick={() => prefs.setShowVirtualKeyboard(!prefs.showVirtualKeyboard)}
        disabled={!doc}
      >
        {prefs.showVirtualKeyboard ? "收起虚拟键盘" : "展开虚拟键盘"}
      </button>
      <button
        class="btn btn-primary"
        onclick={() => addRule()}
        disabled={!doc}
      >
        <Icon name="plus" size={14} />
        <span>新建规则</span>
      </button>
    </div>
  </header>

  {#if store.connected && permAssessment.needsAttention}
    <div class="banner banner-warn perm-banner">
      <div class="perm-banner-info">
        <div class="perm-banner-title">
          <Icon name="alert" size={16} />
          <strong>
            {permAssessment.isWindows
              ? "Windows 输入捕获不可用，请检查权限环境"
              : "检测到系统输入权限缺失，规则暂无法生效"}
          </strong>
        </div>
        <p class="banner-desc">{permAssessment.summary}</p>
        {#if permAssessment.missingItems.length > 0}
          <div class="missing-pills">
            {#each permAssessment.missingItems as item}
              <span class="pill pill-danger">{item.title}</span>
            {/each}
          </div>
        {/if}
      </div>

      <div class="banner-actions">
        {#if permAssessment.isWindows}
          <button
            class="btn btn-sm btn-primary"
            onclick={() => store.openPermissionGuide()}
          >
            <Icon name="shield" size={14} />
            <span>打开权限引导</span>
          </button>
        {:else}
          {#if missingListen}
            <button
              class="btn btn-sm btn-primary"
              onclick={() => store.requestPermissionSettings("listen")}
            >
              <Icon name="external" size={13} />
              <span>前往输入监控设置</span>
            </button>
          {/if}
          {#if missingAccessibility || !missingListen}
            <button
              class="btn btn-sm {missingListen ? 'btn-ghost' : 'btn-primary'}"
              onclick={() => store.requestPermissionSettings("accessibility")}
            >
              <Icon name="external" size={13} />
              <span>前往辅助功能设置</span>
            </button>
          {/if}
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.refreshPermissions()}
          >
            <Icon name="refresh" size={13} />
            <span>重新检测</span>
          </button>
        {/if}
      </div>
    </div>
  {/if}

  {#if !doc}
    <div class="banner banner-warn">
      <div>
        <strong>当前无法解析可视化文档</strong>
        <p class="banner-desc">
          {store.connected
            ? "当前 TOML 草稿存在语法或结构错误，请先在「TOML 源码」视图修复后再返回卡片模式。"
            : "请先连接 keybridge-daemon 以读取当前生效配置。"}
        </p>
      </div>
      {#if store.connected}
        <button class="btn btn-primary" onclick={() => (store.activeTab = "source")}>
          前往源码修复
        </button>
      {/if}
    </div>
  {:else}
    {#if store.draftDiagnostic}
      <div class="banner banner-danger">
        <div>
          <strong>
            配置校验未通过
            {#if store.draftDiagnostic.rule_number}
              （规则 #{store.draftDiagnostic.rule_number}）
            {/if}
          </strong>
          <p class="banner-desc">
            <code>{store.draftDiagnostic.path || store.draftDiagnostic.code}</code>：
            {store.draftDiagnostic.message}
          </p>
        </div>
        <button class="btn btn-sm btn-ghost" onclick={() => (store.activeTab = "source")}>
          查看源码定位
        </button>
      </div>
    {/if}

    {#if prefs.showVirtualKeyboard}
      <VirtualKeyboard
        rules={layerScopedRules}
        {platform}
        selectedKey={filterKey}
        {activeInputKeys}
        {activeOutputKeys}
        {pickPrompt}
        onkeyclick={handleVirtualKeyClick}
        oncancelpick={() => (pickTarget = null)}
      />
    {/if}

    <section class="toolbar card">
      <div class="toolbar-row">
        <div class="field inline-field">
          <label for="profile-input">Profile 名称</label>
          <input
            id="profile-input"
            class="input"
            value={doc.profile}
            onchange={(e) => {
              const val = (e.currentTarget as HTMLInputElement).value;
              void mutateDoc((draft) => {
                draft.profile = val;
              });
            }}
          />
        </div>

        <div class="field inline-field">
          <label for="filter-layer">层筛选</label>
          <select id="filter-layer" class="select" bind:value={filterLayer}>
            <option value="all">全部层 ({doc.rules.length})</option>
            <option value="base">基础层</option>
            {#each layers as layer}
              <option value={String(layer)}>虚拟层 L{layer}</option>
            {/each}
          </select>
        </div>

        <div class="field inline-field">
          <label for="filter-app">作用域筛选</label>
          <select id="filter-app" class="select" bind:value={filterApp}>
            <option value="all">全部作用域</option>
            <option value="global">仅全局规则</option>
            {#each appNames as name}
              <option value={name}>应用：{name}</option>
            {/each}
          </select>
        </div>

        <div class="field inline-field search-field">
          <label for="rule-search">搜索规则</label>
          <input
            id="rule-search"
            class="input"
            placeholder="按按键、应用或动作筛选..."
            bind:value={searchQuery}
          />
        </div>
      </div>
    </section>

    <div class="split-layout">
      <section class="rule-list-pane">
        {#if filteredRules.length === 0}
          <div class="card empty-card">
            <p class="muted">
              {filterKey !== null
                ? `按键 ${formatKey(filterKey)} 在当前筛选下暂无规则。`
                : "当前筛选条件下没有规则。"}
            </p>
            <div class="head-actions">
              {#if filterKey !== null}
                <button class="btn btn-sm btn-ghost" onclick={() => (filterKey = null)}>
                  清除按键筛选
                </button>
              {/if}
              <button class="btn btn-sm btn-primary" onclick={() => addRule(filterKey ?? undefined)}>
                {filterKey !== null ? `为 ${formatKey(filterKey)} 新建规则` : "添加第一条规则"}
              </button>
            </div>
          </div>
        {:else}
          {#each filteredRules as item (item.index)}
            <div
              class={[
                "rule-card",
                {
                  "rule-card-selected": selectedIndex === item.index,
                  "rule-card-error": item.hasDiag,
                },
              ]}
              role="button"
              tabindex="0"
              onclick={() => (selectedIndex = item.index)}
              onkeydown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  selectedIndex = item.index;
                }
              }}
            >
              <div class="rule-card-top">
                <div class="rule-badges">
                  <span class="rule-num mono">#{item.number}</span>
                  <span class="pill pill-muted">
                    {item.rule.layer === null ? "基础层" : `层 L${item.rule.layer}`}
                  </span>
                  {#if item.rule.app}
                    <span class="pill pill-info">{item.rule.app}</span>
                  {:else}
                    <span class="pill pill-muted">全局</span>
                  {/if}
                  {#if item.rule.priority !== 0}
                    <span class="pill pill-warn">P{item.rule.priority}</span>
                  {/if}
                </div>
                <div class="rule-quick-ops">
                  <button
                    type="button"
                    class="icon-btn"
                    title="上移"
                    disabled={item.index === 0}
                    onclick={(e) => {
                      e.stopPropagation();
                      void moveRule(item.index, -1);
                    }}
                  >
                    ↑
                  </button>
                  <button
                    type="button"
                    class="icon-btn"
                    title="下移"
                    disabled={item.index === doc.rules.length - 1}
                    onclick={(e) => {
                      e.stopPropagation();
                      void moveRule(item.index, 1);
                    }}
                  >
                    ↓
                  </button>
                  <button
                    type="button"
                    class="icon-btn"
                    title="复制规则"
                    onclick={(e) => {
                      e.stopPropagation();
                      void duplicateRule(item.index);
                    }}
                  >
                    ⧉
                  </button>
                  <button
                    type="button"
                    class="icon-btn icon-btn-danger"
                    title="删除规则"
                    onclick={(e) => {
                      e.stopPropagation();
                      void deleteRule(item.index);
                    }}
                  >
                    ✕
                  </button>
                </div>
              </div>

              <div class="rule-mapping">
                <span class="rule-input mono">{summarizeRuleInput(item.rule)}</span>
                <span class="rule-arrow">→</span>
                <span class="rule-output">{summarizeAction(item.rule.action)}</span>
              </div>

              {#if item.hasDiag && store.draftDiagnostic}
                <div class="rule-diag-inline">{store.draftDiagnostic.message}</div>
              {/if}
            </div>
          {/each}
        {/if}
      </section>

      <section class="editor-pane card">
        {#if !activeRule}
          <p class="muted">在左侧选择一条规则以编辑详情，或点击右上角「新建规则」。</p>
        {:else}
          <div class="card-head">
            <h3>编辑规则 #{selectedIndex + 1}</h3>
            <span class="muted mono">{summarizeRuleInput(activeRule)}</span>
          </div>

          <div class="editor-section">
            <div class="section-title">作用域与优先级</div>
            <div class="form-grid-3">
              <div class="field">
                <label for="rule-layer">虚拟层 (留空=基础层)</label>
                <input
                  id="rule-layer"
                  type="number"
                  min="1"
                  max="255"
                  class="input"
                  placeholder="基础层"
                  value={activeRule.layer ?? ""}
                  onchange={(e) => {
                    const raw = (e.currentTarget as HTMLInputElement).value.trim();
                    const parsed = raw === "" ? null : Number(raw);
                    void mutateActiveRule((rule) => {
                      rule.layer =
                        parsed !== null && Number.isInteger(parsed) && parsed >= 1 && parsed <= 255
                          ? parsed
                          : null;
                    });
                  }}
                />
              </div>

              <div class="field">
                <label for="rule-app">应用别名 (App Alias)</label>
                <select
                  id="rule-app"
                  class="select"
                  value={activeRule.app ?? ""}
                  onchange={(e) => {
                    const val = (e.currentTarget as HTMLSelectElement).value;
                    void mutateActiveRule((rule) => {
                      rule.app = val === "" ? null : val;
                    });
                  }}
                >
                  <option value="">全局默认</option>
                  {#each appNames as name}
                    <option value={name}>{name}</option>
                  {/each}
                </select>
              </div>

              <div class="field">
                <label for="rule-priority">优先级 (大者优先)</label>
                <input
                  id="rule-priority"
                  type="number"
                  class="input"
                  value={activeRule.priority}
                  onchange={(e) => {
                    const val = Number((e.currentTarget as HTMLInputElement).value || 0);
                    void mutateActiveRule((rule) => {
                      rule.priority = Number.isFinite(val) ? Math.trunc(val) : 0;
                    });
                  }}
                />
              </div>
            </div>
          </div>

          <div class="editor-section">
            <div class="section-title">触发输入</div>
            <div class="segmented">
              <button
                type="button"
                class={["seg-btn", { "seg-active": activeInputMode === "from" }]}
                onclick={() =>
                  mutateActiveRule((rule) => {
                    Object.assign(rule, switchRuleInputMode(rule, "from"));
                  })}
              >
                单键 / 组合键
              </button>
              <button
                type="button"
                class={["seg-btn", { "seg-active": activeInputMode === "chord" }]}
                onclick={() =>
                  mutateActiveRule((rule) => {
                    Object.assign(rule, switchRuleInputMode(rule, "chord"));
                  })}
              >
                同时按 (Chord)
              </button>
              <button
                type="button"
                class={["seg-btn", { "seg-active": activeInputMode === "sequence" }]}
                onclick={() =>
                  mutateActiveRule((rule) => {
                    Object.assign(rule, switchRuleInputMode(rule, "sequence"));
                  })}
              >
                连续按 (Sequence)
              </button>
            </div>

            {#if activeInputMode === "from" && activeRule.from !== null}
              <div class="field">
                <label for="rule-from-key">触发按键 (HID)</label>
                <KeySelect
                  id="rule-from-key"
                  value={activeRule.from}
                  excludeModifiers={activeRule.modifiers.length > 0}
                  onchange={(code) =>
                    mutateActiveRule((rule) => {
                      rule.from = code;
                    })}
                />
                <div class="field-tools">
                  <KeyRecorderButton
                    mode="key"
                    {platform}
                    excludeModifiers={activeRule.modifiers.length > 0}
                    label="录制单键"
                    onrecord={(combo) =>
                      mutateActiveRule((rule) => {
                        rule.from = combo.key;
                      })}
                  />
                  <KeyRecorderButton
                    mode="combo"
                    {platform}
                    preferPrimary={prefs.preferPrimaryOnRecord}
                    label="录制组合键"
                    onrecord={(combo) =>
                      mutateActiveRule((rule) => {
                        rule.from = combo.key;
                        rule.modifiers = combo.modifiers;
                      })}
                  />
                  <button
                    type="button"
                    class="btn btn-sm btn-ghost"
                    onclick={() => {
                      prefs.setShowVirtualKeyboard(true);
                      pickTarget = "from";
                    }}
                  >
                    从虚拟键盘点选
                  </button>
                </div>
              </div>
            {:else if activeInputMode === "chord" && activeRule.chord}
              <div class="field">
                <span class="field-label">Chord 成员键（2–5 个不同普通键，不含修饰键/Caps Lock）</span>
                <div class="pattern-list">
                  {#each activeRule.chord as code, idx}
                    <div class="pattern-row">
                      <KeySelect
                        value={code}
                        excludeModifiers={true}
                        excludeCapsLock={true}
                        onchange={(nextCode) => updatePatternKey("chord", idx, nextCode)}
                      />
                      <button
                        type="button"
                        class="btn btn-sm btn-ghost"
                        disabled={activeRule.chord.length <= 2}
                        onclick={() => removePatternKey("chord", idx)}
                      >
                        移除
                      </button>
                    </div>
                  {/each}
                  {#if activeRule.chord.length < 5}
                    <button
                      type="button"
                      class="btn btn-sm btn-ghost"
                      onclick={() => addPatternKey("chord")}
                    >
                      + 添加成员键
                    </button>
                  {/if}
                </div>
              </div>
              <div class="field">
                <label for="chord-timeout">同时按时间窗 timeout_ms (1–5000，默认 60)</label>
                <input
                  id="chord-timeout"
                  type="number"
                  min="1"
                  max="5000"
                  class="input"
                  value={activeRule.timeout_ms ?? 60}
                  onchange={(e) => {
                    const ms = Number((e.currentTarget as HTMLInputElement).value);
                    void mutateActiveRule((rule) => {
                      rule.timeout_ms = ms;
                    });
                  }}
                />
              </div>
            {:else if activeInputMode === "sequence" && activeRule.sequence}
              <div class="field">
                <span class="field-label">Sequence 按键序列（2–16 个普通键，允许重复）</span>
                <div class="pattern-list">
                  {#each activeRule.sequence as code, idx}
                    <div class="pattern-row">
                      <span class="seq-idx mono">#{idx + 1}</span>
                      <KeySelect
                        value={code}
                        excludeModifiers={true}
                        excludeCapsLock={true}
                        onchange={(nextCode) => updatePatternKey("sequence", idx, nextCode)}
                      />
                      <button
                        type="button"
                        class="btn btn-sm btn-ghost"
                        disabled={activeRule.sequence.length <= 2}
                        onclick={() => removePatternKey("sequence", idx)}
                      >
                        移除
                      </button>
                    </div>
                  {/each}
                  {#if activeRule.sequence.length < 16}
                    <button
                      type="button"
                      class="btn btn-sm btn-ghost"
                      onclick={() => addPatternKey("sequence")}
                    >
                      + 添加下一步键
                    </button>
                  {/if}
                </div>
              </div>
              <div class="field">
                <label for="seq-timeout">相邻按键超时 timeout_ms (1–5000，默认 400)</label>
                <input
                  id="seq-timeout"
                  type="number"
                  min="1"
                  max="5000"
                  class="input"
                  value={activeRule.timeout_ms ?? 400}
                  onchange={(e) => {
                    const ms = Number((e.currentTarget as HTMLInputElement).value);
                    void mutateActiveRule((rule) => {
                      rule.timeout_ms = ms;
                    });
                  }}
                />
              </div>
            {/if}

            <div class="field">
              <span class="field-label">输入修饰键（留空表示不限定或精确无修饰键）</span>
              <ModifierChips
                selected={activeRule.modifiers}
                {platform}
                onchange={(mods) =>
                  mutateActiveRule((rule) => {
                    rule.modifiers = mods;
                  })}
              />
            </div>
          </div>

          <div class="editor-section">
            <div class="section-title">输出动作</div>
            <div class="field">
              <label for="action-type">动作类型</label>
              <select
                id="action-type"
                class="select"
                value={activeRule.action.type}
                onchange={(e) => {
                  const nextType = (e.currentTarget as HTMLSelectElement)
                    .value as ActionDocument["type"];
                  void mutateActiveRule((rule) => {
                    rule.action = createActionForType(nextType, commandNames);
                  });
                }}
              >
                {#each allowedActionTypes as type}
                  <option value={type}>{actionLabels[type]}</option>
                {/each}
              </select>
            </div>

            {#if activeRule.action.type === "key" || activeRule.action.type === "on_release"}
              <div class="field">
                <label for="action-to">目标按键 (to)</label>
                <KeySelect
                  id="action-to"
                  value={activeRule.action.to}
                  onchange={(code) =>
                    mutateActiveRule((rule) => {
                      if (rule.action.type === "key" || rule.action.type === "on_release") {
                        rule.action.to = code;
                      }
                    })}
                />
                <div class="field-tools">
                  <KeyRecorderButton
                    mode="key"
                    {platform}
                    label="录制目标键"
                    onrecord={(combo) =>
                      mutateActiveRule((rule) => {
                        if (rule.action.type === "key" || rule.action.type === "on_release") {
                          rule.action.to = combo.key;
                        }
                      })}
                  />
                  <button
                    type="button"
                    class="btn btn-sm btn-ghost"
                    onclick={() => {
                      prefs.setShowVirtualKeyboard(true);
                      pickTarget = "to";
                    }}
                  >
                    从虚拟键盘点选
                  </button>
                </div>
              </div>
            {:else if activeRule.action.type === "shortcut"}
              <div class="field">
                <label for="shortcut-to">目标主键 (普通键)</label>
                <KeySelect
                  id="shortcut-to"
                  value={activeRule.action.to}
                  excludeModifiers={true}
                  onchange={(code) =>
                    mutateActiveRule((rule) => {
                      if (rule.action.type === "shortcut") {
                        rule.action.to = code;
                      }
                    })}
                />
                <div class="field-tools">
                  <KeyRecorderButton
                    mode="combo"
                    {platform}
                    preferPrimary={prefs.preferPrimaryOnRecord}
                    label="录制输出组合键"
                    onrecord={(combo) =>
                      mutateActiveRule((rule) => {
                        if (rule.action.type === "shortcut") {
                          rule.action.to = combo.key;
                          if (combo.modifiers.length > 0) {
                            rule.action.modifiers = combo.modifiers;
                          }
                        }
                      })}
                  />
                  <button
                    type="button"
                    class="btn btn-sm btn-ghost"
                    onclick={() => {
                      prefs.setShowVirtualKeyboard(true);
                      pickTarget = "to";
                    }}
                  >
                    从虚拟键盘点选主键
                  </button>
                </div>
              </div>
              <div class="field">
                <span class="field-label">输出修饰键（至少选 1 项）</span>
                <ModifierChips
                  selected={activeRule.action.modifiers}
                  {platform}
                  onchange={(mods) =>
                    mutateActiveRule((rule) => {
                      if (rule.action.type === "shortcut") {
                        rule.action.modifiers = mods;
                      }
                    })}
                />
              </div>
            {:else if activeRule.action.type === "tap_hold"}
              <div class="form-grid-2">
                <div class="field">
                  <label for="th-tap">短按输出 (tap)</label>
                  <KeySelect
                    id="th-tap"
                    value={activeRule.action.tap}
                    onchange={(code) =>
                      mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_hold") rule.action.tap = code;
                      })}
                  />
                </div>
                <div class="field">
                  <label for="th-hold">长按输出 (hold)</label>
                  <KeySelect
                    id="th-hold"
                    value={activeRule.action.hold}
                    onchange={(code) =>
                      mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_hold") rule.action.hold = code;
                      })}
                  />
                </div>
              </div>
              <div class="form-grid-2">
                <div class="field">
                  <label for="th-timeout">长按阈值 timeout_ms</label>
                  <input
                    id="th-timeout"
                    type="number"
                    min="1"
                    class="input"
                    value={activeRule.action.timeout_ms}
                    onchange={(e) => {
                      const ms = Number((e.currentTarget as HTMLInputElement).value);
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_hold") rule.action.timeout_ms = ms;
                      });
                    }}
                  />
                </div>
                <label class="checkbox-row">
                  <input
                    type="checkbox"
                    checked={activeRule.action.hold_on_other_key}
                    onchange={(e) => {
                      const checked = (e.currentTarget as HTMLInputElement).checked;
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_hold") {
                          rule.action.hold_on_other_key = checked;
                        }
                      });
                    }}
                  />
                  <span>期间按下其他键立即判定为长按</span>
                </label>
              </div>
            {:else if activeRule.action.type === "tap_layer"}
              <div class="form-grid-2">
                <div class="field">
                  <label for="tl-tap">短按输出 (tap)</label>
                  <KeySelect
                    id="tl-tap"
                    value={activeRule.action.tap}
                    onchange={(code) =>
                      mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_layer") rule.action.tap = code;
                      })}
                  />
                </div>
                <div class="field">
                  <label for="tl-target">目标虚拟层 (1–255)</label>
                  <input
                    id="tl-target"
                    type="number"
                    min="1"
                    max="255"
                    class="input"
                    value={activeRule.action.target}
                    onchange={(e) => {
                      const target = Number((e.currentTarget as HTMLInputElement).value);
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_layer") rule.action.target = target;
                      });
                    }}
                  />
                </div>
              </div>
              <div class="form-grid-2">
                <div class="field">
                  <label for="tl-timeout">长按阈值 timeout_ms</label>
                  <input
                    id="tl-timeout"
                    type="number"
                    min="1"
                    class="input"
                    value={activeRule.action.timeout_ms}
                    onchange={(e) => {
                      const ms = Number((e.currentTarget as HTMLInputElement).value);
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_layer") rule.action.timeout_ms = ms;
                      });
                    }}
                  />
                </div>
                <label class="checkbox-row">
                  <input
                    type="checkbox"
                    checked={activeRule.action.hold_on_other_key}
                    onchange={(e) => {
                      const checked = (e.currentTarget as HTMLInputElement).checked;
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "tap_layer") {
                          rule.action.hold_on_other_key = checked;
                        }
                      });
                    }}
                  />
                  <span>期间按下其他键立即切层</span>
                </label>
              </div>
            {:else if activeRule.action.type === "momentary" || activeRule.action.type === "toggle" || activeRule.action.type === "one_shot"}
              <div class="field">
                <label for="layer-target">目标虚拟层号 (1–255)</label>
                <input
                  id="layer-target"
                  type="number"
                  min="1"
                  max="255"
                  class="input"
                  value={activeRule.action.target}
                  onchange={(e) => {
                    const target = Number((e.currentTarget as HTMLInputElement).value);
                    void mutateActiveRule((rule) => {
                      if (
                        rule.action.type === "momentary" ||
                        rule.action.type === "toggle" ||
                        rule.action.type === "one_shot"
                      ) {
                        rule.action.target = target;
                      }
                    });
                  }}
                />
              </div>
            {:else if activeRule.action.type === "text"}
              <div class="field">
                <label for="action-text">输出文本（1–1024 UTF-16 单元，不使用剪贴板）</label>
                <textarea
                  id="action-text"
                  class="textarea"
                  value={activeRule.action.text}
                  onchange={(e) => {
                    const text = (e.currentTarget as HTMLTextAreaElement).value;
                    void mutateActiveRule((rule) => {
                      if (rule.action.type === "text") rule.action.text = text;
                    });
                  }}
                ></textarea>
                <span class="footnote">
                  安全提示：请勿将密码、令牌等敏感内容写入配置文件。
                </span>
              </div>
            {:else if activeRule.action.type === "command"}
              <div class="field">
                <label for="action-cmd">引用的命令名称 ([commands.&lt;name&gt;])</label>
                {#if commandNames.length > 0}
                  <select
                    id="action-cmd"
                    class="select"
                    value={activeRule.action.name}
                    onchange={(e) => {
                      const name = (e.currentTarget as HTMLSelectElement).value;
                      void mutateActiveRule((rule) => {
                        if (rule.action.type === "command") rule.action.name = name;
                      });
                    }}
                  >
                    {#if !commandNames.includes(activeRule.action.name)}
                      <option value={activeRule.action.name}>
                        {activeRule.action.name || "(请选择命令)"}
                      </option>
                    {/if}
                    {#each commandNames as name}
                      <option value={name}>{name}</option>
                    {/each}
                  </select>
                {:else}
                  <p class="muted">
                    尚未定义外部命令，请先到「应用与命令」页面添加命令。
                  </p>
                {/if}
              </div>
            {/if}
          </div>

          <div class="editor-footer">
            <span class="muted">
              当前键码参考：{activeRule.from !== null ? formatKey(activeRule.from) : "多键模式"}
            </span>
          </div>
        {/if}
      </section>
    </div>
  {/if}
</div>

<style>
  .toolbar {
    padding: 12px 16px;
  }

  .perm-banner {
    align-items: flex-start;
  }

  .perm-banner-info {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex: 1;
    min-width: 260px;
  }

  .perm-banner-title {
    display: flex;
    align-items: center;
    gap: 7px;
    color: var(--warn);
  }

  .missing-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 2px;
  }

  .toolbar-row {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: flex-end;
  }

  .inline-field {
    min-width: 150px;
    flex: 1;
  }

  .search-field {
    flex: 1.5;
  }

  .split-layout {
    display: grid;
    grid-template-columns: minmax(320px, 1fr) minmax(380px, 1.15fr);
    gap: 16px;
    align-items: start;
  }

  .rule-list-pane {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .empty-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    padding: 28px;
  }

  .rule-card {
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    cursor: pointer;
    transition: border-color 0.14s ease, background 0.14s ease;
  }

  .rule-card:hover {
    background: var(--bg-elevated);
  }

  .rule-card-selected {
    border-color: var(--accent);
    background: var(--bg-elevated);
  }

  .rule-card-error {
    border-color: var(--danger);
  }

  .rule-card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .rule-badges {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }

  .rule-num {
    font-size: 12px;
    font-weight: 700;
    color: var(--text-muted);
  }

  .rule-quick-ops {
    display: flex;
    gap: 4px;
  }

  .icon-btn {
    width: 24px;
    height: 24px;
    border-radius: 5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-input);
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    font-size: 12px;
    padding: 0;
  }

  .icon-btn:hover:not(:disabled) {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .icon-btn:disabled {
    opacity: 0.3;
    cursor: not-allowed;
  }

  .icon-btn-danger:hover:not(:disabled) {
    border-color: var(--danger);
    color: var(--danger);
  }

  .rule-mapping {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 13.5px;
  }

  .rule-input {
    padding: 2px 8px;
    border-radius: 5px;
    background: var(--bg-input);
    border: 1px solid var(--border-subtle);
    font-weight: 600;
    color: var(--accent);
  }

  .rule-arrow {
    color: var(--text-muted);
  }

  .rule-output {
    font-weight: 600;
    color: var(--text-primary);
  }

  .rule-diag-inline {
    font-size: 12px;
    color: var(--danger);
    padding-top: 4px;
    border-top: 1px dashed var(--danger-border);
  }

  .editor-pane {
    position: sticky;
    top: 0;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .editor-section {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding-top: 12px;
    border-top: 1px solid var(--border-subtle);
  }

  .section-title {
    font-size: 12px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }

  .form-grid-3 {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  .form-grid-2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
    align-items: end;
  }

  .segmented {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 6px;
    padding: 4px;
    background: var(--bg-input);
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
  }

  .seg-btn {
    border: none;
    background: transparent;
    padding: 6px 8px;
    border-radius: 5px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-secondary);
  }

  .seg-active {
    background: var(--accent-bg);
    color: var(--accent);
  }

  .pattern-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .pattern-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .seq-idx {
    font-size: 12px;
    color: var(--text-muted);
    min-width: 26px;
  }

  .checkbox-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--text-secondary);
    cursor: pointer;
    padding-bottom: 6px;
  }

  .editor-footer {
    padding-top: 8px;
    border-top: 1px solid var(--border-subtle);
    font-size: 12px;
  }

  .field-tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin-top: 4px;
  }

  @media (max-width: 980px) {
    .split-layout {
      grid-template-columns: 1fr;
    }
    .editor-pane {
      position: static;
    }
  }
</style>
