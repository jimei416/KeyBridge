<script lang="ts">
  import {
    cloneDocument,
    parseArgsLines,
    parseIdentifierList,
  } from "../lib/ruleHelpers";
  import { store } from "../lib/store.svelte";
  import type { ConfigDocument } from "../lib/types";

  const doc = $derived(store.draftDocument);
  const appEntries = $derived(
    doc ? Object.entries(doc.apps).sort(([a], [b]) => a.localeCompare(b)) : [],
  );
  const commandEntries = $derived(
    doc
      ? Object.entries(doc.commands).sort(([a], [b]) => a.localeCompare(b))
      : [],
  );

  let newAppName = $state("");
  let newCommandName = $state("");

  async function mutateDoc(mutator: (draft: ConfigDocument) => void) {
    if (!doc) return;
    const next = cloneDocument(doc);
    mutator(next);
    await store.updateDocument(next);
  }

  async function addAppAlias() {
    const name = newAppName.trim();
    if (!name || !doc || doc.apps[name]) return;
    await mutateDoc((draft) => {
      draft.apps[name] = { macos: [], windows: [] };
    });
    newAppName = "";
  }

  async function removeAppAlias(name: string) {
    await mutateDoc((draft) => {
      delete draft.apps[name];
    });
  }

  async function updateAppList(
    name: string,
    platform: "macos" | "windows",
    raw: string,
  ) {
    await mutateDoc((draft) => {
      if (!draft.apps[name]) return;
      draft.apps[name][platform] = parseIdentifierList(raw);
    });
  }

  async function addCommand() {
    const name = newCommandName.trim();
    if (!name || !doc || doc.commands[name]) return;
    await mutateDoc((draft) => {
      draft.commands[name] = {
        macos: { program: "/usr/bin/open", args: [] },
        windows: null,
      };
    });
    newCommandName = "";
  }

  async function removeCommand(name: string) {
    await mutateDoc((draft) => {
      delete draft.commands[name];
    });
  }

  async function updateCommandTarget(
    name: string,
    platform: "macos" | "windows",
    program: string,
    argsRaw: string,
  ) {
    const trimmed = program.trim();
    await mutateDoc((draft) => {
      if (!draft.commands[name]) return;
      if (trimmed === "") {
        draft.commands[name][platform] = null;
      } else {
        draft.commands[name][platform] = {
          program: trimmed,
          args: parseArgsLines(argsRaw),
        };
      }
    });
  }
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>应用别名与外部命令</h2>
      <p class="subtitle">
        声明跨平台逻辑应用名（<code>[apps.&lt;alias&gt;]</code>）和可校验绝对路径程序（<code>[commands.&lt;name&gt;]</code>），使规则与操作系统解耦。
      </p>
    </div>
  </header>

  {#if !doc}
    <div class="banner banner-warn">
      <div>
        <strong>无法编辑应用与命令</strong>
        <p class="banner-desc">
          {store.connected
            ? "当前 TOML 草稿存在错误，请先在「TOML 源码」视图修复。"
            : "请先连接 keybridge-daemon 以载入配置。"}
        </p>
      </div>
    </div>
  {:else}
    {#if store.draftDiagnostic}
      <div class="banner banner-danger">
        <div>
          <strong>配置校验错误</strong>
          <p class="banner-desc">
            <code>{store.draftDiagnostic.path || store.draftDiagnostic.code}</code>：
            {store.draftDiagnostic.message}
          </p>
        </div>
      </div>
    {/if}

    <section class="card">
      <div class="card-head">
        <div>
          <h3>逻辑应用别名（App Alias）</h3>
          <p class="card-sub">
            macOS 填写完整 Bundle ID（如 <code>com.google.Chrome</code>），Windows 填写可执行文件名（如 <code>chrome.exe</code>）。忽略大小写，不支持路径和通配符。
          </p>
        </div>
        <div class="add-row">
          <input
            class="input"
            placeholder="新别名，如 browser"
            bind:value={newAppName}
            onkeydown={(e) => e.key === "Enter" && addAppAlias()}
          />
          <button
            class="btn btn-primary btn-sm"
            onclick={addAppAlias}
            disabled={!newAppName.trim() || Boolean(doc.apps[newAppName.trim()])}
          >
            + 添加别名
          </button>
        </div>
      </div>

      {#if appEntries.length === 0}
        <p class="empty-hint">暂无应用别名。定义后即可在规则卡片中选择对应应用作用域。</p>
      {:else}
        <div class="item-grid">
          {#each appEntries as [name, alias] (name)}
            <div class="sub-card">
              <div class="sub-card-head">
                <strong class="mono">[apps.{name}]</strong>
                <button
                  class="btn btn-sm btn-danger"
                  onclick={() => removeAppAlias(name)}
                >
                  删除
                </button>
              </div>
              <div class="two-col">
                <div class="field">
                  <label for="app-mac-{name}">macOS Bundle IDs（逗号或换行分隔）</label>
                  <textarea
                    id="app-mac-{name}"
                    class="textarea mono"
                    rows="2"
                    placeholder="com.apple.Safari&#10;com.google.Chrome"
                    value={alias.macos.join("\n")}
                    onchange={(e) =>
                      updateAppList(
                        name,
                        "macos",
                        (e.currentTarget as HTMLTextAreaElement).value,
                      )}
                  ></textarea>
                </div>
                <div class="field">
                  <label for="app-win-{name}">Windows 可执行文件名（逗号或换行分隔）</label>
                  <textarea
                    id="app-win-{name}"
                    class="textarea mono"
                    rows="2"
                    placeholder="msedge.exe&#10;chrome.exe"
                    value={alias.windows.join("\n")}
                    onchange={(e) =>
                      updateAppList(
                        name,
                        "windows",
                        (e.currentTarget as HTMLTextAreaElement).value,
                      )}
                  ></textarea>
                </div>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <section class="card">
      <div class="card-head">
        <div>
          <h3>授权外部命令（Commands）</h3>
          <p class="card-sub">
            必须填写绝对路径与独立参数数组（每行一个参数），绝不拼接 shell。Windows 仅允许盘符绝对路径且以 <code>.exe</code> 结尾。留空路径表示该平台跳过。
          </p>
        </div>
        <div class="add-row">
          <input
            class="input"
            placeholder="新命令名，如 editor"
            bind:value={newCommandName}
            onkeydown={(e) => e.key === "Enter" && addCommand()}
          />
          <button
            class="btn btn-primary btn-sm"
            onclick={addCommand}
            disabled={!newCommandName.trim() || Boolean(doc.commands[newCommandName.trim()])}
          >
            + 添加命令
          </button>
        </div>
      </div>

      {#if commandEntries.length === 0}
        <p class="empty-hint">暂无外部命令定义。</p>
      {:else}
        <div class="item-grid">
          {#each commandEntries as [name, targets] (name)}
            <div class="sub-card">
              <div class="sub-card-head">
                <strong class="mono">[commands.{name}]</strong>
                <button
                  class="btn btn-sm btn-danger"
                  onclick={() => removeCommand(name)}
                >
                  删除
                </button>
              </div>
              <div class="two-col">
                <div class="platform-box">
                  <div class="platform-title">macOS</div>
                  <div class="field">
                    <label for="cmd-mac-prog-{name}">可执行文件绝对路径 (program)</label>
                    <input
                      id="cmd-mac-prog-{name}"
                      class="input mono"
                      placeholder="/usr/bin/open"
                      value={targets.macos?.program ?? ""}
                      onchange={(e) =>
                        updateCommandTarget(
                          name,
                          "macos",
                          (e.currentTarget as HTMLInputElement).value,
                          (targets.macos?.args ?? []).join("\n"),
                        )}
                    />
                  </div>
                  <div class="field">
                    <label for="cmd-mac-args-{name}">参数列表 args（每行一个参数）</label>
                    <textarea
                      id="cmd-mac-args-{name}"
                      class="textarea mono"
                      rows="2"
                      placeholder="-a&#10;TextEdit"
                      value={(targets.macos?.args ?? []).join("\n")}
                      onchange={(e) =>
                        updateCommandTarget(
                          name,
                          "macos",
                          targets.macos?.program ?? "",
                          (e.currentTarget as HTMLTextAreaElement).value,
                        )}
                    ></textarea>
                  </div>
                </div>

                <div class="platform-box">
                  <div class="platform-title">Windows</div>
                  <div class="field">
                    <label for="cmd-win-prog-{name}">可执行文件绝对路径 (.exe)</label>
                    <input
                      id="cmd-win-prog-{name}"
                      class="input mono"
                      placeholder="C:\Windows\System32\notepad.exe"
                      value={targets.windows?.program ?? ""}
                      onchange={(e) =>
                        updateCommandTarget(
                          name,
                          "windows",
                          (e.currentTarget as HTMLInputElement).value,
                          (targets.windows?.args ?? []).join("\n"),
                        )}
                    />
                  </div>
                  <div class="field">
                    <label for="cmd-win-args-{name}">参数列表 args（每行一个参数）</label>
                    <textarea
                      id="cmd-win-args-{name}"
                      class="textarea mono"
                      rows="2"
                      value={(targets.windows?.args ?? []).join("\n")}
                      onchange={(e) =>
                        updateCommandTarget(
                          name,
                          "windows",
                          targets.windows?.program ?? "",
                          (e.currentTarget as HTMLTextAreaElement).value,
                        )}
                    ></textarea>
                  </div>
                </div>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>
  {/if}
</div>

<style>
  .add-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .add-row .input {
    width: 190px;
  }

  .item-grid {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .sub-card {
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .sub-card-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .platform-box {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
  }

  .platform-title {
    font-size: 12px;
    font-weight: 700;
    color: var(--accent);
  }
</style>
