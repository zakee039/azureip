import { invoke } from "@tauri-apps/api/core";

interface Node {
  name: string;
  server: string;
}

interface Group {
  id: string;
  name: string;
  source_name: string | null;
  nodes: Node[];
  selected: string[];
  has_link: boolean;
  last_push: { at: string; ok: boolean; message: string } | null;
}

interface View {
  worker_url: string;
  has_admin_token: boolean;
  auto_push: boolean;
  groups: Group[];
  link: string | null;
}

interface SettingsDraft {
  worker_url: string;
  admin_token: string;
  auto_push: boolean;
}

interface GroupDraft {
  name: string;
  selected: string[];
}

interface Profile {
  file: string;
  name: string;
  is_current: boolean;
}

const state = {
  view: null as View | null,
  settings: null as SettingsDraft | null,
  edits: new Map<string, GroupDraft>(),
  groupId: "",
  tab: "basic" as "basic" | "groups",
  busy: false,
  error: "",
  revision: 0,
};

function getView(action: Record<string, unknown> = { type: "get" }) {
  return invoke<View>("manage_subscriptions", { action });
}

function acceptView(view: View) {
  state.view = view;
  state.error = "";
  state.settings ??= { worker_url: view.worker_url, admin_token: "", auto_push: view.auto_push };
  if (!view.groups.some((group) => group.id === state.groupId)) {
    state.groupId = view.groups[0]?.id ?? "";
  }
}

export async function refreshSubscriptions(render: () => void) {
  if (state.busy) return;
  const revision = ++state.revision;
  try {
    const view = await getView();
    if (revision !== state.revision) return;
    acceptView(view);
  } catch (e) {
    if (revision !== state.revision) return;
    state.error = String(e);
  }
  render();
}

function currentGroup() {
  return state.view?.groups.find((group) => group.id === state.groupId);
}

function groupDraft(group: Group): GroupDraft {
  let draft = state.edits.get(group.id);
  if (!draft) {
    draft = { name: group.name, selected: [...group.selected] };
    state.edits.set(group.id, draft);
  }
  return draft;
}

export function renderSubscriptions(
  profiles: Profile[],
  swapping: boolean,
  esc: (value: string) => string,
): string {
  const { view, settings, busy, tab, error } = state;
  const tabs = `
    <div class="subs-tabs" role="group" aria-label="订阅设置">
      <button class="adv-tab ${tab === "basic" ? "active" : ""}" id="subs-basic" aria-pressed="${tab === "basic"}">基本设置</button>
      <button class="adv-tab ${tab === "groups" ? "active" : ""}" id="subs-groups" aria-pressed="${tab === "groups"}">分组设置</button>
    </div>
  `;
  if (!view || !settings) {
    return tabs + `<div class="empty-state">${esc(error || "正在加载订阅…")}</div>`;
  }
  const disabled = busy ? "disabled" : "";
  if (tab === "basic") {
    return tabs + `
      <section class="card">
        <div class="field-group">
          <label class="field-label" for="subs-worker">Worker 地址</label>
          <input class="text-input" id="subs-worker" type="url" value="${esc(settings.worker_url)}" ${disabled}>
        </div>
        <div class="field-group">
          <label class="field-label" for="subs-admin">Admin Token</label>
          <input class="text-input" id="subs-admin" type="password" autocomplete="off" value="${esc(settings.admin_token)}" placeholder="${view.has_admin_token ? "已保存" : ""}" ${disabled}>
        </div>
        <label class="toggle-line">
          <b>换 IP 后自动推送</b>
          <span class="switch"><input id="subs-auto" type="checkbox" ${settings.auto_push ? "checked" : ""} ${disabled}><span class="slider"></span></span>
        </label>
        <div class="btn-row">
          <button class="small-btn primary-sm" id="subs-save" ${disabled}>保存</button>
          <button class="small-btn" id="subs-test" ${disabled}>连通性测试</button>
        </div>
      </section>
    `;
  }

  const group = currentGroup();
  const selector = `
    <section class="card subs-group-bar">
      <select class="select-input" id="subs-group-select" aria-label="订阅分组" ${!group || busy ? "disabled" : ""}>
        ${group ? view.groups.map((item) => `<option value="${esc(item.id)}" ${item.id === group.id ? "selected" : ""}>${esc(item.name)}</option>`).join("") : "<option>暂无分组</option>"}
      </select>
      <button class="small-btn" id="subs-add" ${disabled}>新增</button>
      ${group ? `<button class="small-btn danger-outline" id="subs-delete" ${disabled}>删除</button>` : ""}
    </section>
  `;
  if (!group) return tabs + selector;

  const draft = groupDraft(group);
  const publishDisabled = busy || swapping || !group.source_name || !group.nodes.length ? "disabled" : "";
  const status = group.last_push;
  return tabs + selector + `
    <section class="card">
      <div class="field-group">
        <label class="field-label" for="subs-name">分组名称</label>
        <input class="text-input" id="subs-name" maxlength="64" value="${esc(draft.name)}" ${disabled}>
      </div>
      <div class="field-group">
        <div class="field-label">绑定配置</div>
        <div class="subs-source">
          <select class="select-input" id="subs-clash" aria-label="绑定 Clash 配置" ${!profiles.length || busy ? "disabled" : ""}>
            <option value="">本机 Clash 配置</option>
            ${profiles.map((item) => `<option value="${esc(item.file)}">${esc(item.name)}${item.is_current ? "（当前）" : ""}</option>`).join("")}
          </select>
          <button class="small-btn" id="subs-import" ${disabled}>导入 YAML</button>
        </div>
        ${group.source_name ? `<div class="subs-filename" title="${esc(group.source_name)}">${esc(group.source_name)}</div>` : ""}
      </div>
      ${group.nodes.length ? `
        <fieldset class="subs-nodes">
          <legend class="field-label">更新节点</legend>
          <div class="subs-node-list">
            ${group.nodes.map((node, index) => `
              <label class="subs-node">
                <input type="checkbox" id="subs-node-${index}" data-subs-node value="${esc(node.name)}" ${draft.selected.includes(node.name) ? "checked" : ""} ${disabled}>
                <span title="${esc(node.name)}">${esc(node.name)}</span>
                <small title="${esc(node.server)}">${esc(node.server)}</small>
              </label>
            `).join("")}
          </div>
        </fieldset>
      ` : ""}
      <div class="btn-row">
        <button class="small-btn" id="subs-edit" ${disabled}>保存分组</button>
        ${group.has_link ? `
          <button class="small-btn" id="subs-copy" ${disabled}>复制链接</button>
          <button class="small-btn" id="subs-reset" ${publishDisabled}>重置 Token</button>
        ` : `<button class="small-btn" id="subs-generate" ${publishDisabled}>生成链接</button>`}
        <button class="small-btn primary-sm" id="subs-push" ${publishDisabled}>立即推送</button>
      </div>
      <div class="subs-push-status ${status && !status.ok ? "failed" : ""}" aria-live="polite">
        ${status ? esc(`${status.at} · ${status.message}`) : "尚未推送"}
      </div>
    </section>
  `;
}

export function bindSubscriptions(
  render: () => void,
  notice: (message: string) => void,
  copy: (text: string, label: string) => Promise<void>,
) {
  const on = (id: string, action: () => void) => document.getElementById(id)?.addEventListener("click", action);
  const input = (id: string, update: (target: HTMLInputElement) => void) => {
    const element = document.getElementById(id) as HTMLInputElement | null;
    element?.addEventListener("input", () => update(element));
  };
  const run = async (work: () => Promise<void>) => {
    if (state.busy) return;
    state.busy = true;
    state.revision++;
    render();
    try {
      await work();
    } catch (e) {
      notice(String(e));
      try {
        acceptView(await getView());
      } catch {
        // Keep the last rendered settings if the store could not be read.
      }
    } finally {
      state.busy = false;
      render();
    }
  };

  on("subs-basic", () => { state.tab = "basic"; render(); });
  on("subs-groups", () => { state.tab = "groups"; render(); });

  const settings = state.settings;
  if (settings) {
    input("subs-worker", (el) => { settings.worker_url = el.value; });
    input("subs-admin", (el) => { settings.admin_token = el.value; });
    input("subs-auto", (el) => { settings.auto_push = el.checked; });
    on("subs-save", () => void run(async () => {
      const view = await getView({ type: "save", ...settings });
      state.settings = null;
      acceptView(view);
      notice("订阅设置已保存");
    }));
    on("subs-test", () => void run(async () => {
      await getView({ type: "test", worker_url: settings.worker_url, admin_token: settings.admin_token });
      notice("Worker 连通，KV 与加密已就绪");
    }));
  }

  const groupSelect = document.getElementById("subs-group-select") as HTMLSelectElement | null;
  groupSelect?.addEventListener("change", () => { state.groupId = groupSelect.value; render(); });
  on("subs-add", () => void run(async () => {
    const view = await getView({ type: "add" });
    state.groupId = view.groups.at(-1)?.id ?? "";
    acceptView(view);
  }));

  const group = currentGroup();
  if (!group) return;
  const id = group.id;
  const draft = groupDraft(group);
  input("subs-name", (el) => { draft.name = el.value; });
  document.querySelectorAll<HTMLInputElement>("[data-subs-node]").forEach((el) => {
    el.addEventListener("change", () => {
      draft.selected = Array.from(document.querySelectorAll<HTMLInputElement>("[data-subs-node]:checked"), (node) => node.value);
    });
  });

  const edit = async () => {
    if (draft.name === group.name && draft.selected.length === group.selected.length &&
        draft.selected.every((name) => group.selected.includes(name))) return;
    acceptView(await getView({ type: "edit", id, ...draft }));
    state.edits.delete(id);
  };
  const importFile = (clashFile: string | null) => void run(async () => {
    const view = await getView({ type: "import", id, clash_file: clashFile });
    acceptView(view);
    const imported = view.groups.find((item) => item.id === id);
    if (imported) draft.selected = imported.selected;
  });
  const publish = (reset = false) => void run(async () => {
    await edit();
    acceptView(await getView({ type: "push", id, reset }));
    notice(reset ? "订阅 Token 已重置" : "订阅已推送");
  });

  const clashSelect = document.getElementById("subs-clash") as HTMLSelectElement | null;
  clashSelect?.addEventListener("change", () => {
    if (clashSelect.value) importFile(clashSelect.value);
  });
  on("subs-import", () => importFile(null));
  on("subs-edit", () => void run(async () => {
    await edit();
    notice("分组已保存");
  }));
  on("subs-copy", () => void run(async () => {
    const view = await getView({ type: "copy", id });
    if (view.link) await copy(view.link, "订阅链接");
  }));
  on("subs-delete", () => void run(async () => {
    acceptView(await getView({ type: "delete", id }));
    state.edits.delete(id);
    notice("分组已删除");
  }));
  on("subs-generate", () => publish());
  on("subs-reset", () => publish(true));
  on("subs-push", () => publish());
}
